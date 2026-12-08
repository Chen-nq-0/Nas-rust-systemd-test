//! 只读系统信息：通过 nas-privd 查询 systemd 服务状态。

use std::{path::Path, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path as UrlPath, Query, State},
};
use nas_protocol::{
    KeyServiceMetrics, KeyServiceState, ServiceStatusResponse, SystemLogsResponse, UserSummary,
    privd::{
        PRIVD_MAX_FRAME, PrivdErrorCode, PrivdRequest, PrivdResponse, decode_frame, encode_frame,
        valid_unit_name,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::Mutex,
    time::Instant,
};

use serde::Deserialize;

use crate::{ApiState, error::ApiError};

const PRIVD_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
pub(crate) struct LogsQuery {
    unit: Option<String>,
}

#[utoipa::path(
    get,
    path = nas_protocol::SYSTEM_LOGS_PATH,
    security(("cookieAuth" = [])),
    params(("unit" = Option<String>, Query, description = "nasd.service 或 nas-privd.service")),
    responses(
        (status = 200, description = "最近运行日志", body = SystemLogsResponse),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限或 unit 不在白名单", body = nas_protocol::ErrorResponse),
        (status = 503, description = "特权助手不可用", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn logs(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Query(query): Query<LogsQuery>,
) -> Result<Json<SystemLogsResponse>, ApiError> {
    crate::access::require_admin(&current)?;
    let unit = query.unit.unwrap_or_else(|| "nasd.service".to_owned());
    if !nas_protocol::SYSTEM_LOG_UNITS.contains(&unit.as_str()) {
        return Err(ApiError::validation(
            "只允许读取 nasd.service 与 nas-privd.service 的日志。",
        ));
    }
    let Some(socket) = &state.privd_socket else {
        return Err(ApiError::PrivdUnavailable);
    };
    let response = query_privd(socket, &PrivdRequest::ServiceLogs { unit: unit.clone() }).await?;
    match response {
        PrivdResponse::ServiceLogs {
            unit,
            lines,
            truncated,
        } => Ok(Json(SystemLogsResponse {
            unit,
            lines,
            truncated,
            collected_at: crate::auth::session::unix_now(),
        })),
        PrivdResponse::Error { code, message } => Err(map_privd_error(code, message)),
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的日志响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

async fn query_privd(socket: &Path, request: &PrivdRequest) -> Result<PrivdResponse, ApiError> {
    query(socket, request).await.map_err(|error| {
        tracing::warn!(error, "特权助手日志请求失败");
        ApiError::PrivdUnavailable
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/system/services/{unit}",
    security(("cookieAuth" = [])),
    params(("unit" = String, Path, description = "systemd unit 名称")),
    responses(
        (status = 200, description = "服务状态", body = ServiceStatusResponse),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 404, description = "unit 不存在", body = nas_protocol::ErrorResponse),
        (status = 422, description = "unit 名称不合法", body = nas_protocol::ErrorResponse),
        (status = 503, description = "特权助手不可用", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn service_status(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
    UrlPath(unit): UrlPath<String>,
) -> Result<Json<ServiceStatusResponse>, ApiError> {
    if !valid_unit_name(&unit) {
        return Err(ApiError::validation("systemd unit 名称不合法"));
    }
    let Some(socket) = &state.privd_socket else {
        return Err(ApiError::PrivdUnavailable);
    };
    read_service_status(socket, &unit).await.map(Json)
}

async fn read_service_status(socket: &Path, unit: &str) -> Result<ServiceStatusResponse, ApiError> {
    let response = query(
        socket,
        &PrivdRequest::ServiceStatus {
            unit: unit.to_owned(),
        },
    )
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, unit, "特权助手请求失败");
        ApiError::PrivdUnavailable
    })?;
    match response {
        PrivdResponse::ServiceStatus {
            unit,
            active_state,
            sub_state,
            unit_file_state,
        } => Ok(ServiceStatusResponse {
            unit,
            active_state,
            sub_state,
            unit_file_state,
        }),
        PrivdResponse::Error {
            code: PrivdErrorCode::UnitNotFound,
            ..
        } => Err(ApiError::NotFound),
        PrivdResponse::Error { code, message } => {
            tracing::warn!(unit, ?code, message, "特权助手返回错误");
            Err(ApiError::PrivdUnavailable)
        }
        other => {
            tracing::warn!(unit, ?other, "特权助手返回了不匹配的响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

const KEY_UNITS: [&str; 5] = [
    "nasd.service",
    "nas-privd.service",
    "systemd-networkd.service",
    "sshd.service",
    "smb.service",
];
const SERVICE_CACHE_TTL: Duration = Duration::from_secs(30);
const OVERVIEW_UNIT_TIMEOUT: Duration = Duration::from_millis(700);

#[derive(Default)]
pub(crate) struct ServiceMonitor {
    cached: Mutex<Option<(Instant, Vec<KeyServiceMetrics>)>>,
}

impl ServiceMonitor {
    pub(crate) async fn snapshot(&self, socket: Option<&Path>) -> Vec<KeyServiceMetrics> {
        let mut cached = self.cached.lock().await;
        if let Some((sampled, services)) = &*cached
            && sampled.elapsed() < SERVICE_CACHE_TTL
        {
            return services.clone();
        }
        let mut services = Vec::with_capacity(KEY_UNITS.len());
        for unit in KEY_UNITS {
            let state = if let Some(socket) = socket {
                match tokio::time::timeout(OVERVIEW_UNIT_TIMEOUT, read_service_status(socket, unit))
                    .await
                {
                    Ok(Ok(status)) if status.unit == unit => KeyServiceState::Known {
                        active_state: status.active_state,
                        sub_state: status.sub_state,
                    },
                    Ok(Err(ApiError::NotFound)) => KeyServiceState::NotFound,
                    Ok(_) | Err(_) => KeyServiceState::Unavailable,
                }
            } else {
                KeyServiceState::Unavailable
            };
            services.push(KeyServiceMetrics {
                unit: unit.to_owned(),
                state,
            });
        }
        *cached = Some((Instant::now(), services.clone()));
        services
    }
}

/// 把特权助手的结构化错误映射为 HTTP 错误；存储与共享接口共用。
pub(crate) fn map_privd_error(code: PrivdErrorCode, message: String) -> ApiError {
    match code {
        PrivdErrorCode::InvalidRequest | PrivdErrorCode::DeviceNotFound => {
            ApiError::Validation(message)
        }
        PrivdErrorCode::UserNotFound | PrivdErrorCode::UnitNotFound => ApiError::NotFound,
        PrivdErrorCode::TransactionNotFound => ApiError::NetworkTransactionNotFound,
        PrivdErrorCode::UserExists => ApiError::ConflictMessage(message),
        PrivdErrorCode::SambaUnavailable => ApiError::SambaUnavailable,
        PrivdErrorCode::ApplyUncertain => ApiError::ShareApplyPending,
        PrivdErrorCode::MountFailed
        | PrivdErrorCode::NotMounted
        | PrivdErrorCode::ConfigInvalid
        | PrivdErrorCode::OperationFailed => ApiError::ConflictMessage(message),
        PrivdErrorCode::Unauthorized => ApiError::Forbidden("特权助手拒绝了请求"),
        PrivdErrorCode::SystemdUnavailable | PrivdErrorCode::SmartFailed => {
            ApiError::PrivdUnavailable
        }
    }
}

pub(crate) async fn query(socket: &Path, request: &PrivdRequest) -> Result<PrivdResponse, String> {
    query_with_timeout(socket, request, PRIVD_TIMEOUT).await
}

pub(crate) async fn query_with_timeout(
    socket: &Path,
    request: &PrivdRequest,
    timeout: Duration,
) -> Result<PrivdResponse, String> {
    tokio::time::timeout(timeout, async {
        let mut stream = UnixStream::connect(socket)
            .await
            .map_err(|error| format!("无法连接特权助手：{error}"))?;
        let frame = encode_frame(request).map_err(|error| format!("无法编码请求：{error}"))?;
        stream
            .write_all(&frame)
            .await
            .map_err(|error| format!("无法发送请求：{error}"))?;
        stream
            .flush()
            .await
            .map_err(|error| format!("无法刷新连接：{error}"))?;
        let mut length = [0u8; 4];
        stream
            .read_exact(&mut length)
            .await
            .map_err(|error| format!("无法读取响应长度：{error}"))?;
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > PRIVD_MAX_FRAME {
            return Err("特权助手响应长度不合法".to_owned());
        }
        let mut body = vec![0u8; length];
        stream
            .read_exact(&mut body)
            .await
            .map_err(|error| format!("无法读取响应体：{error}"))?;
        decode_frame(&body).map_err(|error| format!("无法解析响应：{error}"))
    })
    .await
    .map_err(|_| "特权助手请求超时".to_owned())?
}
