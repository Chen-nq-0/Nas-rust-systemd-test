//! 后台任务：列表查询、创建、取消与 SSE 订阅。
//!
//! 事件流使用浏览器 `EventSource`，断线由浏览器自动重连；每次 `open`
//! （包括重连成功）都会通知视图重新拉取任务列表，避免丢失断线期间的状态。

use std::cell::RefCell;

use nas_protocol::{
    CreateJobRequest, EVENTS_PATH, JOB_KIND_DATABASE_OPTIMIZE, JOBS_PATH, JobSummary, JobsResponse,
};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{Event, EventSource, MessageEvent};

use super::PlatformEvent;
use super::http::{get_json, parse_json, response_error, send};

type Listener = Closure<dyn FnMut(Event)>;

thread_local! {
    static EVENT_SOURCE: RefCell<Option<EventSource>> = const { RefCell::new(None) };
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

pub(crate) async fn list() -> Result<Vec<JobSummary>, String> {
    let body: JobsResponse = get_json(JOBS_PATH).await?;
    Ok(body.jobs)
}

pub(crate) async fn create_optimize() -> Result<JobSummary, String> {
    let body = serde_json::to_string(&CreateJobRequest {
        kind: JOB_KIND_DATABASE_OPTIMIZE.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", JOBS_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn cancel(id: &str) -> Result<JobSummary, String> {
    let path = format!("{JOBS_PATH}/{id}/cancel");
    let response = send("POST", &path, None).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

/// 建立任务事件订阅；重复调用不会创建第二个连接。
pub(crate) fn subscribe(sender: async_channel::Sender<PlatformEvent>) -> Result<(), String> {
    EVENT_SOURCE.with(|slot| {
        if slot.borrow().is_some() {
            return Ok(());
        }
        let source =
            EventSource::new(EVENTS_PATH).map_err(|_| "无法建立任务事件订阅".to_owned())?;

        let open_sender = sender.clone();
        let open = Closure::wrap(Box::new(move |_event: Event| {
            let _ = open_sender.try_send(PlatformEvent::JobsResync);
        }) as Box<dyn FnMut(Event)>);
        source
            .add_event_listener_with_callback("open", open.as_ref().unchecked_ref())
            .map_err(|_| "无法监听事件订阅建立".to_owned())?;

        let job_sender = sender.clone();
        let job = Closure::wrap(Box::new(move |event: Event| {
            let Ok(message) = event.dyn_into::<MessageEvent>() else {
                return;
            };
            let Some(text) = message.data().as_string() else {
                return;
            };
            let Ok(job) = serde_json::from_str::<JobSummary>(&text) else {
                return;
            };
            let _ = job_sender.try_send(PlatformEvent::JobEvent(job));
        }) as Box<dyn FnMut(Event)>);
        source
            .add_event_listener_with_callback("job", job.as_ref().unchecked_ref())
            .map_err(|_| "无法监听任务事件".to_owned())?;

        let error = Closure::wrap(Box::new(move |_event: Event| {
            let _ = sender.try_send(PlatformEvent::JobsOffline);
        }) as Box<dyn FnMut(Event)>);
        source
            .add_event_listener_with_callback("error", error.as_ref().unchecked_ref())
            .map_err(|_| "无法监听事件订阅错误".to_owned())?;

        LISTENERS.with(|listeners| {
            let mut listeners = listeners.borrow_mut();
            listeners.push(open);
            listeners.push(job);
            listeners.push(error);
        });
        *slot.borrow_mut() = Some(source);
        Ok(())
    })
}

/// 退出登录或会话失效时关闭事件订阅。
pub(crate) fn unsubscribe() {
    EVENT_SOURCE.with(|slot| {
        if let Some(source) = slot.borrow_mut().take() {
            source.close();
        }
    });
    LISTENERS.with(|listeners| listeners.borrow_mut().clear());
}
