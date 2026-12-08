//! 操作审计：写入事件与管理员查询。

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Query, State},
};
use nas_protocol::{
    AUDIT_PATH, AuditEventSummary, AuditOutcome, AuditResponse, PruneAuditRequest,
    PruneAuditResponse, UserSummary,
};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::{ApiState, access, error::ApiError};

const MAX_PAGE_SIZE: i64 = 200;

type AuditRow = (
    i64,
    i64,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
);

pub(crate) struct AuditRecord<'a> {
    pub(crate) actor_id: Option<&'a str>,
    pub(crate) actor_name: &'a str,
    pub(crate) action: &'a str,
    pub(crate) target: Option<&'a str>,
    pub(crate) outcome: AuditOutcome,
    pub(crate) detail: Option<String>,
    pub(crate) source_ip: Option<String>,
}

/// 审计写入失败不阻断业务，但会留下运行日志。
pub(crate) async fn record(pool: &SqlitePool, record: AuditRecord<'_>) {
    let action = record.action;
    if let Err(error) = insert_record(pool, record).await {
        tracing::warn!(error = %error, action, "无法写入审计事件");
    }
}

pub(crate) async fn insert_record<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    record: AuditRecord<'_>,
) -> Result<(), sqlx::Error> {
    let outcome = match record.outcome {
        AuditOutcome::Success => "success",
        AuditOutcome::Failure => "failure",
    };
    sqlx::query(
        "INSERT INTO audit_events \
         (occurred_at, actor_id, actor_name, action, target, outcome, detail, source_ip) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(crate::auth::session::unix_now())
    .bind(record.actor_id)
    .bind(record.actor_name)
    .bind(record.action)
    .bind(record.target)
    .bind(outcome)
    .bind(record.detail)
    .bind(record.source_ip)
    .execute(executor)
    .await?;
    Ok(())
}
/// 删除超过保留期的审计事件，返回删除数量。保留期由调用方保证不小于 1 天。
pub async fn prune_audit_events(
    pool: &SqlitePool,
    retention_days: u32,
) -> Result<u64, sqlx::Error> {
    let cutoff = crate::auth::session::unix_now() - i64::from(retention_days) * 86_400;
    let result = sqlx::query("DELETE FROM audit_events WHERE occurred_at < ?1")
        .bind(cutoff)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

#[derive(Debug, Deserialize)]
pub(crate) struct AuditQuery {
    limit: Option<i64>,
    before: Option<i64>,
}

#[utoipa::path(
    get,
    path = AUDIT_PATH,
    security(("cookieAuth" = [])),
    params(
        ("limit" = Option<i64>, Query, description = "每页数量，默认 50，最大 200"),
        ("before" = Option<i64>, Query, description = "只返回此事件 ID 之前记录"),
    ),
    responses(
        (status = 200, description = "审计事件列表", body = AuditResponse),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn list(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Query(query): Query<AuditQuery>,
) -> Result<Json<AuditResponse>, ApiError> {
    access::require_admin(&current)?;
    let limit = query.limit.unwrap_or(50).clamp(1, MAX_PAGE_SIZE);
    let rows: Vec<AuditRow> = sqlx::query_as(
        "SELECT id, occurred_at, actor_name, action, target, outcome, detail, source_ip \
             FROM audit_events WHERE (?1 IS NULL OR id < ?1) ORDER BY id DESC LIMIT ?2",
    )
    .bind(query.before)
    .bind(limit)
    .fetch_all(&state.database)
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "无法读取审计事件");
        ApiError::Internal
    })?;
    let next_before = (rows.len() as i64 == limit)
        .then(|| rows.last().map(|row| row.0))
        .flatten();
    let events = rows
        .into_iter()
        .map(
            |(id, occurred_at, actor_name, action, target, outcome, detail, source_ip)| {
                let outcome = match outcome.as_str() {
                    "success" => AuditOutcome::Success,
                    _ => AuditOutcome::Failure,
                };
                AuditEventSummary {
                    id,
                    occurred_at,
                    actor_name,
                    action,
                    target,
                    outcome,
                    detail,
                    source_ip,
                }
            },
        )
        .collect();
    Ok(Json(AuditResponse {
        events,
        next_before,
    }))
}

/// 管理员手动清理审计：指定时间点之前的记录。
#[utoipa::path(
    post,
    path = "/api/v1/audit/prune",
    security(("cookieAuth" = [])),
    request_body = PruneAuditRequest,
    responses(
        (status = 200, description = "清理结果", body = PruneAuditResponse),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn prune(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<PruneAuditRequest>,
) -> Result<Json<PruneAuditResponse>, ApiError> {
    access::require_admin(&current)?;
    let result = match payload.before {
        Some(before) => {
            sqlx::query("DELETE FROM audit_events WHERE occurred_at < ?1")
                .bind(before)
                .execute(&state.database)
                .await
        }
        None => {
            sqlx::query("DELETE FROM audit_events")
                .execute(&state.database)
                .await
        }
    }
    .map_err(|error| {
        tracing::error!(error = %error, "无法手动清理审计事件");
        ApiError::Internal
    })?;
    let removed = result.rows_affected();
    record(
        &state.database,
        AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action: "audit.prune",
            target: None,
            outcome: AuditOutcome::Success,
            detail: Some(match payload.before {
                Some(before) => format!("before={before},removed={removed}"),
                None => format!("removed={removed}"),
            }),
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    Ok(Json(PruneAuditResponse { removed }))
}
