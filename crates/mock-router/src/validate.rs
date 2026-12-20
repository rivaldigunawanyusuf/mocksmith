//! Strict payload validation and schema projection against the active blueprint.

use core_types::{Field, FieldError, FieldType, IdStrategy, MAX_JSON_DEPTH, Resource, json_depth};
use serde_json::{Map, Value};
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    Create,
    Replace,
    Update,
}

/// Validates a JSON body against a resource schema.
///
/// Read-only fields in the input are ignored. On create and replace, defaults are applied and
/// required fields must be present. Returns the cleaned values or every field error found.
pub fn validate_payload(
    resource: &Resource,
    mode: WriteMode,
    payload: &Value,
) -> Result<Map<String, Value>, Vec<FieldError>> {
    let Some(object) = payload.as_object() else {
        return Err(vec![FieldError::new(
            "",
            "type",
            "request body must be a JSON object",
        )]);
    };

    let mut errors = Vec::new();
    let mut values = Map::new();
    let mut provided = std::collections::BTreeSet::new();

    for (key, value) in object {
        if key == &resource.primary_key {
            continue;
        }
        let Some(field) = resource.field(key) else {
            errors.push(FieldError::new(
                key.clone(),
                "unknown_field",
                "field is not defined on this resource",
            ));
            continue;
        };
        if field.read_only {
            continue;
        }
        provided.insert(key.clone());
        match validate_value(field, value) {
            Some(error) => errors.push(error),
            None => {
                values.insert(key.clone(), value.clone());
            }
        }
    }

    if mode != WriteMode::Update {
        for field in &resource.fields {
            if field.read_only || provided.contains(&field.name) {
                continue;
            }
            if let Some(default) = &field.default {
                values.insert(field.name.clone(), default.clone());
            } else if field.required {
                errors.push(FieldError::new(
                    field.name.clone(),
                    "required",
                    "is required",
                ));
            }
        }
    }

    if errors.is_empty() {
        Ok(values)
    } else {
        Err(errors)
    }
}

/// Validates a single value against a field definition.
pub fn validate_value(field: &Field, value: &Value) -> Option<FieldError> {
    if value.is_null() {
        return if field.nullable {
            None
        } else {
            Some(FieldError::new(
                field.name.clone(),
                "nullable",
                "must not be null",
            ))
        };
    }

    let type_error = match field.ty {
        FieldType::String | FieldType::Text => match value.as_str() {
            Some(_) => None,
            None => Some(type_error(field, "expected string")),
        },
        FieldType::Email => match value.as_str() {
            None => Some(type_error(field, "expected string")),
            Some(text) if !is_valid_email(text) => {
                Some(format_error(field, "must be a valid email address"))
            }
            Some(_) => None,
        },
        FieldType::Url => match value.as_str() {
            None => Some(type_error(field, "expected string")),
            Some(text) if !is_valid_url(text) => {
                Some(format_error(field, "must be a valid http or https URL"))
            }
            Some(_) => None,
        },
        FieldType::Uuid => match value.as_str() {
            None => Some(type_error(field, "expected string")),
            Some(text) if Uuid::parse_str(text).is_err() => {
                Some(format_error(field, "must be a valid UUID"))
            }
            Some(_) => None,
        },
        FieldType::Date => match value.as_str() {
            None => Some(type_error(field, "expected string")),
            Some(text) if !is_valid_date(text) => {
                Some(format_error(field, "must be a date in YYYY-MM-DD format"))
            }
            Some(_) => None,
        },
        FieldType::Datetime => match value.as_str() {
            None => Some(type_error(field, "expected string")),
            Some(text) if !is_valid_datetime(text) => {
                Some(format_error(field, "must be an RFC 3339 date-time"))
            }
            Some(_) => None,
        },
        FieldType::Integer => {
            let valid = value.as_i64().is_some()
                || value
                    .as_u64()
                    .is_some_and(|number| i64::try_from(number).is_ok());
            if valid {
                None
            } else {
                Some(type_error(field, "expected integer"))
            }
        }
        FieldType::Number => {
            if value.is_number() {
                None
            } else {
                Some(type_error(field, "expected number"))
            }
        }
        FieldType::Boolean => {
            if value.is_boolean() {
                None
            } else {
                Some(type_error(field, "expected boolean"))
            }
        }
        FieldType::Enum => match value.as_str() {
            None => Some(type_error(field, "expected string")),
            Some(text) if !field.enum_values.iter().any(|allowed| allowed == text) => {
                Some(FieldError::new(
                    field.name.clone(),
                    "enum",
                    format!("must be one of: {}", field.enum_values.join(", ")),
                ))
            }
            Some(_) => None,
        },
        FieldType::Json => {
            if json_depth(value) > MAX_JSON_DEPTH {
                Some(FieldError::new(
                    field.name.clone(),
                    "json_too_deep",
                    format!("must not exceed JSON depth {MAX_JSON_DEPTH}"),
                ))
            } else {
                None
            }
        }
    };
    if type_error.is_some() {
        return type_error;
    }

    if value.is_number()
        && let Some(number) = value.as_f64()
    {
        if let Some(min) = field.min
            && number < min
        {
            return Some(FieldError::new(
                field.name.clone(),
                "min",
                format!("must be >= {min}"),
            ));
        }
        if let Some(max) = field.max
            && number > max
        {
            return Some(FieldError::new(
                field.name.clone(),
                "max",
                format!("must be <= {max}"),
            ));
        }
    }
    if let Some(text) = value.as_str()
        && let Some(max_length) = field.max_length
        && text.chars().count() as u32 > max_length
    {
        return Some(FieldError::new(
            field.name.clone(),
            "max_length",
            format!("must be at most {max_length} characters"),
        ));
    }
    None
}

/// Projects stored JSON through the current schema: unknown keys are hidden and missing
/// fields are filled with their default or null.
pub fn project_record(resource: &Resource, data: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for field in &resource.fields {
        if let Some(value) = data.get(&field.name) {
            out.insert(field.name.clone(), value.clone());
        } else if let Some(default) = &field.default {
            out.insert(field.name.clone(), default.clone());
        } else {
            out.insert(field.name.clone(), Value::Null);
        }
    }
    out
}

/// Renders a stored record key for the typed primary key field.
pub fn key_value_for(resource: &Resource, key: &str) -> Value {
    match resource.id_strategy {
        IdStrategy::Increment => key
            .parse::<i64>()
            .map_or_else(|_| Value::String(key.to_owned()), Value::from),
        IdStrategy::Uuid => Value::String(key.to_owned()),
    }
}

/// Renders a JSON scalar as the text form used for record keys.
pub fn key_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Fills server-managed timestamps on create when the resource declares them as read-only.
pub fn apply_create_timestamps(resource: &Resource, values: &mut Map<String, Value>, now: &str) {
    // Server-managed read-only datetimes (created_at, updated_at, placed_at, sold_at, ...) are
    // filled on create unless the schema gives them an explicit default.
    for field in &resource.fields {
        if field.read_only
            && field.ty == FieldType::Datetime
            && field.default.is_none()
            && !values.contains_key(&field.name)
        {
            values.insert(field.name.clone(), Value::String(now.to_owned()));
        }
    }
}

/// Refreshes `updated_at` on replace and update when the resource declares it as read-only.
pub fn apply_update_timestamp(resource: &Resource, values: &mut Map<String, Value>, now: &str) {
    if let Some(field) = resource.field("updated_at")
        && field.read_only
    {
        values.insert("updated_at".to_owned(), Value::String(now.to_owned()));
    }
}

fn type_error(field: &Field, message: &str) -> FieldError {
    FieldError::new(field.name.clone(), "type", message)
}

fn format_error(field: &Field, message: &str) -> FieldError {
    FieldError::new(field.name.clone(), "format", message)
}

fn is_valid_email(text: &str) -> bool {
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !text.chars().any(char::is_whitespace)
}

fn is_valid_url(text: &str) -> bool {
    url::Url::parse(text).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
}

fn is_valid_date(text: &str) -> bool {
    time::Date::parse(text, format_description!("[year]-[month]-[day]")).is_ok()
}

fn is_valid_datetime(text: &str) -> bool {
    time::OffsetDateTime::parse(text, &Rfc3339).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::{Provenance, SeedSource};
    use serde_json::json;

    fn resource() -> Resource {
        serde_json::from_value(json!({
            "name": "orders",
            "label": "Orders",
            "primary_key": "id",
            "id_strategy": "increment",
            "fields": [
                { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "provenance": "schema_verified" },
                { "name": "customer_email", "type": "email", "required": true, "provenance": "schema_verified" },
                { "name": "status", "type": "enum", "enum_values": ["pending", "paid"], "required": true, "provenance": "schema_verified" },
                { "name": "total", "type": "number", "min": 0.0, "max": 1000.0, "provenance": "schema_verified" },
                { "name": "quantity", "type": "integer", "default": 1, "provenance": "schema_verified" },
                { "name": "notes", "type": "text", "nullable": true, "max_length": 10, "provenance": "schema_verified" },
                { "name": "created_at", "type": "datetime", "read_only": true, "provenance": "schema_verified" }
            ],
            "seed": [],
            "seed_source": "fixture",
            "provenance": "schema_verified"
        }))
        .expect("resource fixture")
    }

    #[test]
    fn create_applies_defaults_and_ignores_read_only_input() {
        let values = validate_payload(
            &resource(),
            WriteMode::Create,
            &json!({
                "id": 99,
                "customer_email": "ava@example.com",
                "status": "paid",
                "total": 12.5,
                "created_at": "not checked"
            }),
        )
        .expect("valid payload");
        assert!(!values.contains_key("id"));
        assert!(!values.contains_key("created_at"));
        assert_eq!(values["quantity"], json!(1));
        assert_eq!(values["status"], json!("paid"));
        assert_eq!(values["total"], json!(12.5));
    }

    #[test]
    fn create_reports_every_field_error() {
        let errors = validate_payload(
            &resource(),
            WriteMode::Create,
            &json!({
                "customer_email": "not-an-email",
                "status": "refunded",
                "total": -1,
                "notes": "this note is too long",
                "mystery": true
            }),
        )
        .expect_err("invalid payload");
        let pairs: Vec<(String, String)> = errors
            .into_iter()
            .map(|error| (error.field, error.code))
            .collect();
        assert!(pairs.contains(&("customer_email".to_owned(), "format".to_owned())));
        assert!(pairs.contains(&("status".to_owned(), "enum".to_owned())));
        assert!(pairs.contains(&("total".to_owned(), "min".to_owned())));
        assert!(pairs.contains(&("notes".to_owned(), "max_length".to_owned())));
        assert!(pairs.contains(&("mystery".to_owned(), "unknown_field".to_owned())));
    }

    #[test]
    fn missing_required_and_wrong_types_are_reported() {
        let errors = validate_payload(&resource(), WriteMode::Create, &json!({}))
            .expect_err("missing required");
        assert!(
            errors
                .iter()
                .any(|e| e.field == "customer_email" && e.code == "required")
        );
        assert!(
            errors
                .iter()
                .any(|e| e.field == "status" && e.code == "required")
        );

        let errors = validate_payload(
            &resource(),
            WriteMode::Create,
            &json!({ "customer_email": "a@b.co", "status": "paid", "total": "12", "quantity": 1.5 }),
        )
        .expect_err("wrong types");
        assert!(
            errors
                .iter()
                .any(|e| e.field == "total" && e.code == "type")
        );
        assert!(
            errors
                .iter()
                .any(|e| e.field == "quantity" && e.code == "type")
        );
    }

    #[test]
    fn update_only_validates_provided_fields() {
        let values = validate_payload(
            &resource(),
            WriteMode::Update,
            &json!({ "status": "pending" }),
        )
        .expect("partial payload");
        assert_eq!(values.len(), 1);
        assert_eq!(values["status"], json!("pending"));

        let errors = validate_payload(&resource(), WriteMode::Update, &json!({ "notes": null }))
            .expect("nullable null is allowed");
        assert_eq!(errors["notes"], Value::Null);

        let errors = validate_payload(
            &resource(),
            WriteMode::Update,
            &json!({ "customer_email": null }),
        )
        .expect_err("non-nullable field rejects null");
        assert_eq!(errors[0].code, "nullable");
    }

    #[test]
    fn non_object_bodies_are_rejected() {
        let errors = validate_payload(&resource(), WriteMode::Create, &json!([1, 2]))
            .expect_err("array rejected");
        assert_eq!(errors[0].code, "type");
    }

    #[test]
    fn projection_hides_unknown_keys_and_fills_missing_fields() {
        let resource = resource();
        let stored = json!({
            "id": 1,
            "customer_email": "ava@example.com",
            "status": "paid",
            "legacy_column": "hidden"
        })
        .as_object()
        .expect("object")
        .clone();
        let projected = project_record(&resource, &stored);
        assert!(!projected.contains_key("legacy_column"));
        assert_eq!(projected["quantity"], json!(1));
        assert_eq!(projected["notes"], Value::Null);
        assert_eq!(projected["total"], Value::Null);
    }

    #[test]
    fn timestamps_fill_only_read_only_fields() {
        let resource = resource();
        let mut values = Map::new();
        apply_create_timestamps(&resource, &mut values, "2026-12-21T03:00:00Z");
        assert_eq!(values["created_at"], json!("2026-12-21T03:00:00Z"));
        assert!(!values.contains_key("updated_at"));
        apply_update_timestamp(&resource, &mut values, "2026-12-21T04:00:00Z");
        assert!(!values.contains_key("updated_at"));
    }
}
