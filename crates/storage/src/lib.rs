//! PostgreSQL persistence for Mocksmith projects, blueprints, records, and request logs.
//!
//! This crate knows nothing about HTTP or axum types.

pub mod logs;
pub mod projects;
pub mod records;
pub mod versions;

use std::time::Duration;

use serde_json::Value;
pub use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use thiserror::Error;

pub use logs::{NewRequestLog, RequestLog, RequestLogSummary};
pub use projects::{NewProject, Project, ProjectSecrets};
pub use records::StoredRecord;
pub use versions::{BlueprintVersion, CurrentBlueprint, VersionSummary};

/// Request logs kept per project; older rows are pruned by the log writer.
pub const DEFAULT_LOG_RETENTION: i64 = 500;
/// Upper bound for a single log page.
pub const MAX_LOG_PAGE_SIZE: i64 = 500;
/// Default page size for log queries.
pub const DEFAULT_LOG_PAGE_SIZE: i64 = 100;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("project not found: {0}")]
    ProjectNotFound(String),
    #[error("duplicate project id: {0}")]
    DuplicateProject(String),
    #[error("blueprint version {version} not found for project {project_id}")]
    VersionNotFound { project_id: String, version: i32 },
    #[error("version conflict: expected parent {expected}, current is {actual}")]
    VersionConflict { expected: i32, actual: i32 },
    #[error("duplicate record key '{key}' in resource '{resource}'")]
    DuplicateKey { resource: String, key: String },
    #[error("invalid blueprint: {0}")]
    Validation(#[from] core_types::ValidationErrors),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("corrupt stored data: {0}")]
    CorruptData(String),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Connects a pooled client. Call [`migrate`] once at startup.
pub async fn connect(database_url: &str) -> Result<PgPool, StorageError> {
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(5))
        .connect(database_url)
        .await?;
    Ok(pool)
}

/// Runs the embedded migrations.
pub async fn migrate(pool: &PgPool) -> Result<(), StorageError> {
    sqlx::migrate!("./migrations").run(pool).await?;
    Ok(())
}

pub(crate) fn is_unique_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db) if db.is_unique_violation())
}

pub(crate) fn is_foreign_key_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db) if db.is_foreign_key_violation())
}

pub(crate) fn clamp_limit(limit: Option<i64>, default: i64, max: i64) -> i64 {
    limit.unwrap_or(default).clamp(1, max)
}

/// Renders a JSON scalar primary key as the text stored in `mock_records.record_key`.
pub(crate) fn record_key_string(value: &Value) -> Result<String, StorageError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        _ => Err(StorageError::InvalidInput(
            "primary key must be a string or number".to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn clamp_limit_bounds_values() {
        assert_eq!(clamp_limit(None, 100, 500), 100);
        assert_eq!(clamp_limit(Some(0), 100, 500), 1);
        assert_eq!(clamp_limit(Some(-5), 100, 500), 1);
        assert_eq!(clamp_limit(Some(50), 100, 500), 50);
        assert_eq!(clamp_limit(Some(9_999), 100, 500), 500);
    }

    #[test]
    fn record_key_string_accepts_scalars_only() {
        assert_eq!(record_key_string(&json!("abc")).expect("string key"), "abc");
        assert_eq!(record_key_string(&json!(42)).expect("number key"), "42");
        assert!(record_key_string(&json!(null)).is_err());
        assert!(record_key_string(&json!({})).is_err());
        assert!(record_key_string(&json!([1])).is_err());
    }
}
