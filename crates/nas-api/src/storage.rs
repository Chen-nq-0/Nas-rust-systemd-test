//! 只读存储清单、SMART 健康与受控挂载/卸载。

use std::{net::SocketAddr, path::Path, sync::Arc};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path as UrlPath, Query, State},
    http::{HeaderMap, StatusCode},
};
use nas_protocol::{
    AuditOutcome, DisksResponse, ErrorResponse, MountRequest, MountResponse, STORAGE_DISKS_PATH,
    STORAGE_MOUNTS_PATH, SmartHealth, UserSummary,
    privd::{
        PrivdErrorCode, PrivdRequest, PrivdResponse, valid_device_name, valid_filesystem,
        valid_mount_point,
    },
};
use nas_storage::StorageError;

use crate::{ApiState, access, audit, error::ApiError, system};

#[utoipa::path(
    get,
    path = STORAGE_DISKS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "块设备与分区清单", body = DisksResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 503, description = "无法读取块设备信息", body = ErrorResponse),
    )
)]
pub(crate) async fn disks(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<DisksResponse>, ApiError> {
    let sysfs = state.storage.clone();
    let disks = tokio::task::spawn_blocking(move || nas_storage::disks(&sysfs))
        .await
        .map_err(|error| {
            tracing::error!(%error, "存储清单任务失败");
            ApiError::StorageUnavailable
        })?
        .map_err(map_error)?;
    Ok(Json(DisksResponse { disks }))
}

#[utoipa::path(
    get,
    path = "/api/v1/storage/disks/{name}/smart",
    security(("cookieAuth" = [])),
    params(("name" = String, Path, description = "块设备名，例如 sda")),
    responses(
        (status = 200, description = "SMART 健康摘要", body = SmartHealth),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 422, description = "设备名无效", body = ErrorResponse),
        (status = 503, description = "无法读取 SMART 信息", body = ErrorResponse),
    )
)]
pub(crate) async fn smart(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
    UrlPath(name): UrlPath<String>,
) -> Result<Json<SmartHealth>, ApiError> {
    if !nas_storage::valid_device(&name) {
        return Err(ApiError::validation("设备名无效"));
    }
    // 生产部署中 nasd 没有设备访问权限，SMART 必须经特权助手执行；
    // 未配置特权助手的开发环境退回本地 smartctl。
    let health = match &state.privd_socket {
        Some(socket) => read_smart_via_privd(socket, &name).await?,
        None => {
            let smartctl = state.smartctl.clone();
            smartctl.read(&name).await.map_err(|error| match error {
                nas_storage::SmartError::InvalidDevice => ApiError::validation("设备名无效"),
                other => {
                    tracing::warn!(%other, device = name, "SMART 查询失败");
                    ApiError::StorageUnavailable
                }
            })?
        }
    };
    Ok(Json(health))
}

async fn read_smart_via_privd(socket: &Path, device: &str) -> Result<SmartHealth, ApiError> {
    let response = system::query(
        socket,
        &PrivdRequest::Smart {
            device: device.to_owned(),
        },
    )
    .await
    .map_err(|error| {
        tracing::warn!(error, device, "特权助手 SMART 请求失败");
        ApiError::StorageUnavailable
    })?;
    match response {
        PrivdResponse::Smart { health } => Ok(health),
        PrivdResponse::Error { code, message } => {
            tracing::warn!(device, ?code, message, "特权助手 SMART 查询失败");
            match code {
                PrivdErrorCode::InvalidRequest => Err(ApiError::Validation(message)),
                _ => Err(ApiError::StorageUnavailable),
            }
        }
        other => {
            tracing::warn!(device, ?other, "特权助手返回了不匹配的 SMART 响应");
            Err(ApiError::StorageUnavailable)
        }
    }
}

#[utoipa::path(
    post,
    path = STORAGE_MOUNTS_PATH,
    security(("cookieAuth" = [])),
    request_body = MountRequest,
    responses(
        (status = 200, description = "挂载成功", body = MountResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 409, description = "挂载失败", body = ErrorResponse),
        (status = 422, description = "参数或二次确认不合法", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn mount(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<MountRequest>,
) -> Result<Json<MountResponse>, ApiError> {
    access::require_admin(&current)?;
    validate_mount(&request)?;
    let source_ip = state.client_ip(address, &headers).to_string();
    let Some(socket) = &state.privd_socket else {
        audit_mount(
            &state,
            &current,
            &source_ip,
            "storage.mount",
            &request.mount_point,
            AuditOutcome::Failure,
            Some("特权助手不可用".to_owned()),
        )
        .await;
        return Err(ApiError::PrivdUnavailable);
    };
    let response = system::query(
        socket,
        &PrivdRequest::Mount {
            device: request.device.clone(),
            mount_point: request.mount_point.clone(),
            filesystem: request.filesystem.clone(),
        },
    )
    .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(error, mount_point = %request.mount_point, "特权助手挂载请求失败");
            audit_mount(
                &state,
                &current,
                &source_ip,
                "storage.mount",
                &request.mount_point,
                AuditOutcome::Failure,
                Some("特权助手不可用".to_owned()),
            )
            .await;
            return Err(ApiError::PrivdUnavailable);
        }
    };
    match response {
        PrivdResponse::Mounted {
            device,
            mount_point,
            filesystem,
        } => {
            audit_mount(
                &state,
                &current,
                &source_ip,
                "storage.mount",
                &mount_point,
                AuditOutcome::Success,
                Some(format!("{device} · {filesystem}")),
            )
            .await;
            Ok(Json(MountResponse {
                device,
                mount_point,
                filesystem,
            }))
        }
        PrivdResponse::Error { code, message } => {
            tracing::warn!(mount_point = %request.mount_point, ?code, message, "挂载失败");
            audit_mount(
                &state,
                &current,
                &source_ip,
                "storage.mount",
                &request.mount_point,
                AuditOutcome::Failure,
                Some(message.clone()),
            )
            .await;
            Err(map_privd_error(code, message))
        }
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的挂载响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct UnmountQuery {
    mount_point: String,
    confirm: String,
}

#[utoipa::path(
    delete,
    path = STORAGE_MOUNTS_PATH,
    security(("cookieAuth" = [])),
    params(
        ("mount_point" = String, Query, description = "受控挂载点，例如 /data/mnt/data2"),
        ("confirm" = String, Query, description = "二次确认，必须与挂载点一致"),
    ),
    responses(
        (status = 204, description = "卸载成功"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 409, description = "卸载失败", body = ErrorResponse),
        (status = 422, description = "参数或二次确认不合法", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn unmount(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<UnmountQuery>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    if !valid_mount_point(&query.mount_point) {
        return Err(ApiError::validation("挂载点必须是 /data/mnt/<名称>"));
    }
    if query.confirm != query.mount_point {
        return Err(ApiError::validation("二次确认与挂载点不一致"));
    }
    let source_ip = state.client_ip(address, &headers).to_string();
    let Some(socket) = &state.privd_socket else {
        audit_mount(
            &state,
            &current,
            &source_ip,
            "storage.unmount",
            &query.mount_point,
            AuditOutcome::Failure,
            Some("特权助手不可用".to_owned()),
        )
        .await;
        return Err(ApiError::PrivdUnavailable);
    };
    let response = system::query(
        socket,
        &PrivdRequest::Unmount {
            mount_point: query.mount_point.clone(),
        },
    )
    .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(error, mount_point = %query.mount_point, "特权助手卸载请求失败");
            audit_mount(
                &state,
                &current,
                &source_ip,
                "storage.unmount",
                &query.mount_point,
                AuditOutcome::Failure,
                Some("特权助手不可用".to_owned()),
            )
            .await;
            return Err(ApiError::PrivdUnavailable);
        }
    };
    match response {
        PrivdResponse::Unmounted { mount_point } => {
            audit_mount(
                &state,
                &current,
                &source_ip,
                "storage.unmount",
                &mount_point,
                AuditOutcome::Success,
                None,
            )
            .await;
            Ok(StatusCode::NO_CONTENT)
        }
        PrivdResponse::Error { code, message } => {
            tracing::warn!(mount_point = %query.mount_point, ?code, message, "卸载失败");
            audit_mount(
                &state,
                &current,
                &source_ip,
                "storage.unmount",
                &query.mount_point,
                AuditOutcome::Failure,
                Some(message.clone()),
            )
            .await;
            Err(map_privd_error(code, message))
        }
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的卸载响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

fn validate_mount(request: &MountRequest) -> Result<(), ApiError> {
    if !valid_device_name(&request.device) {
        return Err(ApiError::validation("设备名不合法"));
    }
    if !valid_mount_point(&request.mount_point) {
        return Err(ApiError::validation("挂载点必须是 /data/mnt/<名称>"));
    }
    if !valid_filesystem(&request.filesystem) {
        return Err(ApiError::validation("文件系统类型不受支持"));
    }
    if request.confirm != request.mount_point {
        return Err(ApiError::validation("二次确认与挂载点不一致"));
    }
    Ok(())
}

fn map_privd_error(code: PrivdErrorCode, message: String) -> ApiError {
    match code {
        PrivdErrorCode::InvalidRequest | PrivdErrorCode::DeviceNotFound => {
            ApiError::Validation(message)
        }
        PrivdErrorCode::MountFailed | PrivdErrorCode::NotMounted => {
            ApiError::ConflictMessage(message)
        }
        _ => ApiError::PrivdUnavailable,
    }
}

#[allow(clippy::too_many_arguments)]
async fn audit_mount(
    state: &ApiState,
    current: &UserSummary,
    source_ip: &str,
    action: &str,
    mount_point: &str,
    outcome: AuditOutcome,
    detail: Option<String>,
) {
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action,
            target: Some(mount_point),
            outcome,
            detail,
            source_ip: Some(source_ip.to_owned()),
        },
    )
    .await;
}

fn map_error(error: StorageError) -> ApiError {
    tracing::warn!(%error, "无法读取块设备信息");
    ApiError::StorageUnavailable
}

#[allow(dead_code)]
fn _assert_send(_: Arc<nas_storage::Sysfs>) {}
