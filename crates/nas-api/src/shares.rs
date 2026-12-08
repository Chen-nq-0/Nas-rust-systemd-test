//! 共享与 Linux 用户管理：管理员写操作、审计与 Samba 状态。
//!
//! 共享配置以 SQLite 为准，写操作后由 `nas-privd` 渲染并校验 `rust-nas.conf`；
//! 写入失败会回滚数据库，避免数据库与配置文件不一致。

use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path as UrlPath, State},
    http::{HeaderMap, StatusCode},
};
use nas_protocol::{
    AuditOutcome, CreateLinuxUserRequest, ErrorResponse, LINUX_USERS_PATH, LinuxUsersResponse,
    SHARES_PATH, SambaStatusInfo, SetLinuxUserLockedRequest, SetSambaPasswordRequest, ShareSpec,
    SharesResponse, UserSummary,
    privd::{PrivdRequest, PrivdResponse},
};
use sqlx::SqlitePool;

use crate::{ApiState, access, audit, error::ApiError, system};

type ShareRow = (String, String, i64, String, String, String, i64);

fn row_to_spec(row: ShareRow) -> ShareSpec {
    let (name, path, read_only, valid_users, valid_groups, create_mask, browseable) = row;
    ShareSpec {
        name,
        path,
        read_only: read_only != 0,
        valid_users: split_list(&valid_users),
        valid_groups: split_list(&valid_groups),
        create_mask,
        browseable: browseable != 0,
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

fn join_list(values: &[String]) -> String {
    values.join(",")
}

async fn load_shares(pool: &SqlitePool) -> Result<Vec<ShareSpec>, ApiError> {
    let rows: Vec<ShareRow> = sqlx::query_as(
        "SELECT name, path, read_only, valid_users, valid_groups, create_mask, browseable \
         FROM shares ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .map_err(|error| {
        tracing::error!(%error, "无法读取共享列表");
        ApiError::DatabaseUnavailable
    })?;
    Ok(rows.into_iter().map(row_to_spec).collect())
}

async fn fetch_share(pool: &SqlitePool, name: &str) -> Result<Option<ShareSpec>, ApiError> {
    let row: Option<ShareRow> = sqlx::query_as(
        "SELECT name, path, read_only, valid_users, valid_groups, create_mask, browseable \
         FROM shares WHERE name = ?1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await
    .map_err(|error| {
        tracing::error!(%error, name, "无法读取共享");
        ApiError::DatabaseUnavailable
    })?;
    Ok(row.map(row_to_spec))
}

async fn insert_share(pool: &SqlitePool, spec: &ShareSpec) -> Result<(), ApiError> {
    let now = crate::auth::session::unix_now();
    sqlx::query(
        "INSERT INTO shares \
         (name, path, read_only, valid_users, valid_groups, create_mask, browseable, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
    )
    .bind(&spec.name)
    .bind(&spec.path)
    .bind(i64::from(spec.read_only))
    .bind(join_list(&spec.valid_users))
    .bind(join_list(&spec.valid_groups))
    .bind(&spec.create_mask)
    .bind(i64::from(spec.browseable))
    .bind(now)
    .execute(pool)
    .await
    .map_err(|error| {
        tracing::error!(%error, name = %spec.name, "无法写入共享");
        ApiError::DatabaseUnavailable
    })?;
    Ok(())
}

async fn update_share(pool: &SqlitePool, spec: &ShareSpec) -> Result<(), ApiError> {
    let now = crate::auth::session::unix_now();
    sqlx::query(
        "UPDATE shares SET path = ?2, read_only = ?3, valid_users = ?4, valid_groups = ?5, \
         create_mask = ?6, browseable = ?7, updated_at = ?8 WHERE name = ?1",
    )
    .bind(&spec.name)
    .bind(&spec.path)
    .bind(i64::from(spec.read_only))
    .bind(join_list(&spec.valid_users))
    .bind(join_list(&spec.valid_groups))
    .bind(&spec.create_mask)
    .bind(i64::from(spec.browseable))
    .bind(now)
    .execute(pool)
    .await
    .map_err(|error| {
        tracing::error!(%error, name = %spec.name, "无法更新共享");
        ApiError::DatabaseUnavailable
    })?;
    Ok(())
}

async fn delete_share_row(pool: &SqlitePool, name: &str) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM shares WHERE name = ?1")
        .bind(name)
        .execute(pool)
        .await
        .map_err(|error| {
            tracing::error!(%error, name, "无法删除共享");
            ApiError::DatabaseUnavailable
        })?;
    Ok(())
}

/// 把当前数据库中的共享同步到 Samba 配置。失败时由调用方回滚数据库。
async fn sync_shares(state: &ApiState) -> Result<(), ApiError> {
    let shares = load_shares(&state.database).await?;
    let Some(socket) = &state.privd_socket else {
        return Err(ApiError::PrivdUnavailable);
    };
    let response = system::query(socket, &PrivdRequest::WriteShares { shares })
        .await
        .map_err(|error| {
            tracing::warn!(%error, "共享配置写入请求失败");
            ApiError::PrivdUnavailable
        })?;
    match response {
        PrivdResponse::SharesWritten { .. } => Ok(()),
        PrivdResponse::Error { code, message } => Err(system::map_privd_error(code, message)),
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的共享响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

fn unknown_samba() -> SambaStatusInfo {
    SambaStatusInfo {
        installed: false,
        active_state: "unknown".to_owned(),
        sub_state: "unknown".to_owned(),
    }
}

async fn samba_status(state: &ApiState) -> SambaStatusInfo {
    let Some(socket) = &state.privd_socket else {
        return unknown_samba();
    };
    match system::query(socket, &PrivdRequest::SambaStatus).await {
        Ok(PrivdResponse::SambaStatus {
            installed,
            active_state,
            sub_state,
        }) => SambaStatusInfo {
            installed,
            active_state,
            sub_state,
        },
        _ => unknown_samba(),
    }
}

#[allow(clippy::too_many_arguments)]
async fn record_audit(
    state: &ApiState,
    current: &UserSummary,
    source_ip: &str,
    action: &str,
    target: Option<&str>,
    outcome: AuditOutcome,
    detail: Option<String>,
) {
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action,
            target,
            outcome,
            detail,
            source_ip: Some(source_ip.to_owned()),
        },
    )
    .await;
}

#[utoipa::path(
    get,
    path = SHARES_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "共享列表与 Samba 状态", body = SharesResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
    )
)]
pub(crate) async fn list(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<SharesResponse>, ApiError> {
    Ok(Json(SharesResponse {
        shares: load_shares(&state.database).await?,
        samba: samba_status(&state).await,
    }))
}

#[utoipa::path(
    post,
    path = SHARES_PATH,
    security(("cookieAuth" = [])),
    request_body = ShareSpec,
    responses(
        (status = 200, description = "共享已创建", body = ShareSpec),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 409, description = "同名共享已存在或配置写入失败", body = ErrorResponse),
        (status = 422, description = "共享参数不合法", body = ErrorResponse),
        (status = 503, description = "特权助手或 Samba 不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn create(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(spec): Json<ShareSpec>,
) -> Result<Json<ShareSpec>, ApiError> {
    access::require_admin(&current)?;
    nas_shares::validate(&spec).map_err(|message| ApiError::Validation(message.to_owned()))?;
    let source_ip = state.client_ip(address, &headers).to_string();
    if fetch_share(&state.database, &spec.name).await?.is_some() {
        return Err(ApiError::Conflict("同名共享已存在"));
    }
    insert_share(&state.database, &spec).await?;
    if let Err(error) = sync_shares(&state).await {
        let _ = delete_share_row(&state.database, &spec.name).await;
        record_audit(
            &state,
            &current,
            &source_ip,
            "share.create",
            Some(&spec.name),
            AuditOutcome::Failure,
            Some(format!("{error:?}")),
        )
        .await;
        return Err(error);
    }
    record_audit(
        &state,
        &current,
        &source_ip,
        "share.create",
        Some(&spec.name),
        AuditOutcome::Success,
        Some(spec.path.clone()),
    )
    .await;
    Ok(Json(spec))
}

#[utoipa::path(
    patch,
    path = "/api/v1/shares/{name}",
    security(("cookieAuth" = [])),
    params(("name" = String, Path, description = "共享名")),
    request_body = ShareSpec,
    responses(
        (status = 200, description = "共享已更新", body = ShareSpec),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "共享不存在", body = ErrorResponse),
        (status = 409, description = "配置写入失败", body = ErrorResponse),
        (status = 422, description = "共享参数不合法", body = ErrorResponse),
        (status = 503, description = "特权助手或 Samba 不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn update(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(name): UrlPath<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(mut spec): Json<ShareSpec>,
) -> Result<Json<ShareSpec>, ApiError> {
    access::require_admin(&current)?;
    spec.name = name.clone();
    nas_shares::validate(&spec).map_err(|message| ApiError::Validation(message.to_owned()))?;
    let source_ip = state.client_ip(address, &headers).to_string();
    let Some(previous) = fetch_share(&state.database, &name).await? else {
        return Err(ApiError::NotFound);
    };
    update_share(&state.database, &spec).await?;
    if let Err(error) = sync_shares(&state).await {
        let _ = update_share(&state.database, &previous).await;
        record_audit(
            &state,
            &current,
            &source_ip,
            "share.update",
            Some(&name),
            AuditOutcome::Failure,
            Some(format!("{error:?}")),
        )
        .await;
        return Err(error);
    }
    record_audit(
        &state,
        &current,
        &source_ip,
        "share.update",
        Some(&name),
        AuditOutcome::Success,
        Some(spec.path.clone()),
    )
    .await;
    Ok(Json(spec))
}

#[utoipa::path(
    delete,
    path = "/api/v1/shares/{name}",
    security(("cookieAuth" = [])),
    params(("name" = String, Path, description = "共享名")),
    responses(
        (status = 204, description = "共享已删除"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "共享不存在", body = ErrorResponse),
        (status = 409, description = "配置写入失败", body = ErrorResponse),
        (status = 503, description = "特权助手或 Samba 不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn delete(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(name): UrlPath<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    let source_ip = state.client_ip(address, &headers).to_string();
    let Some(previous) = fetch_share(&state.database, &name).await? else {
        return Err(ApiError::NotFound);
    };
    delete_share_row(&state.database, &name).await?;
    if let Err(error) = sync_shares(&state).await {
        let _ = insert_share(&state.database, &previous).await;
        record_audit(
            &state,
            &current,
            &source_ip,
            "share.delete",
            Some(&name),
            AuditOutcome::Failure,
            Some(format!("{error:?}")),
        )
        .await;
        return Err(error);
    }
    record_audit(
        &state,
        &current,
        &source_ip,
        "share.delete",
        Some(&name),
        AuditOutcome::Success,
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = LINUX_USERS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "Linux 用户与 Samba 账号", body = LinuxUsersResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn linux_users(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<LinuxUsersResponse>, ApiError> {
    let Some(socket) = &state.privd_socket else {
        return Err(ApiError::PrivdUnavailable);
    };
    let response = system::query(socket, &PrivdRequest::LinuxUsers)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "Linux 用户列表请求失败");
            ApiError::PrivdUnavailable
        })?;
    let users = match response {
        PrivdResponse::LinuxUsers { users } => users,
        PrivdResponse::Error { code, message } => {
            return Err(system::map_privd_error(code, message));
        }
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的用户响应");
            return Err(ApiError::PrivdUnavailable);
        }
    };
    Ok(Json(LinuxUsersResponse {
        users,
        samba: samba_status(&state).await,
    }))
}

#[utoipa::path(
    post,
    path = LINUX_USERS_PATH,
    security(("cookieAuth" = [])),
    request_body = CreateLinuxUserRequest,
    responses(
        (status = 204, description = "用户已创建"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 409, description = "用户已存在", body = ErrorResponse),
        (status = 422, description = "用户名不合法", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn create_linux_user(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<CreateLinuxUserRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    if !nas_users::valid_user_name(&request.name) {
        return Err(ApiError::validation("用户名不合法或属于保留账号"));
    }
    let source_ip = state.client_ip(address, &headers).to_string();
    let result = call_privd(
        &state,
        PrivdRequest::CreateLinuxUser {
            name: request.name.clone(),
        },
    )
    .await;
    finish_user_operation(
        &state,
        &current,
        &source_ip,
        "linux_user.create",
        &request.name,
        result,
    )
    .await
}

#[utoipa::path(
    post,
    path = "/api/v1/linux-users/{name}/lock",
    security(("cookieAuth" = [])),
    params(("name" = String, Path, description = "Linux 用户名")),
    request_body = SetLinuxUserLockedRequest,
    responses(
        (status = 204, description = "锁定状态已更新"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "用户不存在", body = ErrorResponse),
        (status = 422, description = "参数不合法", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn set_linux_user_locked(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(name): UrlPath<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<SetLinuxUserLockedRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    if !nas_users::valid_user_name(&name) {
        return Err(ApiError::validation("用户名不合法或属于保留账号"));
    }
    let source_ip = state.client_ip(address, &headers).to_string();
    let action = if request.locked {
        "linux_user.lock"
    } else {
        "linux_user.unlock"
    };
    let result = call_privd(
        &state,
        PrivdRequest::SetLinuxUserLocked {
            name: name.clone(),
            locked: request.locked,
        },
    )
    .await;
    finish_user_operation(&state, &current, &source_ip, action, &name, result).await
}

#[utoipa::path(
    delete,
    path = "/api/v1/linux-users/{name}",
    security(("cookieAuth" = [])),
    params(("name" = String, Path, description = "Linux 用户名")),
    responses(
        (status = 204, description = "用户已删除"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "用户不存在", body = ErrorResponse),
        (status = 422, description = "用户名不合法", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn delete_linux_user(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(name): UrlPath<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    if !nas_users::valid_user_name(&name) {
        return Err(ApiError::validation("用户名不合法或属于保留账号"));
    }
    let source_ip = state.client_ip(address, &headers).to_string();
    let result = call_privd(&state, PrivdRequest::DeleteLinuxUser { name: name.clone() }).await;
    finish_user_operation(
        &state,
        &current,
        &source_ip,
        "linux_user.delete",
        &name,
        result,
    )
    .await
}

#[utoipa::path(
    post,
    path = "/api/v1/linux-users/{name}/smb-password",
    security(("cookieAuth" = [])),
    params(("name" = String, Path, description = "Linux 用户名")),
    request_body = SetSambaPasswordRequest,
    responses(
        (status = 204, description = "SMB 密码已更新"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "用户不存在", body = ErrorResponse),
        (status = 422, description = "密码不合法", body = ErrorResponse),
        (status = 503, description = "特权助手或 Samba 不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn set_samba_password(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(name): UrlPath<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<SetSambaPasswordRequest>,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    if !nas_users::valid_user_name(&name) {
        return Err(ApiError::validation("用户名不合法或属于保留账号"));
    }
    if !nas_users::valid_password(&request.password) {
        return Err(ApiError::validation(
            "SMB 密码需为 8-128 个字符，且不能包含换行",
        ));
    }
    let source_ip = state.client_ip(address, &headers).to_string();
    // 密码只存在于本次请求与 privd 的 stdin，不进入审计与日志。
    let result = call_privd(
        &state,
        PrivdRequest::SetSambaPassword {
            name: name.clone(),
            password: request.password,
        },
    )
    .await;
    finish_user_operation(
        &state,
        &current,
        &source_ip,
        "samba.password",
        &name,
        result,
    )
    .await
}

async fn call_privd(state: &ApiState, request: PrivdRequest) -> Result<PrivdResponse, ApiError> {
    let Some(socket) = &state.privd_socket else {
        return Err(ApiError::PrivdUnavailable);
    };
    system::query(socket, &request).await.map_err(|error| {
        tracing::warn!(%error, "特权助手用户请求失败");
        ApiError::PrivdUnavailable
    })
}

async fn finish_user_operation(
    state: &ApiState,
    current: &UserSummary,
    source_ip: &str,
    action: &str,
    name: &str,
    result: Result<PrivdResponse, ApiError>,
) -> Result<StatusCode, ApiError> {
    match result {
        Ok(response) => {
            match response {
                PrivdResponse::LinuxUserChanged { .. }
                | PrivdResponse::LinuxUserDeleted { .. }
                | PrivdResponse::SambaPasswordSet { .. } => {}
                PrivdResponse::Error { code, message } => {
                    record_audit(
                        state,
                        current,
                        source_ip,
                        action,
                        Some(name),
                        AuditOutcome::Failure,
                        Some(message.clone()),
                    )
                    .await;
                    return Err(system::map_privd_error(code, message));
                }
                other => {
                    tracing::warn!(?other, "特权助手返回了不匹配的用户响应");
                    return Err(ApiError::PrivdUnavailable);
                }
            }
            record_audit(
                state,
                current,
                source_ip,
                action,
                Some(name),
                AuditOutcome::Success,
                None,
            )
            .await;
            Ok(StatusCode::NO_CONTENT)
        }
        Err(error) => {
            record_audit(
                state,
                current,
                source_ip,
                action,
                Some(name),
                AuditOutcome::Failure,
                Some(format!("{error:?}")),
            )
            .await;
            Err(error)
        }
    }
}
