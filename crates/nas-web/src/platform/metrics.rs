//! 系统指标的 HTTP 快照与 SSE 连接。

use nas_protocol::{SYSTEM_METRICS_EVENTS_PATH, SYSTEM_METRICS_PATH, SystemMetricsResponse};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{Event, EventSource, MessageEvent};

use super::http::get_json;
use super::{PlatformEvent, document, events_sender, log_error};

pub(crate) async fn fetch() -> Result<SystemMetricsResponse, String> {
    get_json(SYSTEM_METRICS_PATH).await
}

#[derive(Clone)]
pub(crate) enum MetricsEvent {
    Snapshot(Box<SystemMetricsResponse>),
    Reconnecting,
    Closed,
    SampleUnavailable(String),
}

type Listener = Closure<dyn FnMut(Event)>;

pub(crate) struct MetricsSubscription {
    source: EventSource,
    listeners: Vec<(&'static str, Listener)>,
}

impl MetricsSubscription {
    pub(crate) fn new(generation: u64) -> Result<Self, String> {
        let source = EventSource::new(SYSTEM_METRICS_EVENTS_PATH)
            .map_err(|_| "无法连接实时指标".to_owned())?;
        let mut subscription = Self {
            source,
            listeners: Vec::new(),
        };
        let sender = events_sender();
        let samples = sender.clone();
        subscription.listen("metrics", move |event| {
            let Some(data) = text(event) else { return };
            match serde_json::from_str(&data) {
                Ok(metrics) => emit(
                    &samples,
                    generation,
                    MetricsEvent::Snapshot(Box::new(metrics)),
                ),
                Err(error) => log_error(&format!("无法解析实时指标：{error}")),
            }
        })?;
        let errors = sender.clone();
        subscription.listen("metrics-unavailable", move |event| {
            if let Some(message) = text(event) {
                emit(
                    &errors,
                    generation,
                    MetricsEvent::SampleUnavailable(message),
                );
            }
        })?;
        let source = subscription.source.clone();
        subscription.listen("error", move |_| {
            let state = if source.ready_state() == EventSource::CLOSED {
                MetricsEvent::Closed
            } else {
                MetricsEvent::Reconnecting
            };
            emit(&sender, generation, state);
        })?;
        Ok(subscription)
    }

    fn listen(
        &mut self,
        name: &'static str,
        listener: impl FnMut(Event) + 'static,
    ) -> Result<(), String> {
        let listener = Closure::new(listener);
        self.source
            .add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
            .map_err(|_| "无法监听实时指标".to_owned())?;
        self.listeners.push((name, listener));
        Ok(())
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.source.ready_state() == EventSource::CLOSED
    }
}

impl Drop for MetricsSubscription {
    fn drop(&mut self) {
        self.source.close();
        for (name, callback) in &self.listeners {
            let _ = self
                .source
                .remove_event_listener_with_callback(name, callback.as_ref().unchecked_ref());
        }
    }
}

fn text(event: Event) -> Option<String> {
    event.dyn_into::<MessageEvent>().ok()?.data().as_string()
}

fn emit(sender: &async_channel::Sender<PlatformEvent>, generation: u64, event: MetricsEvent) {
    if let Err(error) = sender.try_send(PlatformEvent::Metrics(generation, event)) {
        log_error(&format!("无法传递实时指标：{error}"));
    }
}

/// 更新可浏览的文本摘要，实时采样不打断读屏播报。
pub(crate) fn set_summary(summary: &str) {
    if let Some(element) = document().and_then(|doc| doc.get_element_by_id("nas-metrics-summary")) {
        element.set_text_content(Some(summary));
    }
}
