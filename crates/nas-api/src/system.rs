//! 只读系统信息：通过 nas-privd 查询 systemd 服务状态。

use std::{path::Path, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path as UrlPath, State},
};
use nas_protocol::{
    ServiceStatusResponse, UserSummary,
    privd::{
        PRIVD_MAX_FRAME, PrivdErrorCode, PrivdRequest, PrivdResponse, decode_frame, encode_frame,
        valid_unit_name,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

use crate::{ApiState, error::ApiError};

const PRIVD_TIMEOUT: Duration = Duration::from_secs(10);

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
    let response = query(socket, &PrivdRequest::ServiceStatus { unit: unit.clone() })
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
        } => Ok(Json(ServiceStatusResponse {
            unit,
            active_state,
            sub_state,
            unit_file_state,
        })),
        PrivdResponse::Error {
            code: PrivdErrorCode::UnitNotFound,
            ..
        } => Err(ApiError::NotFound),
        PrivdResponse::Error { code, message } => {
            tracing::warn!(unit, ?code, message, "特权助手返回错误");
            Err(ApiError::PrivdUnavailable)
        }
        PrivdResponse::Pong { .. } => {
            tracing::warn!(unit, "特权助手返回了不匹配的响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

async fn query(socket: &Path, request: &PrivdRequest) -> Result<PrivdResponse, String> {
    tokio::time::timeout(PRIVD_TIMEOUT, async {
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
