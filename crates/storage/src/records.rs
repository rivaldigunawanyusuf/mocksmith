//! Stateful CRUD over `mock_records` and increment key allocation.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use sqlx::types::Json;
use sqlx::types::time::OffsetDateTime;
use sqlx::{FromRow, PgPool};

use crate::{StorageError, is_foreign_key_violation, is_unique_violation};

#[derive(Debug, Clone, PartialEq)]
pub struct StoredRecord {
    pub id: i64,
    pub project_id: String,
    pub resource_name: String,
    /// Resource primary key rendered as text.
    pub key: String,
    pub data: Map<String, Value>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(FromRow)]
struct RecordRow {
    id: i64,
    project_id: String,
    resource_name: String,
    record_key: String,
    data: Json<Map<String, Value>>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

impl From<RecordRow> for StoredRecord {
    fn from(row: RecordRow) -> Self {
        Self {
            id: row.id,
            project_id: row.project_id,
            resource_name: row.resource_name,
            key: row.record_key,
            data: row.data.0,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Lists every record of a resource in insertion order.
pub async fn list_records(
    pool: &PgPool,
    project_id: &str,
    resource_name: &str,
) -> Result<Vec<StoredRecord>, StorageError> {
    let rows = sqlx::query_as::<_, RecordRow>(
        r#"SELECT id, project_id, resource_name, record_key, data, created_at, updated_at
           FROM mock_records
           WHERE project_id = $1 AND resource_name = $2
           ORDER BY id ASC"#,
    )
    .bind(project_id)
    .bind(resource_name)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn get_record(
    pool: &PgPool,
    project_id: &str,
    resource_name: &str,
    key: &str,
) -> Result<Option<StoredRecord>, StorageError> {
    let row = sqlx::query_as::<_, RecordRow>(
        r#"SELECT id, project_id, resource_name, record_key, data, created_at, updated_at
           FROM mock_records
           WHERE project_id = $1 AND resource_name = $2 AND record_key = $3"#,
    )
    .bind(project_id)
    .bind(resource_name)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn create_record(
    pool: &PgPool,
    project_id: &str,
    resource_name: &str,
    key: &str,
    data: Map<String, Value>,
) -> Result<StoredRecord, StorageError> {
    let result = sqlx::query_as::<_, RecordRow>(
        r#"INSERT INTO mock_records (project_id, resource_name, record_key, data)
           VALUES ($1, $2, $3, $4)
           RETURNING id, project_id, resource_name, record_key, data, created_at, updated_at"#,
    )
    .bind(project_id)
    .bind(resource_name)
    .bind(key)
    .bind(Json(&data))
    .fetch_one(pool)
    .await;

    match result {
        Ok(row) => Ok(row.into()),
        Err(error) if is_unique_violation(&error) => Err(StorageError::DuplicateKey {
            resource: resource_name.to_owned(),
            key: key.to_owned(),
        }),
        Err(error) if is_foreign_key_violation(&error) => {
            Err(StorageError::ProjectNotFound(project_id.to_owned()))
        }
        Err(error) => Err(StorageError::Database(error)),
    }
}

/// Replaces a record's JSON document. Returns `None` when the record does not exist.
pub async fn update_record(
    pool: &PgPool,
    project_id: &str,
    resource_name: &str,
    key: &str,
    data: Map<String, Value>,
) -> Result<Option<StoredRecord>, StorageError> {
    let row = sqlx::query_as::<_, RecordRow>(
        r#"UPDATE mock_records
           SET data = $4, updated_at = now()
           WHERE project_id = $1 AND resource_name = $2 AND record_key = $3
           RETURNING id, project_id, resource_name, record_key, data, created_at, updated_at"#,
    )
    .bind(project_id)
    .bind(resource_name)
    .bind(key)
    .bind(Json(&data))
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

/// Returns true when a record was deleted.
pub async fn delete_record(
    pool: &PgPool,
    project_id: &str,
    resource_name: &str,
    key: &str,
) -> Result<bool, StorageError> {
    let result = sqlx::query(
        "DELETE FROM mock_records WHERE project_id = $1 AND resource_name = $2 AND record_key = $3",
    )
    .bind(project_id)
    .bind(resource_name)
    .bind(key)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn count_records(
    pool: &PgPool,
    project_id: &str,
    resource_name: &str,
) -> Result<i64, StorageError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mock_records WHERE project_id = $1 AND resource_name = $2",
    )
    .bind(project_id)
    .bind(resource_name)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// Row counts per resource for a project. Resources with zero rows are omitted.
pub async fn count_records_by_resource(
    pool: &PgPool,
    project_id: &str,
) -> Result<BTreeMap<String, i64>, StorageError> {
    let rows = sqlx::query_as::<_, (String, i64)>(
        "SELECT resource_name, COUNT(*)::bigint FROM mock_records WHERE project_id = $1 GROUP BY resource_name",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Allocates the next integer key for an increment resource. First call returns 1.
pub async fn allocate_increment_key(
    pool: &PgPool,
    project_id: &str,
    resource_name: &str,
) -> Result<i64, StorageError> {
    let result = sqlx::query_scalar::<_, i64>(
        r#"INSERT INTO resource_counters (project_id, resource_name, next_value)
           VALUES ($1, $2, 2)
           ON CONFLICT (project_id, resource_name)
           DO UPDATE SET next_value = resource_counters.next_value + 1
           RETURNING next_value - 1"#,
    )
    .bind(project_id)
    .bind(resource_name)
    .fetch_one(pool)
    .await;

    match result {
        Ok(value) => Ok(value),
        Err(error) if is_foreign_key_violation(&error) => {
            Err(StorageError::ProjectNotFound(project_id.to_owned()))
        }
        Err(error) => Err(StorageError::Database(error)),
    }
}
