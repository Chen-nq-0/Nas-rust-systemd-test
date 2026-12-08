//! Samba 共享配置。先持久化变更意图，再应用配置，收到确认后更新 SQLite。

mod accounts;
pub(crate) use accounts::*;

use std::{net::SocketAddr, time::Duration};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode, header::IF_MATCH},
};
use nas_protocol::{
    AuditOutcome, ErrorResponse, SHARE_CONFIRM_HEADER, SHARES_PATH, SambaLogs, SambaStatusInfo,
    SetShareAclRequest, ShareAcl, ShareSpec, SharesResponse, UserSummary,
    privd::{PrivdErrorCode, PrivdRequest, PrivdResponse},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::{ApiState, access, audit, error::ApiError, system};

const PENDING_KEY: &str = "samba.pending_share_change";
const RPC_TIMEOUT: Duration = Duration::from_secs(45);
type ShareRow = (String, String, i64, String, String, String, i64);

#[derive(Serialize, Deserialize)]
struct ShareChange {
    desired: Vec<ShareSpec>,
    action: String,
    target: String,
    actor_id: String,
    actor_name: String,
    source: String,
}

async fn load_shares(pool: &SqlitePool) -> Result<Vec<ShareSpec>, ApiError> {
    let rows: Vec<ShareRow> = sqlx::query_as(
        "SELECT name, path, read_only, valid_users, valid_groups, create_mask, browseable FROM shares ORDER BY name",
    ).fetch_all(pool).await.map_err(database_error)?;
    fn list(value: &str) -> Vec<String> {
        value
            .split(',')
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect()
    }
    Ok(rows
        .into_iter()
        .map(
            |(name, path, read_only, users, groups, create_mask, browseable)| ShareSpec {
                name,
                path,
                read_only: read_only != 0,
                valid_users: list(&users),
                valid_groups: list(&groups),
                create_mask,
                browseable: browseable != 0,
            },
        )
        .collect())
}

async fn pending(pool: &SqlitePool) -> Result<Option<ShareChange>, ApiError> {
    let value: Option<String> = sqlx::query_scalar("SELECT value FROM app_settings WHERE name = ?")
        .bind(PENDING_KEY)
        .fetch_optional(pool)
        .await
        .map_err(database_error)?;
    value
        .map(|text| {
            serde_json::from_str(&text).map_err(|error| {
                tracing::error!(%error, "无法解析待应用的共享配置");
                ApiError::Internal
            })
        })
        .transpose()
}

async fn save_pending(pool: &SqlitePool, change: &ShareChange) -> Result<(), ApiError> {
    let value = serde_json::to_string(change).map_err(|_| ApiError::Internal)?;
    sqlx::query("INSERT INTO app_settings (name, value) VALUES (?, ?)")
        .bind(PENDING_KEY)
        .bind(value)
        .execute(pool)
        .await
        .map_err(database_error)?;
    Ok(())
}

async fn finish_change(
    pool: &SqlitePool,
    change: &ShareChange,
    result: &Result<(), ApiError>,
) -> Result<(), ApiError> {
    let mut transaction = pool.begin().await.map_err(database_error)?;
    if result.is_ok() {
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM shares")
            .fetch_all(&mut *transaction)
            .await
            .map_err(database_error)?;
        for name in names {
            if !change.desired.iter().any(|share| share.name == name) {
                sqlx::query("DELETE FROM shares WHERE name = ?")
                    .bind(name)
                    .execute(&mut *transaction)
                    .await
                    .map_err(database_error)?;
            }
        }
        let now = crate::auth::session::unix_now();
        for share in &change.desired {
            sqlx::query(
                "INSERT INTO shares (name, path, read_only, valid_users, valid_groups, create_mask, browseable, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                 ON CONFLICT(name) DO UPDATE SET path=excluded.path, read_only=excluded.read_only,
                    valid_users=excluded.valid_users, valid_groups=excluded.valid_groups,
                    create_mask=excluded.create_mask, browseable=excluded.browseable, updated_at=excluded.updated_at
                 WHERE (shares.path, shares.read_only, shares.valid_users, shares.valid_groups, shares.create_mask, shares.browseable)
                    != (excluded.path, excluded.read_only, excluded.valid_users, excluded.valid_groups, excluded.create_mask, excluded.browseable)",
            ).bind(&share.name).bind(&share.path).bind(share.read_only)
                .bind(share.valid_users.join(",")).bind(share.valid_groups.join(","))
                .bind(&share.create_mask).bind(share.browseable).bind(now)
                .execute(&mut *transaction).await.map_err(database_error)?;
        }
    }
    sqlx::query("DELETE FROM app_settings WHERE name = ?")
        .bind(PENDING_KEY)
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
    audit::insert_record(
        &mut *transaction,
        audit::AuditRecord {
            actor_id: Some(&change.actor_id),
            actor_name: &change.actor_name,
            action: &change.action,
            target: Some(&change.target),
            outcome: outcome(result),
            detail: result.as_ref().err().map(|error| format!("{error:?}")),
            source_ip: Some(change.source.clone()),
        },
    )
    .await
    .map_err(database_error)?;
    transaction.commit().await.map_err(database_error)
}

async fn apply_pending(state: &ApiState, change: &ShareChange) -> Result<(), ApiError> {
    let response = rpc(
        state,
        &PrivdRequest::WriteShares {
            shares: change.desired.clone(),
        },
    )
    .await?;
    let result = match response {
        PrivdResponse::SharesWritten { count } if count as usize == change.desired.len() => Ok(()),
        PrivdResponse::Error {
            code: PrivdErrorCode::ApplyUncertain,
            ..
        } => return Err(ApiError::ShareApplyPending),
        PrivdResponse::Error { code, message } => Err(system::map_privd_error(code, message)),
        _ => return Err(ApiError::ShareApplyPending),
    };
    finish_change(&state.database, change, &result).await?;
    result
}

fn revision(shares: &[ShareSpec]) -> Result<String, ApiError> {
    let snapshot = serde_json::to_vec(shares).map_err(|_| ApiError::Internal)?;
    Ok(hex::encode(Sha256::digest(snapshot)))
}

fn require_revision(headers: &HeaderMap, shares: &[ShareSpec]) -> Result<(), ApiError> {
    let expected = format!("\"{}\"", revision(shares)?);
    if headers.get(IF_MATCH).and_then(|value| value.to_str().ok()) != Some(expected.as_str()) {
        return Err(ApiError::Conflict("共享配置已变化，请刷新后重新确认"));
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), ApiError> {
    if nas_shares::valid_share_name(name) {
        Ok(())
    } else {
        Err(ApiError::validation("共享名称无效"))
    }
}

fn normalize(mut spec: ShareSpec) -> Result<ShareSpec, ApiError> {
    nas_shares::validate(&spec).map_err(ApiError::validation)?;
    spec.valid_users.sort_unstable();
    spec.valid_users.dedup();
    spec.valid_groups.sort_unstable();
    spec.valid_groups.dedup();
    Ok(spec)
}

pub(super) fn confirm(headers: &HeaderMap, target: &str) -> Result<(), ApiError> {
    if headers
        .get(SHARE_CONFIRM_HEADER)
        .and_then(|value| value.to_str().ok())
        != Some(target)
    {
        return Err(ApiError::validation("请再次确认操作目标"));
    }
    Ok(())
}

pub(super) async fn rpc(
    state: &ApiState,
    request: &PrivdRequest,
) -> Result<PrivdResponse, ApiError> {
    let socket = state
        .privd_socket
        .as_deref()
        .ok_or(ApiError::PrivdUnavailable)?;
    system::query_with_timeout(socket, request, RPC_TIMEOUT)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "共享特权请求通信失败");
            ApiError::PrivdUnavailable
        })
}

pub(super) async fn samba_status(state: &ApiState) -> SambaStatusInfo {
    let status = rpc(state, &PrivdRequest::SambaStatus).await;
    if let Ok(PrivdResponse::SambaStatus {
        installed,
        active_state,
        sub_state,
    }) = status
    {
        return SambaStatusInfo {
            installed,
            active_state,
            sub_state,
        };
    }
    SambaStatusInfo {
        installed: false,
        active_state: "unknown".to_owned(),
        sub_state: "unknown".to_owned(),
    }
}

fn database_error(error: sqlx::Error) -> ApiError {
    tracing::error!(%error, "共享数据库操作失败");
    ApiError::DatabaseUnavailable
}

fn outcome<T>(result: &Result<T, ApiError>) -> AuditOutcome {
    if result.is_ok() {
        AuditOutcome::Success
    } else {
        AuditOutcome::Failure
    }
}

pub(super) async fn record<T>(
    state: &ApiState,
    current: &UserSummary,
    source: String,
    action: &str,
    target: &str,
    result: &Result<T, ApiError>,
) {
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action,
            target: Some(target),
            outcome: outcome(result),
            detail: result.as_ref().err().map(|error| format!("{error:?}")),
            source_ip: Some(source),
        },
    )
    .await;
}

#[utoipa::path(get, path = SHARES_PATH, security(("cookieAuth" = [])), responses(
    (status = 200, body = SharesResponse), (status = 401, body = ErrorResponse)
))]
pub(crate) async fn list(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<SharesResponse>, ApiError> {
    let guard = state.share_changes.lock().await;
    let shares = load_shares(&state.database).await?;
    let revision = revision(&shares)?;
    let pending = pending(&state.database).await?.is_some();
    drop(guard);
    Ok(Json(SharesResponse {
        shares,
        samba: samba_status(&state).await,
        revision,
        pending,
    }))
}

#[utoipa::path(post, path = SHARES_PATH, security(("cookieAuth" = [])), request_body = ShareSpec,
    params(("X-NAS-Confirm" = String, Header, description = "共享名称")), responses(
    (status = 200, body = ShareSpec), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse),
    (status = 409, body = ErrorResponse), (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)
))]
pub(crate) async fn create(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(spec): Json<ShareSpec>,
) -> Result<Json<ShareSpec>, ApiError> {
    access::require_admin(&current)?;
    let spec = normalize(spec)?;
    confirm(&headers, &spec.name)?;
    let change = Change::Create(spec.clone());
    apply(&state, &current, address, &headers, change).await?;
    Ok(Json(spec))
}

#[utoipa::path(patch, path = "/api/v1/shares/{name}", security(("cookieAuth" = [])), request_body = ShareSpec,
    params(("name" = String, Path), ("If-Match" = String, Header), ("X-NAS-Confirm" = String, Header)), responses(
    (status = 200, body = ShareSpec), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse),
    (status = 404, body = ErrorResponse), (status = 409, body = ErrorResponse), (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)
))]
pub(crate) async fn update(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(spec): Json<ShareSpec>,
) -> Result<Json<ShareSpec>, ApiError> {
    access::require_admin(&current)?;
    let spec = normalize(spec)?;
    if spec.name != name {
        return Err(ApiError::validation("共享名称在编辑时保持固定"));
    }
    confirm(&headers, &name)?;
    apply(
        &state,
        &current,
        address,
        &headers,
        Change::Update(spec.clone()),
    )
    .await?;
    Ok(Json(spec))
}

#[utoipa::path(delete, path = "/api/v1/shares/{name}", security(("cookieAuth" = [])),
    params(("name" = String, Path), ("If-Match" = String, Header), ("X-NAS-Confirm" = String, Header)), responses(
    (status = 204), (status = 401, body = ErrorResponse), (status = 403, body = ErrorResponse),
    (status = 409, body = ErrorResponse), (status = 422, body = ErrorResponse), (status = 503, body = ErrorResponse)
))]
pub(crate) async fn delete(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    access::require_admin(&current)?;
    validate_name(&name)?;
    confirm(&headers, &name)?;
    apply(&state, &current, address, &headers, Change::Delete(name)).await?;
    Ok(StatusCode::NO_CONTENT)
}

enum Change {
    Create(ShareSpec),
    Update(ShareSpec),
    Delete(String),
}

async fn apply(
    state: &ApiState,
    current: &UserSummary,
    address: SocketAddr,
    headers: &HeaderMap,
    change: Change,
) -> Result<(), ApiError> {
    let _guard = state.share_changes.lock().await;
    if let Some(previous) = pending(&state.database).await? {
        apply_pending(state, &previous).await?;
    }
    let mut desired = load_shares(&state.database).await?;
    let (action, target) = match &change {
        Change::Create(spec) => ("share.create", &spec.name),
        Change::Update(spec) => ("share.update", &spec.name),
        Change::Delete(name) => ("share.delete", name),
    };
    let target = target.to_owned();
    let existing = desired
        .iter()
        .position(|share| share.name.eq_ignore_ascii_case(&target));
    match (change, existing) {
        (Change::Create(spec), Some(index)) if spec == desired[index] => return Ok(()),
        (Change::Create(_), Some(_)) => return Err(ApiError::Conflict("同名共享已存在")),
        (Change::Create(spec), None) => desired.push(spec),
        (Change::Update(spec), Some(index)) if spec == desired[index] => return Ok(()),
        (Change::Update(spec), Some(index)) => {
            require_revision(headers, &desired)?;
            if desired[index].name != spec.name {
                return Err(ApiError::validation("共享名称在编辑时保持固定"));
            }
            desired[index] = spec;
        }
        (Change::Update(_), None) => return Err(ApiError::ShareNotFound),
        (Change::Delete(_), Some(index)) => {
            require_revision(headers, &desired)?;
            desired.remove(index);
        }
        (Change::Delete(_), None) => return Err(ApiError::ShareNotFound),
    }
    desired.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    let source = state.client_ip(address, headers).to_string();
    if state.privd_socket.is_none() {
        let result = Err(ApiError::PrivdUnavailable);
        record(state, current, source, action, &target, &result).await;
        return result;
    }
    let change = ShareChange {
        desired,
        action: action.to_owned(),
        target,
        actor_id: current.id.clone(),
        actor_name: current.username.clone(),
        source,
    };
    // 帧大小校验须发生在持久化之前，避免把无效批次留在恢复队列中。
    if nas_protocol::privd::encode_frame(&PrivdRequest::WriteShares {
        shares: change.desired.clone(),
    })
    .is_err()
    {
        return Err(ApiError::validation("共享配置超过大小上限"));
    }
    save_pending(&state.database, &change).await?;
    let result = apply_pending(state, &change).await;
    if matches!(
        result,
        Err(ApiError::PrivdUnavailable | ApiError::ShareApplyPending)
    ) {
        record(
            state,
            current,
            change.source.clone(),
            action,
            &change.target,
            &result,
        )
        .await;
    }
    result
}

#[utoipa::path(get, path = "/api/v1/shares/{name}/acl", security(("cookieAuth" = [])),
    params(("name" = String, Path)), responses((status = 200, body = ShareAcl), (status = 403, body = ErrorResponse)))]
pub(crate) async fn get_acl(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
) -> Result<Json<ShareAcl>, ApiError> {
    access::require_admin(&current)?;
    access_acl(&state, &name, None).await.map(Json)
}

#[utoipa::path(put, path = "/api/v1/shares/{name}/acl", security(("cookieAuth" = [])),
    params(("name" = String, Path), ("X-NAS-Confirm" = String, Header)), request_body = SetShareAclRequest,
    responses((status = 200, body = ShareAcl), (status = 403, body = ErrorResponse), (status = 422, body = ErrorResponse)))]
pub(crate) async fn set_acl(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(name): Path<String>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(entry): Json<SetShareAclRequest>,
) -> Result<Json<ShareAcl>, ApiError> {
    access::require_admin(&current)?;
    confirm(&headers, &name)?;
    let result = access_acl(&state, &name, Some(entry)).await;
    record(
        &state,
        &current,
        state.client_ip(address, &headers).to_string(),
        "share.acl",
        &name,
        &result,
    )
    .await;
    result.map(Json)
}

async fn access_acl(
    state: &ApiState,
    name: &str,
    entry: Option<SetShareAclRequest>,
) -> Result<ShareAcl, ApiError> {
    validate_name(name)?;
    let _guard = state.share_changes.lock().await;
    if pending(&state.database).await?.is_some() {
        return Err(ApiError::ShareApplyPending);
    }
    let spec = load_shares(&state.database)
        .await?
        .into_iter()
        .find(|share| share.name == name)
        .ok_or(ApiError::ShareNotFound)?;
    let request = match entry {
        Some(entry) => PrivdRequest::SetShareAcl {
            path: spec.path,
            entry,
        },
        None => PrivdRequest::ShareAcl { path: spec.path },
    };
    match rpc(state, &request).await? {
        PrivdResponse::ShareAcl { acl } => Ok(acl),
        PrivdResponse::Error { code, message } => Err(system::map_privd_error(code, message)),
        _ => Err(ApiError::PrivdUnavailable),
    }
}

#[utoipa::path(get, path = "/api/v1/shares/samba/logs", security(("cookieAuth" = [])),
    responses((status = 200, body = SambaLogs), (status = 403, body = ErrorResponse), (status = 503, body = ErrorResponse)))]
pub(crate) async fn logs(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
) -> Result<Json<SambaLogs>, ApiError> {
    access::require_admin(&current)?;
    match rpc(&state, &PrivdRequest::SambaLogs).await? {
        PrivdResponse::SambaLogs { logs } => Ok(Json(logs)),
        PrivdResponse::Error { code, message } => Err(system::map_privd_error(code, message)),
        _ => Err(ApiError::PrivdUnavailable),
    }
}
