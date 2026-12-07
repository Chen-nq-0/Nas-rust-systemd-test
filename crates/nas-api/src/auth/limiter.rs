//! 登录失败限速，计数持久化在 SQLite，重启后仍然生效。

use sqlx::SqlitePool;

const MAX_FAILURES: i64 = 5;
const WINDOW_SECONDS: i64 = 300;
const RETENTION_SECONDS: i64 = 3_600;

pub(crate) async fn check(
    pool: &SqlitePool,
    key: &str,
    now: i64,
) -> Result<Option<u64>, sqlx::Error> {
    let row: Option<(i64, i64)> =
        sqlx::query_as("SELECT failures, window_start FROM login_throttle WHERE key = ?1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    let Some((failures, window_start)) = row else {
        return Ok(None);
    };
    let elapsed = now - window_start;
    if elapsed >= WINDOW_SECONDS {
        sqlx::query("DELETE FROM login_throttle WHERE key = ?1")
            .bind(key)
            .execute(pool)
            .await?;
        return Ok(None);
    }
    if failures >= MAX_FAILURES {
        return Ok(Some((WINDOW_SECONDS - elapsed).max(1) as u64));
    }
    Ok(None)
}

pub(crate) async fn record_failure(
    pool: &SqlitePool,
    key: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO login_throttle (key, failures, window_start) VALUES (?1, 1, ?2) \
         ON CONFLICT(key) DO UPDATE SET \
         failures = CASE WHEN ?2 - login_throttle.window_start >= ?3 THEN 1 ELSE login_throttle.failures + 1 END, \
         window_start = CASE WHEN ?2 - login_throttle.window_start >= ?3 THEN ?2 ELSE login_throttle.window_start END",
    )
    .bind(key)
    .bind(now)
    .bind(WINDOW_SECONDS)
    .execute(pool)
    .await?;
    sqlx::query("DELETE FROM login_throttle WHERE window_start < ?1")
        .bind(now - RETENTION_SECONDS)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn reset(pool: &SqlitePool, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM login_throttle WHERE key = ?1")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) fn key(username: &str, address: Option<std::net::SocketAddr>) -> String {
    let source = address.map_or_else(|| "unknown".to_owned(), |address| address.ip().to_string());
    format!("{}|{source}", username.to_lowercase())
}
