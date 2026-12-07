//! 服务端会话：随机令牌、数据库中的哈希记录与 Cookie 组装。

use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    http::{
        HeaderMap, HeaderValue,
        header::{COOKIE, SET_COOKIE},
    },
    response::Response,
};
use nas_protocol::{SESSION_COOKIE_NAME, SessionInfo, UserRole, UserSummary};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::error::ApiError;

pub(crate) const SESSION_TTL_SECONDS: i64 = 12 * 60 * 60;
const LAST_SEEN_REFRESH_SECONDS: i64 = 300;
const MAX_TOKEN_LENGTH: usize = 128;

pub(crate) struct CurrentSession {
    pub(crate) id: i64,
    pub(crate) user: UserSummary,
    pub(crate) expires_at: i64,
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

pub(crate) fn new_hex_id() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}

pub(crate) fn new_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}

pub(crate) fn role_from_db(value: &str) -> Option<UserRole> {
    match value {
        "admin" => Some(UserRole::Admin),
        "user" => Some(UserRole::User),
        "readonly" => Some(UserRole::Readonly),
        _ => None,
    }
}

pub(crate) async fn create(
    pool: &SqlitePool,
    user_id: &str,
    token: &str,
    now: i64,
    source_ip: Option<&str>,
) -> Result<i64, sqlx::Error> {
    let expires_at = now + SESSION_TTL_SECONDS;
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, created_at, expires_at, last_seen_at, source_ip) \
         VALUES (?1, ?2, ?3, ?4, ?3, ?5)",
    )
    .bind(token_hash(token))
    .bind(user_id)
    .bind(now)
    .bind(expires_at)
    .bind(source_ip)
    .execute(pool)
    .await?;
    Ok(expires_at)
}

pub(crate) async fn require(
    pool: &SqlitePool,
    headers: &HeaderMap,
) -> Result<Option<CurrentSession>, sqlx::Error> {
    let Some(token) = token_from_headers(headers) else {
        return Ok(None);
    };
    let hash = token_hash(&token);
    let row: Option<(i64, String, String, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT s.rowid, u.id, u.username, u.role, s.expires_at, s.last_seen_at, u.disabled \
         FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?1",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some((id, user_id, username, role, expires_at, last_seen_at, disabled)) = row else {
        return Ok(None);
    };
    let Some(role) = role_from_db(&role) else {
        tracing::warn!("会话引用了未知角色，按未登录处理");
        return Ok(None);
    };
    if disabled != 0 {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?1")
            .bind(&hash)
            .execute(pool)
            .await?;
        return Ok(None);
    }
    let now = unix_now();
    if expires_at <= now {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?1")
            .bind(&hash)
            .execute(pool)
            .await?;
        return Ok(None);
    }
    if now - last_seen_at >= LAST_SEEN_REFRESH_SECONDS {
        sqlx::query("UPDATE sessions SET last_seen_at = ?1 WHERE token_hash = ?2")
            .bind(now)
            .bind(&hash)
            .execute(pool)
            .await?;
    }
    Ok(Some(CurrentSession {
        id,
        user: UserSummary {
            id: user_id,
            username,
            role,
            disabled: false,
        },
        expires_at,
    }))
}

pub(crate) async fn list(
    pool: &SqlitePool,
    user_id: &str,
    current_id: i64,
) -> Result<Vec<SessionInfo>, sqlx::Error> {
    let rows: Vec<(i64, i64, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT rowid, created_at, last_seen_at, expires_at, source_ip \
         FROM sessions WHERE user_id = ?1 ORDER BY created_at DESC, rowid DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, created_at, last_seen_at, expires_at, source_ip)| SessionInfo {
                id,
                created_at,
                last_seen_at,
                expires_at,
                source_ip,
                current: id == current_id,
            },
        )
        .collect())
}

pub(crate) async fn delete(pool: &SqlitePool, token: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?1")
        .bind(token_hash(token))
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn delete_others(
    pool: &SqlitePool,
    user_id: &str,
    keep_token: &str,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM sessions WHERE user_id = ?1 AND token_hash <> ?2")
        .bind(user_id)
        .bind(token_hash(keep_token))
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

pub(crate) async fn delete_by_id(
    pool: &SqlitePool,
    user_id: &str,
    id: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM sessions WHERE rowid = ?1 AND user_id = ?2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() != 0)
}

pub(crate) fn token_from_headers(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(COOKIE) {
        let Ok(value) = value.to_str() else {
            continue;
        };
        for pair in value.split(';') {
            let Some((name, token)) = pair.trim().split_once('=') else {
                continue;
            };
            let token = token.trim();
            if name == SESSION_COOKIE_NAME
                && !token.is_empty()
                && token.len() <= MAX_TOKEN_LENGTH
                && token.chars().all(|character| character.is_ascii_hexdigit())
            {
                return Some(token.to_owned());
            }
        }
    }
    None
}

pub(crate) fn cookie_value(token: &str, secure: bool, max_age: i64) -> String {
    let mut cookie = format!(
        "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
        max_age.max(0)
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

pub(crate) fn clear_cookie(secure: bool) -> String {
    let mut cookie =
        format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

pub(crate) fn https_forwarded(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("https"))
}

pub(crate) fn append_cookie(response: &mut Response, value: &str) -> Result<(), ApiError> {
    let header = HeaderValue::from_str(value).map_err(|_| {
        tracing::error!("无法编码会话 Cookie");
        ApiError::Internal
    })?;
    response.headers_mut().append(SET_COOKIE, header);
    Ok(())
}

pub(crate) fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database| database.is_unique_violation())
}

pub(crate) fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}
