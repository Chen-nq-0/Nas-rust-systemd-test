//! 后台任务模型、真实维护任务与 SSE 事件。

use std::{convert::Infallible, net::SocketAddr, time::Duration};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path, State},
    response::sse::{Event, KeepAlive, Sse},
};
use nas_protocol::{
    CreateJobRequest, EVENTS_PATH, JOB_KIND_DATABASE_OPTIMIZE, JOBS_PATH, JobState, JobSummary,
    JobsResponse, UserSummary,
};
use sqlx::SqlitePool;
use tokio_stream::{StreamExt, wrappers::BroadcastStream};

use crate::{ApiState, access, audit, auth::session, error::ApiError};

type JobRow = (
    String,
    String,
    String,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

fn decode_state(value: &str) -> Option<JobState> {
    match value {
        "queued" => Some(JobState::Queued),
        "running" => Some(JobState::Running),
        "succeeded" => Some(JobState::Succeeded),
        "failed" => Some(JobState::Failed),
        "cancelled" => Some(JobState::Cancelled),
        _ => None,
    }
}

fn to_summary(row: JobRow) -> Option<JobSummary> {
    let (id, kind, state, progress, created_at, started_at, finished_at, error) = row;
    Some(JobSummary {
        id,
        kind,
        state: decode_state(&state)?,
        progress: u8::try_from(progress).ok()?,
        created_at,
        started_at,
        finished_at,
        error,
    })
}

async fn load(pool: &SqlitePool, id: &str) -> Result<Option<JobSummary>, sqlx::Error> {
    let row: Option<JobRow> = sqlx::query_as(
        "SELECT id, kind, state, progress, created_at, started_at, finished_at, error \
         FROM jobs WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(to_summary))
}

async fn emit(state: &ApiState, id: &str) {
    match load(&state.database, id).await {
        Ok(Some(job)) => {
            let _ = state.events.send(job);
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(error = %error, job = id, "无法读取任务状态用于广播"),
    }
}

#[utoipa::path(
    get,
    path = JOBS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "最近的任务", body = JobsResponse),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn list(State(state): State<ApiState>) -> Result<Json<JobsResponse>, ApiError> {
    let rows: Vec<JobRow> = sqlx::query_as(
        "SELECT id, kind, state, progress, created_at, started_at, finished_at, error \
         FROM jobs ORDER BY created_at DESC, id DESC LIMIT 50",
    )
    .fetch_all(&state.database)
    .await
    .map_err(|error| internal("无法读取任务列表", &error))?;
    let jobs = rows
        .into_iter()
        .map(|row| to_summary(row).ok_or_else(|| internal("数据库中存在未知任务状态", "invalid")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(JobsResponse { jobs }))
}

#[utoipa::path(
    post,
    path = JOBS_PATH,
    security(("cookieAuth" = [])),
    request_body = CreateJobRequest,
    responses(
        (status = 200, description = "任务已排队", body = JobSummary),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = nas_protocol::ErrorResponse),
        (status = 422, description = "不支持的任务类型", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn create(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<CreateJobRequest>,
) -> Result<Json<JobSummary>, ApiError> {
    access::require_admin(&current)?;
    if payload.kind != JOB_KIND_DATABASE_OPTIMIZE {
        return Err(ApiError::Validation("不支持的任务类型".to_owned()));
    }
    let id = session::new_hex_id().map_err(|error| internal("无法生成任务标识", error))?;
    let now = session::unix_now();
    sqlx::query(
        "INSERT INTO jobs (id, kind, state, progress, created_at, requested_by) \
         VALUES (?1, ?2, 'queued', 0, ?3, ?4)",
    )
    .bind(&id)
    .bind(JOB_KIND_DATABASE_OPTIMIZE)
    .bind(now)
    .bind(&current.username)
    .execute(&state.database)
    .await
    .map_err(|error| internal("无法创建任务", &error))?;
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action: "job.create",
            target: Some(&id),
            outcome: nas_protocol::AuditOutcome::Success,
            detail: Some(format!("kind={}", payload.kind)),
            source_ip: Some(state.client_ip(address, &headers).to_string()),
        },
    )
    .await;
    let job = load(&state.database, &id)
        .await
        .map_err(|error| internal("无法读取任务", &error))?
        .ok_or_else(|| internal("任务创建后不可见", &id))?;
    let _ = state.events.send(job.clone());
    spawn_optimize(state.clone(), id);
    Ok(Json(job))
}

#[utoipa::path(
    get,
    path = "/api/v1/jobs/{id}",
    security(("cookieAuth" = [])),
    params(("id" = String, Path, description = "任务 ID")),
    responses(
        (status = 200, description = "任务详情", body = JobSummary),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 404, description = "任务不存在", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn get(
    State(state): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<JobSummary>, ApiError> {
    load(&state.database, &id)
        .await
        .map_err(|error| internal("无法读取任务", &error))?
        .map(Json)
        .ok_or(ApiError::NotFound)
}

#[utoipa::path(
    post,
    path = "/api/v1/jobs/{id}/cancel",
    security(("cookieAuth" = [])),
    params(("id" = String, Path, description = "任务 ID")),
    responses(
        (status = 200, description = "任务已取消", body = JobSummary),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
        (status = 403, description = "需要管理员权限", body = nas_protocol::ErrorResponse),
        (status = 404, description = "任务不存在", body = nas_protocol::ErrorResponse),
        (status = 409, description = "任务已开始或已结束", body = nas_protocol::ErrorResponse),
        (status = 500, description = "服务器内部错误", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn cancel(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    Path(id): Path<String>,
) -> Result<Json<JobSummary>, ApiError> {
    access::require_admin(&current)?;
    let now = session::unix_now();
    let result = sqlx::query(
        "UPDATE jobs SET state = 'cancelled', finished_at = ?1 WHERE id = ?2 AND state = 'queued'",
    )
    .bind(now)
    .bind(&id)
    .execute(&state.database)
    .await
    .map_err(|error| internal("无法取消任务", &error))?;
    if result.rows_affected() == 0 {
        return match load(&state.database, &id)
            .await
            .map_err(|error| internal("无法读取任务", &error))?
        {
            None => Err(ApiError::NotFound),
            Some(_) => Err(ApiError::Conflict("任务已开始或已结束，无法取消")),
        };
    }
    let job = load(&state.database, &id)
        .await
        .map_err(|error| internal("无法读取任务", &error))?
        .ok_or(ApiError::NotFound)?;
    let _ = state.events.send(job.clone());
    Ok(Json(job))
}

#[utoipa::path(
    get,
    path = EVENTS_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "SSE 事件流，事件名 job"),
        (status = 401, description = "尚未登录", body = nas_protocol::ErrorResponse),
    )
)]
pub(crate) async fn events(
    State(state): State<ApiState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.events.subscribe();
    let stream = BroadcastStream::new(receiver).filter_map(|message| {
        let job = message.ok()?;
        let data = serde_json::to_string(&job).ok()?;
        Some(Ok(Event::default().event("job").data(data)))
    });
    let stream =
        futures_util::StreamExt::take_until(stream, state.monitoring.shutdown.cancelled_owned());
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}

fn spawn_optimize(state: ApiState, id: String) {
    tokio::spawn(async move {
        let started = session::unix_now();
        let update = sqlx::query(
            "UPDATE jobs SET state = 'running', started_at = ?1, progress = 1 \
             WHERE id = ?2 AND state = 'queued'",
        )
        .bind(started)
        .bind(&id)
        .execute(&state.database)
        .await;
        match update {
            Ok(result) if result.rows_affected() == 0 => return,
            Ok(_) => emit(&state, &id).await,
            Err(error) => {
                fail(&state, &id, &error.to_string()).await;
                return;
            }
        }
        let result = sqlx::query("PRAGMA optimize")
            .execute(&state.database)
            .await;
        let finished = session::unix_now();
        let update = match result {
            Ok(_) => sqlx::query(
                "UPDATE jobs SET state = 'succeeded', progress = 100, finished_at = ?1 WHERE id = ?2",
            )
            .bind(finished)
            .bind(&id)
            .execute(&state.database)
            .await,
            Err(error) => {
                fail(&state, &id, &error.to_string()).await;
                return;
            }
        };
        if let Err(error) = update {
            tracing::error!(error = %error, job = id, "无法更新任务结果");
        }
        emit(&state, &id).await;
    });
}

/// 进程重启后，内存中的任务执行器已经丢失：把残留的 `running` 与 `queued`
/// 任务标记为失败，避免任务列表长期停留在进行中。返回被标记的任务数量。
pub async fn recover_interrupted_jobs(database: &SqlitePool) -> Result<u64, sqlx::Error> {
    let now = session::unix_now();
    let running = sqlx::query(
        "UPDATE jobs SET state = 'failed', finished_at = ?1, \
         error = '服务重启时任务仍在运行，已标记为失败，请重新执行' WHERE state = 'running'",
    )
    .bind(now)
    .execute(database)
    .await?;
    let queued = sqlx::query(
        "UPDATE jobs SET state = 'failed', finished_at = ?1, \
         error = '服务重启时任务尚未开始，已标记为失败，请重新执行' WHERE state = 'queued'",
    )
    .bind(now)
    .execute(database)
    .await?;
    let recovered = running.rows_affected() + queued.rows_affected();
    if recovered > 0 {
        audit::record(
            database,
            audit::AuditRecord {
                actor_id: None,
                actor_name: "system",
                action: "job.recover",
                target: None,
                outcome: nas_protocol::AuditOutcome::Failure,
                detail: Some(format!("服务重启，已把 {recovered} 个中断任务标记为失败")),
                source_ip: None,
            },
        )
        .await;
        tracing::warn!(recovered, "已把重启前未完成的任务标记为失败");
    }
    Ok(recovered)
}

async fn fail(state: &ApiState, id: &str, message: &str) {
    let finished = session::unix_now();
    let detail: String = message.chars().take(500).collect();
    if let Err(error) =
        sqlx::query("UPDATE jobs SET state = 'failed', error = ?1, finished_at = ?2 WHERE id = ?3")
            .bind(&detail)
            .bind(finished)
            .bind(id)
            .execute(&state.database)
            .await
    {
        tracing::error!(error = %error, job = id, "无法记录任务失败");
    }
    emit(state, id).await;
}

fn internal(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "任务请求处理失败");
    ApiError::Internal
}
