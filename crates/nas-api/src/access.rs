//! 受保护路由的会话中间件与角色门禁。

use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use nas_protocol::{UserRole, UserSummary};

use crate::{ApiState, auth, error::ApiError};

pub(crate) async fn require_session(
    State(state): State<ApiState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let session = auth::session::require(&state.database, request.headers())
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "无法校验会话");
            ApiError::Internal
        })?
        .ok_or(ApiError::Unauthorized("请先登录"))?;
    request.extensions_mut().insert(session.user);
    Ok(next.run(request).await)
}

pub(crate) fn require_admin(user: &UserSummary) -> Result<(), ApiError> {
    if user.role == UserRole::Admin {
        Ok(())
    } else {
        Err(ApiError::Forbidden("需要管理员权限"))
    }
}
