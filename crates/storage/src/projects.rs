//! Project CRUD, chaos state, secrets, seed reset, and TTL sweeping.

use std::collections::BTreeMap;

use core_types::{ChaosConfig, EndpointChaos, MAX_NAME_LEN, ProjectBlueprint, VersionAuthor};
use sqlx::types::Json;
use sqlx::types::time::OffsetDateTime;
use sqlx::{FromRow, PgConnection, PgPool};
use time::Duration;

use crate::{StorageError, is_unique_violation, record_key_string};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub current_version: i32,
    pub chaos: ChaosConfig,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

/// Server-side secrets for a project; never serialized to clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSecrets {
    pub owner_token_hash: String,
    pub jwt_secret: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct NewProject {
    pub id: String,
    pub name: String,
    pub owner_token_hash: String,
    pub jwt_secret: Vec<u8>,
    pub blueprint: ProjectBlueprint,
    pub ttl: Duration,
}

#[derive(FromRow)]
struct ProjectRow {
    id: String,
    name: String,
    current_version: i32,
    chaos: Json<ChaosConfig>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    expires_at: OffsetDateTime,
}

impl From<ProjectRow> for Project {
    fn from(row: ProjectRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            current_version: row.current_version,
            chaos: row.chaos.0,
            created_at: row.created_at,
            updated_at: row.updated_at,
            expires_at: row.expires_at,
        }
    }
}

/// Creates a project, its initial blueprint version, and its seed records atomically.
pub async fn create_project(pool: &PgPool, new: NewProject) -> Result<Project, StorageError> {
    new.blueprint.validate()?;
    if new.name.trim().is_empty() || new.name.chars().count() > MAX_NAME_LEN {
        return Err(StorageError::InvalidInput(format!(
            "project name must be 1 to {MAX_NAME_LEN} characters"
        )));
    }

    let mut tx = pool.begin().await?;
    let ttl_secs = new.ttl.whole_seconds() as f64;

    let row = sqlx::query_as::<_, ProjectRow>(
        r#"INSERT INTO projects (id, name, chaos, owner_token_hash, jwt_secret, expires_at)
           VALUES ($1, $2, '{}'::jsonb, $3, $4, now() + make_interval(secs => $5))
           RETURNING id, name, current_version, chaos, created_at, updated_at, expires_at"#,
    )
    .bind(&new.id)
    .bind(&new.name)
    .bind(&new.owner_token_hash)
    .bind(&new.jwt_secret)
    .bind(ttl_secs)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            StorageError::DuplicateProject(new.id.clone())
        } else {
            StorageError::Database(error)
        }
    })?;

    sqlx::query(
        r#"INSERT INTO blueprint_versions (project_id, version, parent_version, created_by, change_summary, blueprint)
           VALUES ($1, 1, NULL, $2, $3, $4)"#,
    )
    .bind(&new.id)
    .bind(VersionAuthor::Import.as_str())
    .bind("Initial version")
    .bind(Json(&new.blueprint))
    .execute(&mut *tx)
    .await?;

    insert_seed_records(&mut tx, &new.id, &new.blueprint).await?;
    tx.commit().await?;

    Ok(row.into())
}

pub async fn get_project(pool: &PgPool, id: &str) -> Result<Option<Project>, StorageError> {
    let row = sqlx::query_as::<_, ProjectRow>(
        "SELECT id, name, current_version, chaos, created_at, updated_at, expires_at FROM projects WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn list_projects(pool: &PgPool) -> Result<Vec<Project>, StorageError> {
    let rows = sqlx::query_as::<_, ProjectRow>(
        "SELECT id, name, current_version, chaos, created_at, updated_at, expires_at FROM projects ORDER BY created_at DESC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn rename_project(
    pool: &PgPool,
    id: &str,
    name: &str,
) -> Result<Option<Project>, StorageError> {
    if name.trim().is_empty() || name.chars().count() > MAX_NAME_LEN {
        return Err(StorageError::InvalidInput(format!(
            "project name must be 1 to {MAX_NAME_LEN} characters"
        )));
    }
    let row = sqlx::query_as::<_, ProjectRow>(
        "UPDATE projects SET name = $2, updated_at = now() WHERE id = $1 RETURNING id, name, current_version, chaos, created_at, updated_at, expires_at",
    )
    .bind(id)
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn delete_project(pool: &PgPool, id: &str) -> Result<bool, StorageError> {
    let result = sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn get_project_secrets(
    pool: &PgPool,
    id: &str,
) -> Result<Option<ProjectSecrets>, StorageError> {
    let row = sqlx::query_as::<_, (String, Vec<u8>)>(
        "SELECT owner_token_hash, jwt_secret FROM projects WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(owner_token_hash, jwt_secret)| ProjectSecrets {
        owner_token_hash,
        jwt_secret,
    }))
}

/// Stores chaos for one endpoint. An inactive toggle removes the entry instead of storing zeros.
pub async fn set_endpoint_chaos(
    pool: &PgPool,
    project_id: &str,
    endpoint_id: &str,
    chaos: EndpointChaos,
) -> Result<Option<Project>, StorageError> {
    chaos
        .validate()
        .map_err(|error| StorageError::InvalidInput(error.to_string()))?;

    let row = if chaos.is_active() {
        sqlx::query_as::<_, ProjectRow>(
            r#"UPDATE projects
               SET chaos = jsonb_set(chaos, ARRAY[$2::text], $3, true), updated_at = now()
               WHERE id = $1
               RETURNING id, name, current_version, chaos, created_at, updated_at, expires_at"#,
        )
        .bind(project_id)
        .bind(endpoint_id)
        .bind(Json(&chaos))
        .fetch_optional(pool)
        .await?
    } else {
        sqlx::query_as::<_, ProjectRow>(
            r#"UPDATE projects
               SET chaos = chaos - $2::text, updated_at = now()
               WHERE id = $1
               RETURNING id, name, current_version, chaos, created_at, updated_at, expires_at"#,
        )
        .bind(project_id)
        .bind(endpoint_id)
        .fetch_optional(pool)
        .await?
    };
    Ok(row.map(Into::into))
}

/// Removes every chaos toggle from a project. Returns false when the project does not exist.
pub async fn clear_chaos(pool: &PgPool, project_id: &str) -> Result<bool, StorageError> {
    let result =
        sqlx::query("UPDATE projects SET chaos = '{}'::jsonb, updated_at = now() WHERE id = $1")
            .bind(project_id)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() == 1)
}

/// Replaces every mock record with the current blueprint version's seed rows.
pub async fn seed_reset(
    pool: &PgPool,
    project_id: &str,
) -> Result<BTreeMap<String, u64>, StorageError> {
    let mut tx = pool.begin().await?;

    let current: Option<(i32,)> =
        sqlx::query_as("SELECT current_version FROM projects WHERE id = $1 FOR UPDATE")
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((current_version,)) = current else {
        return Err(StorageError::ProjectNotFound(project_id.to_owned()));
    };

    let stored: Option<(Json<ProjectBlueprint>,)> = sqlx::query_as(
        "SELECT blueprint FROM blueprint_versions WHERE project_id = $1 AND version = $2",
    )
    .bind(project_id)
    .bind(current_version)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((Json(blueprint),)) = stored else {
        return Err(StorageError::VersionNotFound {
            project_id: project_id.to_owned(),
            version: current_version,
        });
    };
    blueprint.validate()?;

    sqlx::query("DELETE FROM mock_records WHERE project_id = $1")
        .bind(project_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM resource_counters WHERE project_id = $1")
        .bind(project_id)
        .execute(&mut *tx)
        .await?;

    let counts = insert_seed_records(&mut tx, project_id, &blueprint).await?;
    sqlx::query("UPDATE projects SET updated_at = now() WHERE id = $1")
        .bind(project_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(counts)
}

/// Deletes every project whose expiry is at or before `now`. Cascades to versions, records, and logs.
pub async fn sweep_expired_projects(
    pool: &PgPool,
    now: OffsetDateTime,
) -> Result<u64, StorageError> {
    let result = sqlx::query("DELETE FROM projects WHERE expires_at <= $1")
        .bind(now)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

pub(crate) async fn insert_seed_records(
    conn: &mut PgConnection,
    project_id: &str,
    blueprint: &ProjectBlueprint,
) -> Result<BTreeMap<String, u64>, StorageError> {
    let mut counts = BTreeMap::new();
    for resource in &blueprint.resources {
        let mut max_integer_key: Option<i64> = None;
        for row in &resource.seed {
            let key_value = row.get(&resource.primary_key).ok_or_else(|| {
                StorageError::InvalidInput(format!(
                    "seed row in '{}' is missing primary key '{}'",
                    resource.name, resource.primary_key
                ))
            })?;
            let key = record_key_string(key_value)?;
            if let Some(integer) = key_value.as_i64() {
                max_integer_key = Some(max_integer_key.map_or(integer, |max| max.max(integer)));
            }
            sqlx::query(
                "INSERT INTO mock_records (project_id, resource_name, record_key, data) VALUES ($1, $2, $3, $4)",
            )
            .bind(project_id)
            .bind(&resource.name)
            .bind(&key)
            .bind(Json(row))
            .execute(&mut *conn)
            .await?;
        }
        let next_value = max_integer_key.map_or(1, |max| max.saturating_add(1).max(1));
        sqlx::query(
            r#"INSERT INTO resource_counters (project_id, resource_name, next_value)
               VALUES ($1, $2, $3)
               ON CONFLICT (project_id, resource_name) DO UPDATE SET next_value = EXCLUDED.next_value"#,
        )
        .bind(project_id)
        .bind(&resource.name)
        .bind(next_value)
        .execute(&mut *conn)
        .await?;
        counts.insert(resource.name.clone(), resource.seed.len() as u64);
    }
    Ok(counts)
}
