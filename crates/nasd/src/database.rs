use std::{path::Path, time::Duration};

use sqlx::{
    SqlitePool,
    migrate::{MigrateError, Migrator},
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use thiserror::Error;

static MIGRATIONS: Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, Error)]
pub(crate) enum DatabaseError {
    #[error("无法创建 SQLite 数据目录")]
    Directory(#[source] std::io::Error),
    #[error("无法打开 SQLite 数据库")]
    Connect(#[source] sqlx::Error),
    #[error("无法应用 SQLite 迁移")]
    Migrate(#[source] MigrateError),
}

pub(crate) async fn open(path: &Path) -> Result<SqlitePool, DatabaseError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(DatabaseError::Directory)?;
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .map_err(DatabaseError::Connect)?;
    MIGRATIONS
        .run(&pool)
        .await
        .map_err(DatabaseError::Migrate)?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migration_creates_wal_database_and_preserves_settings_on_restart()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("state/nasd.sqlite3");
        let pool = open(&path).await?;
        let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await?;
        let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await?;
        assert_eq!(journal, "wal");
        assert_eq!(foreign_keys, 1);
        sqlx::query("INSERT INTO app_settings (name, value) VALUES (?, ?)")
            .bind("test")
            .bind("persisted")
            .execute(&pool)
            .await?;
        pool.close().await;

        let restarted = open(&path).await?;
        let value: String = sqlx::query_scalar("SELECT value FROM app_settings WHERE name = ?")
            .bind("test")
            .fetch_one(&restarted)
            .await?;
        let applied: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE success = 1")
                .fetch_one(&restarted)
                .await?;
        assert_eq!(value, "persisted");
        // 0001–0006：应用设置、认证、审计、任务、账户、共享。
        assert_eq!(applied, 6);
        restarted.close().await;
        Ok(())
    }
}
