//! 用户管理接口，仅管理员可读写。

use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path, State},
    http::StatusCode,
};
use nas_protocol::{
    CreateUserRequest, USERS_PATH, UpdateUserRequest, UserRole, UserSummary, UsersResponse,
};

use crate::{
    ApiState, access, audit,
    auth::{password, session},
    error::ApiError,
};

#[utoipa::path(
    get,
    path = USERS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "用户列表", body = UsersResponse),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn list(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
) -> Result<Json<UsersResponse>, ApiError> {
    access::require_admin(&current)?;
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as("SELECT id, username, role, disabled FROM users ORDER BY username")
            .fetch_all(&state.database)
            .await
            .map_err(|error| internal("无法读取用户列表", &error))?;
    let users = rows
        .into_iter()
        .map(|(id, username, role, disabled)| {
            session::role_from_db(&role)
                .map(|role| UserSummary {
                    id,
                    username,
                    role,
                    disabled: disabled != 0,
                })
                .ok_or_else(|| internal("数据库中存在未知角色", &role))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(UsersResponse { users }))
}

#[utoipa::path(
    post,
    path = USERS_PATH,
    security(("cookieAuth" = [])),
    request_body = CreateUserRequest,
    responses(
        (status = 200, description = "用户已创建", body = UserSummary),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = nas_protocol::ErrorResponse),
        (status = 409, description = "用户名已存在", body = nas_protocol::ErrorResponse),
        (status = 422, description = "用户名或密码不符合要求", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn create(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<CreateUserRequest>,
) -> Result<Json<UserSummary>, ApiError> {
    access::require_admin(&current)?;
    let username = payload.username.trim().to_owned();
    password::validate_username(&username).map_err(ApiError::validation)?;
    password::validate_password(&payload.password).map_err(ApiError::validation)?;
    let password_hash = password::hash(&payload.password).map_err(|error| {
        tracing::error!(error = %error, "无法计算密码哈希");
        ApiError::Internal
    })?;
    let id = session::new_hex_id().map_err(|error| {
        tracing::error!(error = %error, "无法生成用户标识");
        ApiError::Internal
    })?;
    let now = session::unix_now();
    let role = role_text(payload.role);
    let insert = sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&password_hash)
    .bind(role)
    .bind(now)
    .execute(&state.database)
    .await;
    if let Err(error) = insert {
        if session::is_unique_violation(&error) {
            return Err(ApiError::Conflict("用户名已存在"));
        }
        return Err(internal("无法创建用户", &error));
    }
    tracing::info!(actor = %current.username, user = %username, role, "用户已创建");
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action: "user.create",
            target: Some(&username),
            outcome: nas_protocol::AuditOutcome::Success,
            detail: Some(format!("role={role}")),
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    Ok(Json(UserSummary {
        id,
        username,
        role: payload.role,
        disabled: false,
    }))
}

#[utoipa::path(
    patch,
    path = "/api/v1/users/{id}",
    security(("cookieAuth" = [])),
    params(("id" = String, Path, description = "用户 ID")),
    request_body = UpdateUserRequest,
    responses(
        (status = 200, description = "用户已更新", body = UserSummary),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限或操作被拒绝", body = nas_protocol::ErrorResponse),
        (status = 404, description = "用户不存在", body = nas_protocol::ErrorResponse),
        (status = 409, description = "必须保留至少一名启用的管理员", body = nas_protocol::ErrorResponse),
        (status = 422, description = "没有需要更新的字段", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn update(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(id): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<UpdateUserRequest>,
) -> Result<Json<UserSummary>, ApiError> {
    access::require_admin(&current)?;
    if payload.role.is_none() && payload.disabled.is_none() {
        return Err(ApiError::validation("没有需要更新的字段"));
    }
    let row: Option<(String, String, i64)> =
        sqlx::query_as("SELECT username, role, disabled FROM users WHERE id = ?1")
            .bind(&id)
            .fetch_optional(&state.database)
            .await
            .map_err(|error| internal("无法读取用户", &error))?;
    let Some((username, role, disabled)) = row else {
        return Err(ApiError::NotFound);
    };
    let Some(existing_role) = session::role_from_db(&role) else {
        return Err(internal("数据库中存在未知角色", &role));
    };
    let new_role = payload.role.unwrap_or(existing_role);
    let new_disabled = payload.disabled.unwrap_or(disabled != 0);
    if id == current.id && new_disabled {
        return Err(ApiError::Forbidden("不能禁用当前登录账号"));
    }
    if existing_role == UserRole::Admin
        && disabled == 0
        && (new_role != UserRole::Admin || new_disabled)
        && active_admin_count(&state).await? <= 1
    {
        return Err(ApiError::Conflict("必须保留至少一名启用的管理员"));
    }
    sqlx::query("UPDATE users SET role = ?1, disabled = ?2, updated_at = ?3 WHERE id = ?4")
        .bind(role_text(new_role))
        .bind(i64::from(new_disabled))
        .bind(session::unix_now())
        .bind(&id)
        .execute(&state.database)
        .await
        .map_err(|error| internal("无法更新用户", &error))?;
    if new_disabled && disabled == 0 {
        sqlx::query("DELETE FROM sessions WHERE user_id = ?1")
            .bind(&id)
            .execute(&state.database)
            .await
            .map_err(|error| internal("无法撤销被禁用用户的会话", &error))?;
    }
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action: "user.update",
            target: Some(&username),
            outcome: nas_protocol::AuditOutcome::Success,
            detail: Some(format!(
                "role={},disabled={new_disabled}",
                role_text(new_role)
            )),
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    Ok(Json(UserSummary {
        id,
        username,
        role: new_role,
        disabled: new_disabled,
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/users/{id}",
    security(("cookieAuth" = [])),
    params(("id" = String, Path, description = "用户 ID")),
    responses(
        (status = 204, description = "用户已删除"),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = nas_protocol::ErrorResponse),
        (status = 404, description = "用户不存在", body = nas_protocol::ErrorResponse),
        (status = 409, description = "不能删除当前账号或最后一名管理员", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn delete(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(id): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: axum::http::HeaderMap,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    if id == current.id {
        return Err(ApiError::Conflict("不能删除当前登录账号"));
    }
    let row: Option<(String, String, i64)> =
        sqlx::query_as("SELECT username, role, disabled FROM users WHERE id = ?1")
            .bind(&id)
            .fetch_optional(&state.database)
            .await
            .map_err(|error| internal("无法读取用户", &error))?;
    let Some((username, role, disabled)) = row else {
        return Err(ApiError::NotFound);
    };
    if role == "admin" && disabled == 0 && active_admin_count(&state).await? <= 1 {
        return Err(ApiError::Conflict("必须保留至少一名启用的管理员"));
    }
    sqlx::query("DELETE FROM users WHERE id = ?1")
        .bind(&id)
        .execute(&state.database)
        .await
        .map_err(|error| internal("无法删除用户", &error))?;
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action: "user.delete",
            target: Some(&username),
            outcome: nas_protocol::AuditOutcome::Success,
            detail: None,
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn active_admin_count(state: &ApiState) -> Result<i64, ApiError> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role = 'admin' AND disabled = 0")
        .fetch_one(&state.database)
        .await
        .map_err(|error| internal("无法统计管理员数量", &error))
}

fn role_text(role: UserRole) -> &'static str {
    match role {
        UserRole::Admin => "admin",
        UserRole::User => "user",
        UserRole::Readonly => "readonly",
    }
}

fn internal(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "用户管理请求失败");
    ApiError::Internal
}
