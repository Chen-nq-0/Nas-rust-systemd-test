//! 系统指标只读接口，数据来自 `/proc`。

use std::time::Duration;

use axum::{Json, extract::State, http::header};
use nas_metrics::{Collector, Snapshot};
use nas_protocol::{ErrorResponse, SYSTEM_METRICS_PATH, SystemMetricsResponse};
use tokio::{sync::Mutex, time::Instant};

use crate::{ApiState, error::ApiError};

const CPU_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
const CACHE_TTL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct MetricsSource {
    cached: Mutex<Option<(Instant, SystemMetricsResponse)>>,
}

impl MetricsSource {
    async fn snapshot(&self) -> Result<SystemMetricsResponse, ApiError> {
        let mut cache = self.cached.lock().await;
        if let Some((collected, snapshot)) = &*cache
            && collected.elapsed() < CACHE_TTL
        {
            return Ok(snapshot.clone());
        }
        let mut collector = Collector::system();
        collector = tokio::task::spawn_blocking(move || {
            collector.collect()?;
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
    let snapshot = state.metrics.snapshot().await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(snapshot)))
}
