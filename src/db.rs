use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub async fn init_pool(database_url: &str) -> Result<SqlitePool> {
    ensure_sqlite_parent_dir(database_url)?;

    let connect_options = SqliteConnectOptions::from_str(database_url)
        .with_context(|| format!("Invalid DATABASE_URL: {}", database_url))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(connect_options)
        .await
        .context("Failed to connect to SQLite database")?;

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("Failed to run embedded SQLite migrations")?;

    Ok(pool)
}

fn ensure_sqlite_parent_dir(database_url: &str) -> Result<()> {
    let trimmed = database_url.trim();
    if trimmed.contains(":memory:") {
        return Ok(());
    }
    let without_scheme = trimmed
        .strip_prefix("sqlite://")
        .or_else(|| trimmed.strip_prefix("sqlite:"))
        .unwrap_or(trimmed);
    let path_part = without_scheme.split('?').next().unwrap_or("");
    if path_part.is_empty() {
        return Ok(());
    }
    if let Some(parent) = Path::new(path_part).parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!(
                    "Failed to create parent directory '{}' for SQLite database",
                    parent.display()
                )
            })?;
        }
    }
    Ok(())
}
