//! Blueprint-backed write rules shared by the mock router and the workspace data API.

use core_types::{ApiError, ErrorCode, Field, FieldError, Resource};
use serde_json::{Map, Value};
use storage::StorageError;
use time::OffsetDateTime;

use crate::runtime::ProjectRuntime;
use crate::state::AppState;
use crate::validate;

pub async fn check_references(
    state: &AppState,
    runtime: &ProjectRuntime,
    resource: &Resource,
    values: &Map<String, Value>,
) -> Result<(), ApiError> {
    let mut errors = Vec::new();
    for field in &resource.fields {
        let Some(reference) = &field.references else {
            continue;
        };
        let Some(value) = values.get(&field.name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let Some(key) = validate::key_string(value) else {
            continue;
        };
        let exists = storage::records::get_record(
            &state.pool,
            &runtime.project_id,
            &reference.resource,
            &key,
        )
        .await
        .map_err(storage_failure)?;
        if exists.is_none() {
            errors.push(FieldError::new(
                field.name.clone(),
                "reference_not_found",
                format!("no '{}' record with key {key}", reference.resource),
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError {
            code: ErrorCode::ReferenceNotFound,
            detail: match errors.len() {
                1 => "1 referenced record does not exist".to_owned(),
                count => format!("{count} referenced records do not exist"),
            },
            errors,
            hint: None,
            chaos: false,
        })
    }
}

pub async fn check_unique(
    state: &AppState,
    runtime: &ProjectRuntime,
    resource: &Resource,
    values: &Map<String, Value>,
    exclude_key: Option<&str>,
) -> Result<(), ApiError> {
    let unique_fields: Vec<&Field> = resource
        .fields
        .iter()
        .filter(|field| field.unique && field.name != resource.primary_key)
        .collect();
    if unique_fields.is_empty() {
        return Ok(());
    }
    let stored = storage::records::list_records(&state.pool, &runtime.project_id, &resource.name)
        .await
        .map_err(storage_failure)?;
    let mut errors = Vec::new();
    for field in unique_fields {
        let Some(candidate) = values.get(&field.name) else {
            continue;
        };
        if candidate.is_null() {
            continue;
        }
        let taken = stored.iter().any(|record| {
            if exclude_key.is_some_and(|key| record.key == key) {
                return false;
            }
            record
                .data
                .get(&field.name)
                .is_some_and(|existing| scalar_equal(existing, candidate))
        });
        if taken {
            errors.push(FieldError::new(
                field.name.clone(),
                "unique_violation",
                "value already exists",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError {
            code: ErrorCode::UniqueViolation,
            detail: match errors.len() {
                1 => "1 field must be unique".to_owned(),
                count => format!("{count} fields must be unique"),
            },
            errors,
            hint: None,
            chaos: false,
        })
    }
}

pub async fn check_limits(
    state: &AppState,
    runtime: &ProjectRuntime,
    resource: &Resource,
) -> Result<(), ApiError> {
    let count = storage::records::count_records(&state.pool, &runtime.project_id, &resource.name)
        .await
        .map_err(storage_failure)?;
    if count >= state.config.max_records_per_resource {
        return Err(ApiError::new(
            ErrorCode::RecordLimitReached,
            format!(
                "resource '{}' reached the limit of {} records",
                resource.name, state.config.max_records_per_resource
            ),
        ));
    }
    let counts = storage::records::count_records_by_resource(&state.pool, &runtime.project_id)
        .await
        .map_err(storage_failure)?;
    let total: i64 = counts.values().sum();
    if total >= state.config.max_records_per_project {
        return Err(ApiError::new(
            ErrorCode::RecordLimitReached,
            format!(
                "project reached the limit of {} records",
                state.config.max_records_per_project
            ),
        ));
    }
    Ok(())
}

pub async fn check_referenced_by(
    state: &AppState,
    runtime: &ProjectRuntime,
    resource: &Resource,
    key: &str,
) -> Result<(), ApiError> {
    let key_value = validate::key_value_for(resource, key);
    for candidate in &runtime.blueprint.resources {
        for field in &candidate.fields {
            let Some(reference) = &field.references else {
                continue;
            };
            if reference.resource != resource.name || reference.field != resource.primary_key {
                continue;
            }
            let stored =
                storage::records::list_records(&state.pool, &runtime.project_id, &candidate.name)
                    .await
                    .map_err(storage_failure)?;
            let referenced = stored.iter().any(|record| {
                record
                    .data
                    .get(&field.name)
                    .is_some_and(|value| scalar_equal(value, &key_value))
            });
            if referenced {
                return Err(ApiError::new(
                    ErrorCode::ReferencedBy,
                    format!(
                        "record is referenced by '{}.{}'",
                        candidate.name, field.name
                    ),
                ));
            }
        }
    }
    Ok(())
}

pub fn scalar_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        _ => false,
    }
}

pub fn record_not_found(resource: &Resource, key: &str) -> ApiError {
    ApiError::new(
        ErrorCode::RecordNotFound,
        format!("no '{}' record with key '{key}'", resource.name),
    )
}

pub fn internal_error() -> ApiError {
    ApiError::new(
        ErrorCode::InternalError,
        "the request could not be completed",
    )
}

pub fn storage_failure(error: StorageError) -> ApiError {
    tracing::error!(%error, "storage failure in mock router");
    internal_error()
}

pub fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}
