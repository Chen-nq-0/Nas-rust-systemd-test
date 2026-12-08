//! 面板管理员管理受管账号、组与 SMB 登录的入口。

use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
};
use nas_protocol::{
    CreateLinuxUserRequest, ErrorResponse, LINUX_GROUPS_PATH, LINUX_USERS_PATH, LinuxUsersResponse,
    SetLinuxGroupsRequest, SetLinuxUserLockedRequest, SetSambaPasswordRequest, UserSummary,
    privd::{PrivdRequest, PrivdResponse},
};

use super::{confirm, record, rpc, samba_status};
use crate::{ApiState, access, error::ApiError, system};

#[utoipa::path(get, path = LINUX_USERS_PATH, security(("cookieAuth" = [])), responses(
    (status = 200, body = LinuxUsersResponse), (status = 401, body = ErrorResponse),
    (status = 403, body = ErrorResponse), (status = 503, body = ErrorResponse)
))]
pub(crate) async fn linux_users(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
) -> Result<Json<LinuxUsersResponse>, ApiError> {
    access::require_admin(&current)?;
    match rpc(&state, &PrivdRequest::LinuxUsers).await? {
        PrivdResponse::LinuxUsers { users, groups } => Ok(Json(LinuxUsersResponse {
            users,
            groups,
            samba: samba_status(&state).await,
        })),
        PrivdResponse::Error { code, message } => Err(system::map_privd_error(code, message)),
        _ => Err(ApiError::PrivdUnavailable),
    }
}

#[utoipa::path(post, path = LINUX_USERS_PATH, security(("cookieAuth" = [])),
    params(("X-NAS-Confirm" = String, Header)), request_body = CreateLinuxUserRequest,
    responses((status = 204), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse),
    (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn create_linux_user(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<CreateLinuxUserRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    check_user(&headers, &request.name)?;
    let name = request.name;
    reject_existing(&state, AccountKind::User, &name).await?;
    change(
        &state,
        &current,
        state.client_ip(address, &headers),
        "linux_user.create",
        &name,
        PrivdRequest::CreateLinuxUser { name: name.clone() },
    )
    .await
}

#[utoipa::path(post, path = "/api/v1/linux-users/{name}/lock", security(("cookieAuth" = [])),
    params(("name" = String, Path), ("X-NAS-Confirm" = String, Header)), request_body = SetLinuxUserLockedRequest,
    responses((status = 204), (status = 403, body = ErrorResponse), (status = 404, body = ErrorResponse),
    (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn set_linux_user_locked(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<SetLinuxUserLockedRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    check_user(&headers, &name)?;
    let action = if request.locked {
        "linux_user.lock"
    } else {
        "linux_user.unlock"
    };
    change(
        &state,
        &current,
        state.client_ip(address, &headers),
        action,
        &name,
        PrivdRequest::SetLinuxUserLocked {
            name: name.clone(),
            locked: request.locked,
        },
    )
    .await
}

#[utoipa::path(delete, path = "/api/v1/linux-users/{name}", security(("cookieAuth" = [])),
    params(("name" = String, Path), ("X-NAS-Confirm" = String, Header)),
    responses((status = 204), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse),
    (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn delete_linux_user(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    check_user(&headers, &name)?;
    change(
        &state,
        &current,
        state.client_ip(address, &headers),
        "linux_user.delete",
        &name,
        PrivdRequest::DeleteLinuxUser { name: name.clone() },
    )
    .await
}

#[utoipa::path(post, path = "/api/v1/linux-users/{name}/smb-password", security(("cookieAuth" = [])),
    params(("name" = String, Path), ("X-NAS-Confirm" = String, Header)), request_body = SetSambaPasswordRequest,
    responses((status = 204), (status = 403, body = ErrorResponse), (status = 404, body = ErrorResponse),
    (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn set_samba_password(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<SetSambaPasswordRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    check_user(&headers, &name)?;
    if !nas_users::valid_password(&request.password) {
        return Err(ApiError::validation(
            "SMB 密码需为 8–128 个字符且不含控制字符",
        ));
    }
    change(
        &state,
        &current,
        state.client_ip(address, &headers),
        "samba.password",
        &name,
        PrivdRequest::SetSambaPassword {
            name: name.clone(),
            password: request.password,
        },
    )
    .await
}

#[utoipa::path(post, path = LINUX_GROUPS_PATH, security(("cookieAuth" = [])),
    params(("X-NAS-Confirm" = String, Header)), request_body = CreateLinuxUserRequest,
    responses((status = 204), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse),
    (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn create_linux_group(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<CreateLinuxUserRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    check_group(&headers, &request.name)?;
    let name = request.name;
    reject_existing(&state, AccountKind::Group, &name).await?;
    change(
        &state,
        &current,
        state.client_ip(address, &headers),
        "linux_group.create",
        &name,
        PrivdRequest::CreateLinuxGroup { name: name.clone() },
    )
    .await
}

#[utoipa::path(delete, path = "/api/v1/linux-groups/{name}", security(("cookieAuth" = [])),
    params(("name" = String, Path), ("X-NAS-Confirm" = String, Header)), responses(
        (status = 204), (status = 403, body = ErrorResponse), (status = 409, body = ErrorResponse), (status = 422, body = ErrorResponse)
))]
pub(crate) async fn delete_linux_group(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    check_group(&headers, &name)?;
    change(
        &state,
        &current,
        state.client_ip(address, &headers),
        "linux_group.delete",
        &name,
        PrivdRequest::DeleteLinuxGroup { name: name.clone() },
    )
    .await
}

#[utoipa::path(put, path = "/api/v1/linux-users/{name}/groups", security(("cookieAuth" = [])),
    params(("name" = String, Path), ("X-NAS-Confirm" = String, Header)), request_body = SetLinuxGroupsRequest,
    responses((status = 204), (status = 403, body = ErrorResponse), (status = 404, body = ErrorResponse),
    (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn set_linux_groups(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<SetLinuxGroupsRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    check_user(&headers, &name)?;
    if request.groups.len() > 16 {
        return Err(ApiError::validation(
            "每个账号最多加入 16 个以 nas-smb- 开头的共享组",
        ));
    }
    if request
        .groups
        .iter()
        .any(|group| !nas_users::valid_managed_group_name(group))
    {
        return Err(ApiError::validation(
            "组成员只能是本系统创建的 nas-smb- 共享组",
        ));
    }
    change(
        &state,
        &current,
        state.client_ip(address, &headers),
        "linux_user.groups",
        &name,
        PrivdRequest::SetLinuxGroups {
            name: name.clone(),
            groups: request.groups,
        },
    )
    .await
}

fn check_user(headers: &HeaderMap, name: &str) -> Result<(), ApiError> {
    if !nas_users::valid_user_name(name) {
        return Err(ApiError::validation("用户名无效或属于保留账号"));
    }
    confirm(headers, name)
}

fn check_group(headers: &HeaderMap, name: &str) -> Result<(), ApiError> {
    if !nas_users::valid_managed_group_name(name) {
        return Err(ApiError::validation("受管组名须以 nas-smb- 开头"));
    }
    confirm(headers, name)
}

/// 创建目标类别。
#[derive(Clone, Copy)]
enum AccountKind {
    User,
    Group,
}

/// 创建前核对同名账号/组，避免把「已存在」上报成创建成功。
async fn reject_existing(state: &ApiState, kind: AccountKind, name: &str) -> Result<(), ApiError> {
    match rpc(state, &PrivdRequest::LinuxUsers).await? {
        PrivdResponse::LinuxUsers { users, groups } => {
            let exists = match kind {
                AccountKind::User => users.iter().any(|user| user.name == name),
                AccountKind::Group => groups.iter().any(|group| group.name == name),
            };
            if exists {
                return Err(match kind {
                    AccountKind::User => ApiError::Conflict("同名受管账号已存在"),
                    AccountKind::Group => ApiError::Conflict("同名受管组已存在"),
                });
            }
            Ok(())
        }
        PrivdResponse::Error { code, message } => Err(system::map_privd_error(code, message)),
        _ => Err(ApiError::PrivdUnavailable),
    }
}

async fn change(
    state: &ApiState,
    current: &UserSummary,
    address: std::net::IpAddr,
    action: &str,
    target: &str,
    request: PrivdRequest,
) -> Result<StatusCode, ApiError> {
    let _guard = state.share_changes.lock().await;
    if super::pending(&state.database).await?.is_some() {
        return Err(ApiError::ShareApplyPending);
    }
    let result = match rpc(state, &request).await {
        Ok(PrivdResponse::Error { code, message }) => Err(system::map_privd_error(code, message)),
        Ok(response) if confirmed_response(&request, target, &response) => {
            Ok(StatusCode::NO_CONTENT)
        }
        Ok(_) => Err(ApiError::PrivdUnavailable),
        Err(error) => Err(error),
    };
    record(state, current, address.to_string(), action, target, &result).await;
    result
}

fn confirmed_response(request: &PrivdRequest, target: &str, response: &PrivdResponse) -> bool {
    match (request, response) {
        (PrivdRequest::CreateLinuxUser { .. }, PrivdResponse::LinuxUserChanged { name, .. }) => {
            name == target
        }
        (
            PrivdRequest::SetLinuxUserLocked { locked, .. },
            PrivdResponse::LinuxUserChanged {
                name,
                locked: actual,
            },
        ) => name == target && locked == actual,
        (PrivdRequest::DeleteLinuxUser { .. }, PrivdResponse::LinuxUserDeleted { name })
        | (PrivdRequest::SetSambaPassword { .. }, PrivdResponse::SambaPasswordSet { name })
        | (
            PrivdRequest::CreateLinuxGroup { .. } | PrivdRequest::DeleteLinuxGroup { .. },
            PrivdResponse::LinuxGroupChanged { name },
        )
        | (PrivdRequest::SetLinuxGroups { .. }, PrivdResponse::LinuxGroupsChanged { name }) => {
            name == target
        }
        _ => false,
    }
}
