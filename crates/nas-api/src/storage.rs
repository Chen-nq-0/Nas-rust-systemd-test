//! 只读存储清单与 SMART 健康。

use std::sync::Arc;

use axum::{Extension, Json, extract::Path as UrlPath, extract::State};
use nas_protocol::{DisksResponse, ErrorResponse, STORAGE_DISKS_PATH, SmartHealth, UserSummary};
use nas_storage::StorageError;

use crate::{ApiState, error::ApiError};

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
    Extension(_current): Extension<UserSummary>,
    UrlPath(name): UrlPath<String>,
) -> Result<Json<SmartHealth>, ApiError> {
    if !nas_storage::valid_device(&name) {
        return Err(ApiError::validation("设备名无效"));
    }
    let health = nas_storage::smart(&name)
        .await
        .map_err(|error| match error {
            nas_storage::SmartError::InvalidDevice => ApiError::validation("设备名无效"),
            other => {
                tracing::warn!(%other, device = name, "SMART 查询失败");
                ApiError::StorageUnavailable
            }
        })?;
    Ok(Json(health))
}

fn map_error(error: StorageError) -> ApiError {
    tracing::warn!(%error, "无法读取块设备信息");
    ApiError::StorageUnavailable
}

#[allow(dead_code)]
fn _assert_send(_: Arc<nas_storage::Sysfs>) {}
