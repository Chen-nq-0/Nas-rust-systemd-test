//! 网络只读信息：网卡、地址、路由与 DNS。

use axum::{Extension, Json, extract::State};
use nas_protocol::{ErrorResponse, NETWORK_OVERVIEW_PATH, NetworkOverviewResponse, UserSummary};

use crate::{ApiState, error::ApiError};

#[utoipa::path(
    get,
    path = NETWORK_OVERVIEW_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "网络只读概览", body = NetworkOverviewResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 503, description = "无法读取网络信息", body = ErrorResponse),
    )
)]
pub(crate) async fn overview(
    State(_state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<NetworkOverviewResponse>, ApiError> {
    nas_network::NetworkSource::default()
        .overview()
        .await
        .map(Json)
        .map_err(|error| {
            tracing::warn!(%error, "无法读取网络信息");
            ApiError::NetworkUnavailable
        })
}
