//! Request log insertion, querying, and retention pruning.

use core_types::{ChaosEffect, HttpMethod, Origin};
use serde_json::{Map, Value};
use sqlx::types::Json;
use sqlx::types::time::OffsetDateTime;
use sqlx::{FromRow, PgPool};

use crate::{
    DEFAULT_LOG_PAGE_SIZE, MAX_LOG_PAGE_SIZE, StorageError, clamp_limit, is_foreign_key_violation,
};

/// Telemetry for one mock request. Bodies are stored already redacted and truncated.
#[derive(Debug, Clone)]
pub struct NewRequestLog {
    pub project_id: String,
    pub method: HttpMethod,
    pub path: String,
    pub query: Option<String>,
    pub endpoint_id: Option<String>,
    pub status: u16,
    /// Server processing time, excluding simulated chaos delay.
    pub duration_ms: u64,
    pub simulated_delay_ms: u64,
    pub chaos: Vec<ChaosEffect>,
    pub origin: Origin,
    pub client_ip_hash: Option<String>,
    pub request_headers: Map<String, Value>,
    pub request_body: Option<String>,
    pub response_body: Option<String>,
    pub response_size_bytes: u64,
}

/// Row shown in the activity list; bodies and headers are omitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestLogSummary {
    pub id: i64,
    pub received_at: OffsetDateTime,
    pub method: HttpMethod,
    pub path: String,
    pub endpoint_id: Option<String>,
    pub status: u16,
    pub duration_ms: u64,
    pub simulated_delay_ms: u64,
    pub chaos: Vec<ChaosEffect>,
    pub origin: Origin,
}

/// Full log row returned by the detail endpoint.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestLog {
    pub id: i64,
    pub received_at: OffsetDateTime,
    pub method: HttpMethod,
    pub path: String,
    pub query: Option<String>,
    pub endpoint_id: Option<String>,
    pub status: u16,
    pub duration_ms: u64,
    pub simulated_delay_ms: u64,
    pub chaos: Vec<ChaosEffect>,
    pub origin: Origin,
    pub client_ip_hash: Option<String>,
    pub request_headers: Map<String, Value>,
    pub request_body: Option<String>,
    pub response_body: Option<String>,
    pub response_size_bytes: u64,
}

#[derive(FromRow)]
struct SummaryRow {
    id: i64,
    received_at: OffsetDateTime,
    method: String,
    path: String,
    endpoint_id: Option<String>,
    status: i32,
    duration_ms: i64,
    simulated_delay_ms: i64,
    chaos: Json<Vec<ChaosEffect>>,
    origin: String,
}

impl TryFrom<SummaryRow> for RequestLogSummary {
    type Error = StorageError;

    fn try_from(row: SummaryRow) -> Result<Self, Self::Error> {
        let method = row
            .method
            .parse::<HttpMethod>()
            .map_err(StorageError::CorruptData)?;
        let origin = row
            .origin
            .parse::<Origin>()
            .map_err(StorageError::CorruptData)?;
        let status = u16::try_from(row.status).map_err(|_| {
            StorageError::CorruptData(format!("status out of range: {}", row.status))
        })?;
        let duration_ms = u64::try_from(row.duration_ms)
            .map_err(|_| StorageError::CorruptData("negative duration_ms".to_owned()))?;
        let simulated_delay_ms = u64::try_from(row.simulated_delay_ms)
            .map_err(|_| StorageError::CorruptData("negative simulated_delay_ms".to_owned()))?;
        Ok(Self {
            id: row.id,
            received_at: row.received_at,
            method,
            path: row.path,
            endpoint_id: row.endpoint_id,
            status,
            duration_ms,
            simulated_delay_ms,
            chaos: row.chaos.0,
            origin,
        })
    }
}

#[derive(FromRow)]
struct DetailRow {
    id: i64,
    received_at: OffsetDateTime,
    method: String,
    path: String,
    query: Option<String>,
    endpoint_id: Option<String>,
    status: i32,
    duration_ms: i64,
    simulated_delay_ms: i64,
    chaos: Json<Vec<ChaosEffect>>,
    origin: String,
    client_ip_hash: Option<String>,
    request_headers: Json<Map<String, Value>>,
    request_body: Option<String>,
    response_body: Option<String>,
    response_size_bytes: i64,
}

impl TryFrom<DetailRow> for RequestLog {
    type Error = StorageError;

    fn try_from(row: DetailRow) -> Result<Self, Self::Error> {
        let method = row
            .method
            .parse::<HttpMethod>()
            .map_err(StorageError::CorruptData)?;
        let origin = row
            .origin
            .parse::<Origin>()
            .map_err(StorageError::CorruptData)?;
        let status = u16::try_from(row.status).map_err(|_| {
            StorageError::CorruptData(format!("status out of range: {}", row.status))
        })?;
        let duration_ms = u64::try_from(row.duration_ms)
            .map_err(|_| StorageError::CorruptData("negative duration_ms".to_owned()))?;
        let simulated_delay_ms = u64::try_from(row.simulated_delay_ms)
            .map_err(|_| StorageError::CorruptData("negative simulated_delay_ms".to_owned()))?;
        let response_size_bytes = u64::try_from(row.response_size_bytes)
            .map_err(|_| StorageError::CorruptData("negative response_size_bytes".to_owned()))?;
        Ok(Self {
            id: row.id,
            received_at: row.received_at,
            method,
            path: row.path,
            query: row.query,
            endpoint_id: row.endpoint_id,
            status,
            duration_ms,
            simulated_delay_ms,
            chaos: row.chaos.0,
            origin,
            client_ip_hash: row.client_ip_hash,
            request_headers: row.request_headers.0,
            request_body: row.request_body,
            response_body: row.response_body,
            response_size_bytes,
        })
    }
}

/// Inserts one log row and returns its ID.
pub async fn insert_request_log(pool: &PgPool, log: &NewRequestLog) -> Result<i64, StorageError> {
    let result = sqlx::query_scalar::<_, i64>(
        r#"INSERT INTO request_logs
               (project_id, method, path, query, endpoint_id, status, duration_ms,
                simulated_delay_ms, chaos, origin, client_ip_hash, request_headers,
                request_body, response_body, response_size_bytes)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
           RETURNING id"#,
    )
    .bind(&log.project_id)
    .bind(log.method.as_str())
    .bind(&log.path)
    .bind(&log.query)
    .bind(&log.endpoint_id)
    .bind(i32::from(log.status))
    .bind(i64::try_from(log.duration_ms).unwrap_or(i64::MAX))
    .bind(i64::try_from(log.simulated_delay_ms).unwrap_or(i64::MAX))
    .bind(Json(&log.chaos))
    .bind(log.origin.as_str())
    .bind(&log.client_ip_hash)
    .bind(Json(&log.request_headers))
    .bind(&log.request_body)
    .bind(&log.response_body)
    .bind(i64::try_from(log.response_size_bytes).unwrap_or(i64::MAX))
    .fetch_one(pool)
    .await;

    match result {
        Ok(id) => Ok(id),
        Err(error) if is_foreign_key_violation(&error) => {
            Err(StorageError::ProjectNotFound(log.project_id.clone()))
        }
        Err(error) => Err(StorageError::Database(error)),
    }
}

/// Lists logs newest first, optionally older than `before_id`.
pub async fn list_request_logs(
    pool: &PgPool,
    project_id: &str,
    limit: Option<i64>,
    before_id: Option<i64>,
) -> Result<Vec<RequestLogSummary>, StorageError> {
    let limit = clamp_limit(limit, DEFAULT_LOG_PAGE_SIZE, MAX_LOG_PAGE_SIZE);
    let rows = sqlx::query_as::<_, SummaryRow>(
        r#"SELECT id, received_at, method, path, endpoint_id, status, duration_ms,
                  simulated_delay_ms, chaos, origin
           FROM request_logs
           WHERE project_id = $1 AND ($3::bigint IS NULL OR id < $3)
           ORDER BY id DESC
           LIMIT $2"#,
    )
    .bind(project_id)
    .bind(limit)
    .bind(before_id)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(RequestLogSummary::try_from).collect()
}

pub async fn get_request_log(
    pool: &PgPool,
    project_id: &str,
    log_id: i64,
) -> Result<Option<RequestLog>, StorageError> {
    let row = sqlx::query_as::<_, DetailRow>(
        r#"SELECT id, received_at, method, path, query, endpoint_id, status, duration_ms,
                  simulated_delay_ms, chaos, origin, client_ip_hash, request_headers,
                  request_body, response_body, response_size_bytes
           FROM request_logs
           WHERE project_id = $1 AND id = $2"#,
    )
    .bind(project_id)
    .bind(log_id)
    .fetch_optional(pool)
    .await?;
    row.map(RequestLog::try_from).transpose()
}

/// Deletes every log beyond the newest `keep` rows for a project.
pub async fn prune_request_logs(
    pool: &PgPool,
    project_id: &str,
    keep: i64,
) -> Result<u64, StorageError> {
    let keep = keep.max(0);
    let result = sqlx::query(
        r#"DELETE FROM request_logs
           WHERE project_id = $1
             AND id NOT IN (
                 SELECT id FROM request_logs
                 WHERE project_id = $1
                 ORDER BY id DESC
                 LIMIT $2
             )"#,
    )
    .bind(project_id)
    .bind(keep)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

pub async fn count_request_logs(pool: &PgPool, project_id: &str) -> Result<i64, StorageError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM request_logs WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(pool)
        .await?;
    Ok(count)
}
