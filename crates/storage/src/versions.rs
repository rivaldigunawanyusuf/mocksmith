//! Immutable blueprint version history, revisions, and atomic rollback.

use core_types::{ProjectBlueprint, VersionAuthor};
use sqlx::types::Json;
use sqlx::types::time::OffsetDateTime;
use sqlx::{FromRow, PgPool};

use crate::StorageError;

#[derive(Debug, Clone, PartialEq)]
pub struct BlueprintVersion {
    pub project_id: String,
    pub version: i32,
    pub parent_version: Option<i32>,
    pub created_by: VersionAuthor,
    pub change_summary: String,
    pub blueprint: ProjectBlueprint,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSummary {
    pub version: i32,
    pub parent_version: Option<i32>,
    pub created_by: VersionAuthor,
    pub change_summary: String,
    pub created_at: OffsetDateTime,
}

/// The version a project currently serves.
#[derive(Debug, Clone, PartialEq)]
pub struct CurrentBlueprint {
    pub version: i32,
    pub blueprint: ProjectBlueprint,
}

#[derive(FromRow)]
struct VersionRow {
    project_id: String,
    version: i32,
    parent_version: Option<i32>,
    created_by: String,
    change_summary: String,
    blueprint: Json<ProjectBlueprint>,
    created_at: OffsetDateTime,
}

impl TryFrom<VersionRow> for BlueprintVersion {
    type Error = StorageError;

    fn try_from(row: VersionRow) -> Result<Self, Self::Error> {
        let created_by = row
            .created_by
            .parse::<VersionAuthor>()
            .map_err(StorageError::CorruptData)?;
        Ok(Self {
            project_id: row.project_id,
            version: row.version,
            parent_version: row.parent_version,
            created_by,
            change_summary: row.change_summary,
            blueprint: row.blueprint.0,
            created_at: row.created_at,
        })
    }
}

#[derive(FromRow)]
struct SummaryRow {
    version: i32,
    parent_version: Option<i32>,
    created_by: String,
    change_summary: String,
    created_at: OffsetDateTime,
}

impl TryFrom<SummaryRow> for VersionSummary {
    type Error = StorageError;

    fn try_from(row: SummaryRow) -> Result<Self, Self::Error> {
        let created_by = row
            .created_by
            .parse::<VersionAuthor>()
            .map_err(StorageError::CorruptData)?;
        Ok(Self {
            version: row.version,
            parent_version: row.parent_version,
            created_by,
            change_summary: row.change_summary,
            created_at: row.created_at,
        })
    }
}

/// Lists versions newest first.
pub async fn list_versions(
    pool: &PgPool,
    project_id: &str,
) -> Result<Vec<VersionSummary>, StorageError> {
    let rows = sqlx::query_as::<_, SummaryRow>(
        r#"SELECT version, parent_version, created_by, change_summary, created_at
           FROM blueprint_versions
           WHERE project_id = $1
           ORDER BY version DESC"#,
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(VersionSummary::try_from).collect()
}

pub async fn get_version(
    pool: &PgPool,
    project_id: &str,
    version: i32,
) -> Result<Option<BlueprintVersion>, StorageError> {
    let row = sqlx::query_as::<_, VersionRow>(
        r#"SELECT project_id, version, parent_version, created_by, change_summary, blueprint, created_at
           FROM blueprint_versions
           WHERE project_id = $1 AND version = $2"#,
    )
    .bind(project_id)
    .bind(version)
    .fetch_optional(pool)
    .await?;
    row.map(BlueprintVersion::try_from).transpose()
}

/// Loads the blueprint of the project's current version in one query.
pub async fn get_current_blueprint(
    pool: &PgPool,
    project_id: &str,
) -> Result<Option<CurrentBlueprint>, StorageError> {
    let row = sqlx::query_as::<_, (i32, Json<ProjectBlueprint>)>(
        r#"SELECT v.version, v.blueprint
           FROM projects p
           JOIN blueprint_versions v ON v.project_id = p.id AND v.version = p.current_version
           WHERE p.id = $1"#,
    )
    .bind(project_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(version, blueprint)| CurrentBlueprint {
        version,
        blueprint: blueprint.0,
    }))
}

/// Appends a validated blueprint as the next version and advances `current_version`.
///
/// When `expected_parent` is set, the write fails with [`StorageError::VersionConflict`]
/// if another revision landed first.
pub async fn create_version(
    pool: &PgPool,
    project_id: &str,
    expected_parent: Option<i32>,
    blueprint: ProjectBlueprint,
    created_by: VersionAuthor,
    change_summary: &str,
) -> Result<BlueprintVersion, StorageError> {
    blueprint.validate()?;

    let mut tx = pool.begin().await?;
    let current: Option<(i32,)> =
        sqlx::query_as("SELECT current_version FROM projects WHERE id = $1 FOR UPDATE")
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((current_version,)) = current else {
        return Err(StorageError::ProjectNotFound(project_id.to_owned()));
    };
    if let Some(expected) = expected_parent
        && expected != current_version
    {
        return Err(StorageError::VersionConflict {
            expected,
            actual: current_version,
        });
    }

    let new_version = current_version + 1;
    let row = sqlx::query_as::<_, VersionRow>(
        r#"INSERT INTO blueprint_versions (project_id, version, parent_version, created_by, change_summary, blueprint)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING project_id, version, parent_version, created_by, change_summary, blueprint, created_at"#,
    )
    .bind(project_id)
    .bind(new_version)
    .bind(current_version)
    .bind(created_by.as_str())
    .bind(change_summary)
    .bind(Json(&blueprint))
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("UPDATE projects SET current_version = $2, updated_at = now() WHERE id = $1")
        .bind(project_id)
        .bind(new_version)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    BlueprintVersion::try_from(row)
}

/// Copies an older version into a new head version. History is never rewritten or deleted.
///
/// Records are left untouched; reads project stored JSON through the restored schema.
pub async fn rollback_to_version(
    pool: &PgPool,
    project_id: &str,
    to_version: i32,
    change_summary: Option<&str>,
) -> Result<BlueprintVersion, StorageError> {
    let mut tx = pool.begin().await?;
    let current: Option<(i32,)> =
        sqlx::query_as("SELECT current_version FROM projects WHERE id = $1 FOR UPDATE")
            .bind(project_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((current_version,)) = current else {
        return Err(StorageError::ProjectNotFound(project_id.to_owned()));
    };

    let target: Option<(Json<ProjectBlueprint>,)> = sqlx::query_as(
        "SELECT blueprint FROM blueprint_versions WHERE project_id = $1 AND version = $2",
    )
    .bind(project_id)
    .bind(to_version)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((Json(target_blueprint),)) = target else {
        return Err(StorageError::VersionNotFound {
            project_id: project_id.to_owned(),
            version: to_version,
        });
    };
    target_blueprint.validate()?;

    let new_version = current_version + 1;
    let summary = match change_summary
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        Some(text) => text.to_owned(),
        None => format!("Rollback to version {to_version}"),
    };

    let row = sqlx::query_as::<_, VersionRow>(
        r#"INSERT INTO blueprint_versions (project_id, version, parent_version, created_by, change_summary, blueprint)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING project_id, version, parent_version, created_by, change_summary, blueprint, created_at"#,
    )
    .bind(project_id)
    .bind(new_version)
    .bind(to_version)
    .bind(VersionAuthor::Rollback.as_str())
    .bind(&summary)
    .bind(Json(&target_blueprint))
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("UPDATE projects SET current_version = $2, updated_at = now() WHERE id = $1")
        .bind(project_id)
        .bind(new_version)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    BlueprintVersion::try_from(row)
}
