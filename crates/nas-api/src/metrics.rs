//! 系统指标只读接口，数据来自 `/proc`。

use std::{convert::Infallible, time::Duration};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, header},
    response::sse::{Event, KeepAlive, Sse},
};
use futures_util::{Stream, StreamExt, stream};
use nas_metrics::{Collector, Snapshot};
use nas_protocol::{
    ErrorResponse, SYSTEM_METRICS_EVENTS_PATH, SYSTEM_METRICS_PATH, SystemMetricsResponse,
};
use tokio::{sync::Mutex, time::Instant};

use crate::{ApiState, error::ApiError};

const CPU_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(crate) struct MetricsSource {
    cached: Mutex<Option<(Instant, SystemMetricsResponse)>>,
}

impl MetricsSource {
    async fn snapshot(&self, interval: Duration) -> Result<SystemMetricsResponse, ApiError> {
        let mut cache = self.cached.lock().await;
        if let Some((collected, snapshot)) = &*cache
            && collected.elapsed() < interval
        {
            return Ok(snapshot.clone());
        }
        let mut collector = Collector::system();
        collector = tokio::task::spawn_blocking(move || {
            collector.prime()?;
            Ok::<_, nas_metrics::MetricsError>(collector)
        })
        .await
        .map_err(collection_error)?
        .map_err(collection_error)?;
        tokio::time::sleep(CPU_SAMPLE_INTERVAL).await;
        let snapshot = tokio::task::spawn_blocking(move || collector.collect())
            .await
            .map_err(collection_error)?
            .map_err(collection_error)?;
        let snapshot = response(snapshot);
        *cache = Some((Instant::now(), snapshot.clone()));
        Ok(snapshot)
    }
}

fn response(snapshot: Snapshot) -> SystemMetricsResponse {
    SystemMetricsResponse {
        host_name: snapshot.host_name,
        kernel_version: snapshot.kernel_version,
        uptime_seconds: snapshot.uptime_seconds,
        cpu_cores: snapshot.cpu_cores,
        cpu_usage_percent: snapshot.cpu_usage_percent,
        memory_total_bytes: snapshot.memory.total_bytes,
        memory_available_bytes: snapshot.memory.available_bytes,
        memory_used_bytes: snapshot.memory.used_bytes,
        swap_total_bytes: snapshot.memory.swap_total_bytes,
        swap_used_bytes: snapshot.memory.swap_used_bytes,
        load_one: snapshot.load.one,
        load_five: snapshot.load.five,
        load_fifteen: snapshot.load.fifteen,
        collected_at: crate::auth::session::unix_now(),
        mounts: snapshot.mounts,
        disk_io: snapshot.disk_io,
        network: snapshot.network,
        temperatures: snapshot.temperatures,
        services: Vec::new(),
    }
}

fn collection_error(error: impl std::fmt::Display) -> ApiError {
    tracing::warn!(error = %error, "无法采集系统指标");
    ApiError::Internal
}

#[utoipa::path(
    get,
    path = SYSTEM_METRICS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "主机与资源指标", body = SystemMetricsResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 500, description = "无法读取系统指标", body = ErrorResponse),
    )
)]
pub(crate) async fn current(
    State(state): State<ApiState>,
) -> Result<
    (
        [(header::HeaderName, &'static str); 1],
        Json<SystemMetricsResponse>,
    ),
    ApiError,
> {
    let snapshot = snapshot_with_services(&state).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(snapshot)))
}

async fn snapshot_with_services(state: &ApiState) -> Result<SystemMetricsResponse, ApiError> {
    let mut snapshot = state.metrics.snapshot(state.monitoring.interval).await?;
    snapshot.services = state
        .service_monitor
        .snapshot(state.privd_socket.as_deref())
        .await;
    Ok(snapshot)
}

#[utoipa::path(
    get,
    path = SYSTEM_METRICS_EVENTS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "指标 SSE，每次连接发送完整快照", content_type = "text/event-stream", body = String),
        (status = 401, description = "尚未登录", body = ErrorResponse),
    )
)]
pub(crate) async fn events(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let shutdown = state.monitoring.shutdown.clone();
    let stream = stream::unfold(
        (state, headers, None),
        |(state, headers, next_sample)| async move {
            if let Some(next_sample) = next_sample {
                tokio::time::sleep_until(next_sample).await;
            }
            match crate::auth::session::require(&state.database, &headers).await {
                Ok(Some(_)) => {}
                Ok(None) => return None,
                Err(error) => {
                    tracing::warn!(%error, "指标订阅无法重新确认会话");
                    return None;
                }
            }
            let payload = match snapshot_with_services(&state).await {
                Ok(snapshot) => match serde_json::to_string(&snapshot) {
                    Ok(json) => Event::default().event("metrics").data(json),
                    Err(error) => {
                        tracing::warn!(%error, "无法编码指标快照");
                        Event::default()
                            .event("metrics-unavailable")
                            .data("无法编码系统指标")
                    }
                },
                Err(_) => Event::default()
                    .event("metrics-unavailable")
                    .data("暂无法读取系统指标"),
            };
            let next = Instant::now() + state.monitoring.interval;
            Some((
                Ok(payload.retry(Duration::from_secs(2))),
                (state, headers, Some(next)),
            ))
        },
    )
    .take_until(shutdown.cancelled_owned());
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
