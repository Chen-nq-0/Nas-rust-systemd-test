//! 首次初始化、登录、会话与账户自助管理。

mod limiter;
pub(crate) mod password;
pub(crate) mod session;

use std::net::SocketAddr;

use axum::{
    Json,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use nas_protocol::{
    AUTH_BOOTSTRAP_PATH, AUTH_LOGIN_PATH, AUTH_LOGOUT_PATH, AUTH_ME_PATH, AUTH_PASSWORD_PATH,
    AUTH_SESSIONS_PATH, AUTH_STATUS_PATH, AuthStatusResponse, BootstrapRequest,
    ChangePasswordRequest, ErrorResponse, LoginRequest, RevokedSessionsResponse, SessionResponse,
    SessionsResponse, UserRole, UserSummary,
};
use sqlx::SqlitePool;

use crate::{ApiState, audit, error::ApiError};

#[utoipa::path(
    get,
    path = AUTH_STATUS_PATH,
    responses(
        (status = 200, description = "是否已完成首次初始化", body = AuthStatusResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn status(
    State(state): State<ApiState>,
) -> Result<Json<AuthStatusResponse>, ApiError> {
    Ok(Json(AuthStatusResponse {
        initialized: is_initialized(&state.database).await?,
    }))
}

#[utoipa::path(
    post,
    path = AUTH_BOOTSTRAP_PATH,
    request_body = BootstrapRequest,
    responses(
        (status = 200, description = "管理员已创建并登录", body = SessionResponse),
        (status = 409, description = "系统已完成初始化", body = ErrorResponse),
        (status = 422, description = "用户名或密码不符合要求", body = ErrorResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn bootstrap(
    State(state): State<ApiState>,
    headers: HeaderMap,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Json(payload): Json<BootstrapRequest>,
) -> Result<Response, ApiError> {
    let username = payload.username.trim().to_owned();
    password::validate_username(&username).map_err(ApiError::validation)?;
    password::validate_password(&payload.password).map_err(ApiError::validation)?;

    if is_initialized(&state.database).await? {
        return Err(ApiError::Conflict("系统已完成初始化"));
    }
    let password_hash =
        password::hash(&payload.password).map_err(|error| internal("无法计算密码哈希", &*error))?;
    let user_id = session::new_hex_id().map_err(|error| internal("无法生成用户标识", error))?;
    let now = session::unix_now();

    let mut transaction = state
        .database
        .begin()
        .await
        .map_err(|error| internal("无法开始初始化事务", &error))?;
    if let Err(error) =
        sqlx::query("INSERT INTO system_state (singleton, initialized_at) VALUES (1, ?1)")
            .bind(now)
            .execute(&mut *transaction)
            .await
    {
        if session::is_unique_violation(&error) {
            return Err(ApiError::Conflict("系统已完成初始化"));
        }
        return Err(internal("无法写入初始化状态", &error));
    }
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at) \
         VALUES (?1, ?2, ?3, 'admin', ?4, ?4)",
    )
    .bind(&user_id)
    .bind(&username)
    .bind(&password_hash)
    .bind(now)
    .execute(&mut *transaction)
    .await
    .map_err(|error| internal("无法创建管理员", &error))?;
    transaction
        .commit()
        .await
        .map_err(|error| internal("无法提交初始化事务", &error))?;
    tracing::info!(user = %username, "首次管理员已创建");
    let source_ip = state.client_ip(address, &headers).to_string();
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&user_id),
            actor_name: &username,
            action: "auth.bootstrap",
            target: None,
            outcome: nas_protocol::AuditOutcome::Success,
            detail: None,
            source_ip: Some(source_ip.clone()),
        },
    )
    .await;

    let token = session::new_token().map_err(|error| internal("无法生成会话令牌", error))?;
    let expires_at = session::create(
        &state.database,
        &user_id,
        &token,
        now,
        Some(source_ip.as_str()),
    )
    .await
    .map_err(|error| internal("无法创建会话", &error))?;
    session_response(
        SessionResponse {
            user: UserSummary {
                id: user_id,
                username,
                role: UserRole::Admin,
                disabled: false,
            },
            expires_at,
        },
        &headers,
        &token,
    )
}

#[utoipa::path(
    post,
    path = AUTH_LOGIN_PATH,
    request_body = LoginRequest,
    responses(
        (status = 200, description = "登录成功", body = SessionResponse),
        (status = 401, description = "用户名或密码不正确", body = ErrorResponse),
        (status = 403, description = "账号已禁用", body = ErrorResponse),
        (status = 429, description = "登录失败次数过多，请稍后重试", body = ErrorResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn login(
    State(state): State<ApiState>,
    headers: HeaderMap,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Json(payload): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    let username = payload.username.trim().to_owned();
    let client_ip = state.client_ip(address, &headers);
    let key = limiter::key(&username, Some(SocketAddr::new(client_ip, 0)));
    let now = session::unix_now();
    if let Some(retry_after_seconds) = limiter::check(&state.database, &key, now)
        .await
        .map_err(|error| internal("无法读取登录限速状态", &error))?
    {
        return Err(ApiError::RateLimited {
            retry_after_seconds,
        });
    }

    let row: Option<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, username, password_hash, role, disabled FROM users WHERE username = ?1",
    )
    .bind(&username)
    .fetch_optional(&state.database)
    .await
    .map_err(|error| internal("无法读取用户", &error))?;
    let source_ip = state.client_ip(address, &headers).to_string();
    let Some((id, stored_username, password_hash, role, disabled)) = row else {
        password::dummy_verify(&payload.password);
        limiter::record_failure(&state.database, &key, now)
            .await
            .map_err(|error| internal("无法记录登录失败", &error))?;
        audit_login_failure(&state, &username, None, &source_ip, None).await;
        return Err(ApiError::Unauthorized("用户名或密码不正确"));
    };
    let Some(role) = session::role_from_db(&role) else {
        return Err(internal("数据库中存在未知角色", &role));
    };
    if !password::verify(&password_hash, &payload.password) {
        limiter::record_failure(&state.database, &key, now)
            .await
            .map_err(|error| internal("无法记录登录失败", &error))?;
        audit_login_failure(&state, &stored_username, Some(&id), &source_ip, None).await;
        return Err(ApiError::Unauthorized("用户名或密码不正确"));
    }
    if disabled != 0 {
        limiter::record_failure(&state.database, &key, now)
            .await
            .map_err(|error| internal("无法记录登录失败", &error))?;
        audit_login_failure(
            &state,
            &stored_username,
            Some(&id),
            &source_ip,
            Some("账号已禁用"),
        )
        .await;
        return Err(ApiError::Forbidden("账号已被禁用"));
    }
    limiter::reset(&state.database, &key)
        .await
        .map_err(|error| internal("无法重置登录限速", &error))?;
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&id),
            actor_name: &stored_username,
            action: "auth.login",
            target: None,
            outcome: nas_protocol::AuditOutcome::Success,
            detail: None,
            source_ip: Some(source_ip.clone()),
        },
    )
    .await;

    sqlx::query("DELETE FROM sessions WHERE expires_at <= ?1")
        .bind(now)
        .execute(&state.database)
        .await
        .map_err(|error| internal("无法清理过期会话", &error))?;
    let token = session::new_token().map_err(|error| internal("无法生成会话令牌", error))?;
    let expires_at = session::create(&state.database, &id, &token, now, Some(source_ip.as_str()))
        .await
        .map_err(|error| internal("无法创建会话", &error))?;
    session_response(
        SessionResponse {
            user: UserSummary {
                id,
                username: stored_username,
                role,
                disabled: false,
            },
            expires_at,
        },
        &headers,
        &token,
    )
}

#[utoipa::path(
    post,
    path = AUTH_LOGOUT_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 204, description = "会话已撤销"),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn logout(
    State(state): State<ApiState>,
    headers: HeaderMap,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> Result<Response, ApiError> {
    let source_ip = state.client_ip(address, &headers).to_string();
    if let Some(token) = session::token_from_headers(&headers) {
        if let Some(current) = session::require(&state.database, &headers)
            .await
            .map_err(|error| internal("无法校验会话", &error))?
        {
            audit::record(
                &state.database,
                audit::AuditRecord {
                    actor_id: Some(&current.user.id),
                    actor_name: &current.user.username,
                    action: "auth.logout",
                    target: None,
                    outcome: nas_protocol::AuditOutcome::Success,
                    detail: None,
                    source_ip: Some(source_ip),
                },
            )
            .await;
        }
        session::delete(&state.database, &token)
            .await
            .map_err(|error| internal("无法撤销会话", &error))?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    let cookie = session::clear_cookie(session::https_forwarded(&headers));
    session::append_cookie(&mut response, &cookie)?;
    Ok(response)
}

#[utoipa::path(
    get,
    path = AUTH_ME_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "当前登录用户", body = SessionResponse),
        (status = 401, description = "尚未登录或会话已失效", body = ErrorResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn me(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<SessionResponse>, ApiError> {
    let current = require_current(&state, &headers).await?;
    Ok(Json(SessionResponse {
        user: current.user,
        expires_at: current.expires_at,
    }))
}

#[utoipa::path(
    get,
    path = AUTH_SESSIONS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "当前用户的全部会话", body = SessionsResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn sessions(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<SessionsResponse>, ApiError> {
    let current = require_current(&state, &headers).await?;
    let sessions = session::list(&state.database, &current.user.id, current.id)
        .await
        .map_err(|error| internal("无法读取会话列表", &error))?;
    Ok(Json(SessionsResponse { sessions }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/auth/sessions/{id}",
    security(("cookieAuth" = [])),
    params(("id" = i64, Path, description = "会话 ID")),
    responses(
        (status = 204, description = "会话已撤销"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 404, description = "会话不存在", body = ErrorResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn revoke_session(
    State(state): State<ApiState>,
    headers: HeaderMap,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let current = require_current(&state, &headers).await?;
    let removed = session::delete_by_id(&state.database, &current.user.id, id)
        .await
        .map_err(|error| internal("无法撤销会话", &error))?;
    if !removed {
        return Err(ApiError::NotFound);
    }
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.user.id),
            actor_name: &current.user.username,
            action: "auth.session_revoke",
            target: Some(&id.to_string()),
            outcome: nas_protocol::AuditOutcome::Success,
            detail: None,
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    let mut response = StatusCode::NO_CONTENT.into_response();
    if id == current.id {
        let cookie = session::clear_cookie(session::https_forwarded(&headers));
        session::append_cookie(&mut response, &cookie)?;
    }
    Ok(response)
}

#[utoipa::path(
    delete,
    path = AUTH_SESSIONS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "其他会话已撤销", body = RevokedSessionsResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn revoke_other_sessions(
    State(state): State<ApiState>,
    headers: HeaderMap,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> Result<Json<RevokedSessionsResponse>, ApiError> {
    let current = require_current(&state, &headers).await?;
    let token = session::token_from_headers(&headers).ok_or(ApiError::Unauthorized("请先登录"))?;
    let revoked = session::delete_others(&state.database, &current.user.id, &token)
        .await
        .map_err(|error| internal("无法撤销其他会话", &error))?;
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.user.id),
            actor_name: &current.user.username,
            action: "auth.session_revoke",
            target: Some("others"),
            outcome: nas_protocol::AuditOutcome::Success,
            detail: Some(format!("revoked={revoked}")),
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    Ok(Json(RevokedSessionsResponse { revoked }))
}

#[utoipa::path(
    post,
    path = AUTH_PASSWORD_PATH,
    security(("cookieAuth" = [])),
    request_body = ChangePasswordRequest,
    responses(
        (status = 204, description = "密码已修改，其他会话已撤销"),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "当前密码不正确", body = ErrorResponse),
        (status = 422, description = "新密码不符合要求", body = ErrorResponse),
        (status = 500, description = "服务器内部错误", body = ErrorResponse),
    )
)]
pub(crate) async fn change_password(
    State(state): State<ApiState>,
    headers: HeaderMap,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Json(payload): Json<ChangePasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let current = require_current(&state, &headers).await?;
    password::validate_password(&payload.new_password).map_err(ApiError::validation)?;
    if payload.current_password == payload.new_password {
        return Err(ApiError::validation("新密码不能与当前密码相同"));
    }
    let stored: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?1")
        .bind(&current.user.id)
        .fetch_one(&state.database)
        .await
        .map_err(|error| internal("无法读取密码哈希", &error))?;
    if !password::verify(&stored, &payload.current_password) {
        return Err(ApiError::Forbidden("当前密码不正确"));
    }
    let hash = password::hash(&payload.new_password)
        .map_err(|error| internal("无法计算密码哈希", &*error))?;
    sqlx::query("UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3")
        .bind(&hash)
        .bind(session::unix_now())
        .bind(&current.user.id)
        .execute(&state.database)
        .await
        .map_err(|error| internal("无法更新密码", &error))?;
    let token = session::token_from_headers(&headers).ok_or(ApiError::Unauthorized("请先登录"))?;
    session::delete_others(&state.database, &current.user.id, &token)
        .await
        .map_err(|error| internal("无法撤销其他会话", &error))?;
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.user.id),
            actor_name: &current.user.username,
            action: "auth.password_change",
            target: Some(&current.user.username),
            outcome: nas_protocol::AuditOutcome::Success,
            detail: None,
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn require_current(
    state: &ApiState,
    headers: &HeaderMap,
) -> Result<session::CurrentSession, ApiError> {
    session::require(&state.database, headers)
        .await
        .map_err(|error| internal("无法校验会话", &error))?
        .ok_or(ApiError::Unauthorized("请先登录"))
}

async fn audit_login_failure(
    state: &ApiState,
    username: &str,
    actor_id: Option<&str>,
    source_ip: &str,
    detail: Option<&str>,
) {
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id,
            actor_name: username,
            action: "auth.login",
            target: Some(username),
            outcome: nas_protocol::AuditOutcome::Failure,
            detail: detail.map(str::to_owned),
            source_ip: Some(source_ip.to_owned()),
        },
    )
    .await;
}

async fn is_initialized(database: &SqlitePool) -> Result<bool, ApiError> {
    let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM system_state)")
        .fetch_one(database)
        .await
        .map_err(|error| internal("无法读取初始化状态", &error))?;
    Ok(exists != 0)
}

fn session_response(
    body: SessionResponse,
    headers: &HeaderMap,
    token: &str,
) -> Result<Response, ApiError> {
    let max_age = body.expires_at - session::unix_now();
    let cookie = session::cookie_value(token, session::https_forwarded(headers), max_age);
    let mut response = Json(body).into_response();
    session::append_cookie(&mut response, &cookie)?;
    Ok(response)
}

fn internal(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "认证请求处理失败");
    ApiError::Internal
}
