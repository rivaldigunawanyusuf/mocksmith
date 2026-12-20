//! Blueprint validation. Every import, revision, and rollback runs these rules.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::blueprint::{
    Action, Field, FieldType, HttpMethod, IdStrategy, MAX_BLUEPRINT_BYTES, MAX_DESCRIPTION_LEN,
    MAX_ENDPOINTS, MAX_ENUM_VALUES, MAX_FIELDS_PER_RESOURCE, MAX_JSON_DEPTH, MAX_NAME_LEN,
    MAX_RESOURCES, MAX_SCREENS, MAX_SEED_ROWS, ProjectBlueprint, RESERVED_RESOURCE_NAMES, Resource,
    SCHEMA_VERSION, SourceRef,
};
use crate::error::{ValidationErrors, ValidationIssue};

/// Validates a blueprint and returns every issue found, not just the first.
pub fn validate_blueprint(blueprint: &ProjectBlueprint) -> Result<(), ValidationErrors> {
    let mut issues = Vec::new();

    validate_header(blueprint, &mut issues);

    let mut resource_names: BTreeSet<&str> = BTreeSet::new();
    if blueprint.resources.is_empty() {
        issues.push(ValidationIssue::new(
            "resources",
            "too_few",
            "at least 1 resource is required",
        ));
    }
    if blueprint.resources.len() > MAX_RESOURCES {
        issues.push(ValidationIssue::new(
            "resources",
            "too_many",
            format!("at most {MAX_RESOURCES} resources are allowed"),
        ));
    }
    for (index, resource) in blueprint.resources.iter().enumerate() {
        let path = format!("resources[{index}].name");
        if !is_valid_resource_name(&resource.name) {
            issues.push(ValidationIssue::new(
                path.as_str(),
                "invalid_name",
                "must match ^[a-z][a-z0-9_]{0,47}$",
            ));
        } else if RESERVED_RESOURCE_NAMES.contains(&resource.name.as_str()) {
            issues.push(ValidationIssue::new(
                path.as_str(),
                "reserved_name",
                format!("'{}' is reserved", resource.name),
            ));
        }
        if !resource_names.insert(resource.name.as_str()) {
            issues.push(ValidationIssue::new(
                path.as_str(),
                "duplicate_name",
                format!("resource '{}' is defined more than once", resource.name),
            ));
        }
    }

    let mut resource_map: BTreeMap<&str, &Resource> = BTreeMap::new();
    for resource in &blueprint.resources {
        resource_map
            .entry(resource.name.as_str())
            .or_insert(resource);
    }

    validate_resources(blueprint, &resource_map, &mut issues);
    validate_seed_rows(blueprint, &mut issues);
    validate_seed_references(blueprint, &resource_map, &mut issues);
    validate_endpoints(blueprint, &resource_map, &mut issues);
    validate_screens(blueprint, &mut issues);
    validate_size(blueprint, &mut issues);

    if issues.is_empty() {
        Ok(())
    } else {
        Err(ValidationErrors(issues))
    }
}

fn validate_header(blueprint: &ProjectBlueprint, issues: &mut Vec<ValidationIssue>) {
    if blueprint.schema_version != SCHEMA_VERSION {
        issues.push(ValidationIssue::new(
            "schema_version",
            "unsupported_version",
            format!(
                "expected {SCHEMA_VERSION}, found {}",
                blueprint.schema_version
            ),
        ));
    }
    if blueprint.name.trim().is_empty() {
        issues.push(ValidationIssue::new(
            "name",
            "required",
            "must not be empty",
        ));
    } else if blueprint.name.chars().count() > MAX_NAME_LEN {
        issues.push(ValidationIssue::new(
            "name",
            "max_length",
            format!("must be at most {MAX_NAME_LEN} characters"),
        ));
    }
    if let Some(description) = &blueprint.description
        && description.chars().count() > MAX_DESCRIPTION_LEN
    {
        issues.push(ValidationIssue::new(
            "description",
            "max_length",
            format!("must be at most {MAX_DESCRIPTION_LEN} characters"),
        ));
    }
    if blueprint.source.label.trim().is_empty() {
        issues.push(ValidationIssue::new(
            "source.label",
            "required",
            "must not be empty",
        ));
    }
}

fn validate_resources(
    blueprint: &ProjectBlueprint,
    resource_map: &BTreeMap<&str, &Resource>,
    issues: &mut Vec<ValidationIssue>,
) {
    for (index, resource) in blueprint.resources.iter().enumerate() {
        let base = format!("resources[{index}]");

        if resource.fields.is_empty() {
            issues.push(ValidationIssue::new(
                format!("{base}.fields"),
                "too_few",
                "at least 1 field is required",
            ));
        }
        if resource.fields.len() > MAX_FIELDS_PER_RESOURCE {
            issues.push(ValidationIssue::new(
                format!("{base}.fields"),
                "too_many",
                format!("at most {MAX_FIELDS_PER_RESOURCE} fields are allowed"),
            ));
        }

        let mut field_names: BTreeSet<&str> = BTreeSet::new();
        for (field_index, field) in resource.fields.iter().enumerate() {
            let path = format!("{base}.fields[{field_index}]");
            if !is_valid_field_name(&field.name) {
                issues.push(ValidationIssue::new(
                    format!("{path}.name"),
                    "invalid_name",
                    "must match ^[a-zA-Z][a-zA-Z0-9_]{0,63}$",
                ));
            }
            if !field_names.insert(field.name.as_str()) {
                issues.push(ValidationIssue::new(
                    format!("{path}.name"),
                    "duplicate_name",
                    format!("field '{}' is defined more than once", field.name),
                ));
            }

            validate_field_constraints(field, &path, issues);

            if let Some(reference) = &field.references {
                match resource_map.get(reference.resource.as_str()) {
                    None => issues.push(ValidationIssue::new(
                        format!("{path}.references"),
                        "unknown_resource",
                        format!("resource '{}' does not exist", reference.resource),
                    )),
                    Some(target) if target.primary_key != reference.field => {
                        issues.push(ValidationIssue::new(
                            format!("{path}.references"),
                            "invalid_reference",
                            format!(
                                "must reference the primary key '{}' of '{}'",
                                target.primary_key, target.name
                            ),
                        ));
                    }
                    Some(_) => {}
                }
            }

            if let Some(source_ref) = &field.source_ref {
                validate_source_ref(source_ref, &format!("{path}.source_ref"), issues);
            }
        }

        validate_primary_key(resource, &base, issues);

        if resource.seed.len() > MAX_SEED_ROWS {
            issues.push(ValidationIssue::new(
                format!("{base}.seed"),
                "too_many_rows",
                format!("at most {MAX_SEED_ROWS} seed rows are allowed"),
            ));
        }
    }
}

fn validate_field_constraints(field: &Field, path: &str, issues: &mut Vec<ValidationIssue>) {
    match field.ty {
        FieldType::Enum => {
            if field.enum_values.is_empty() || field.enum_values.len() > MAX_ENUM_VALUES {
                issues.push(ValidationIssue::new(
                    format!("{path}.enum_values"),
                    "invalid_enum",
                    format!("enum fields need 1 to {MAX_ENUM_VALUES} values"),
                ));
            }
        }
        _ => {
            if !field.enum_values.is_empty() {
                issues.push(ValidationIssue::new(
                    format!("{path}.enum_values"),
                    "unexpected_enum_values",
                    "enum_values is only allowed when type is enum",
                ));
            }
        }
    }
    if let (Some(min), Some(max)) = (field.min, field.max)
        && min > max
    {
        issues.push(ValidationIssue::new(
            format!("{path}.min"),
            "invalid_range",
            "min must be less than or equal to max",
        ));
    }
    if field.max_length == Some(0) {
        issues.push(ValidationIssue::new(
            format!("{path}.max_length"),
            "invalid_range",
            "max_length must be at least 1",
        ));
    }
    if let Some(default) = &field.default
        && json_depth(default) > MAX_JSON_DEPTH
    {
        issues.push(ValidationIssue::new(
            format!("{path}.default"),
            "json_too_deep",
            format!("default value exceeds JSON depth {MAX_JSON_DEPTH}"),
        ));
    }
}

fn validate_primary_key(resource: &Resource, base: &str, issues: &mut Vec<ValidationIssue>) {
    let path = format!("{base}.primary_key");
    let Some(primary_key) = resource.primary_key_field() else {
        issues.push(ValidationIssue::new(
            path,
            "missing_primary_key",
            format!("primary key '{}' is not a field", resource.primary_key),
        ));
        return;
    };
    if !primary_key.read_only {
        issues.push(ValidationIssue::new(
            path.clone(),
            "primary_key_not_read_only",
            "primary key must be read_only",
        ));
    }
    if !primary_key.unique {
        issues.push(ValidationIssue::new(
            path.clone(),
            "primary_key_not_unique",
            "primary key must be unique",
        ));
    }
    let (expected, expected_name) = match resource.id_strategy {
        IdStrategy::Increment => (FieldType::Integer, "integer"),
        IdStrategy::Uuid => (FieldType::Uuid, "uuid"),
    };
    if primary_key.ty != expected {
        issues.push(ValidationIssue::new(
            path,
            "primary_key_type_mismatch",
            format!(
                "a {} key requires type {expected_name}",
                resource.id_strategy_name()
            ),
        ));
    }
}

fn validate_seed_rows(blueprint: &ProjectBlueprint, issues: &mut Vec<ValidationIssue>) {
    for (index, resource) in blueprint.resources.iter().enumerate() {
        let base = format!("resources[{index}]");
        let mut primary_keys: BTreeSet<String> = BTreeSet::new();

        for (row_index, row) in resource.seed.iter().enumerate() {
            let row_path = format!("{base}.seed[{row_index}]");
            if json_depth(&Value::Object(row.clone())) > MAX_JSON_DEPTH {
                issues.push(ValidationIssue::new(
                    row_path.clone(),
                    "json_too_deep",
                    format!("seed row exceeds JSON depth {MAX_JSON_DEPTH}"),
                ));
            }
            for key in row.keys() {
                if resource.field(key).is_none() {
                    issues.push(ValidationIssue::new(
                        format!("{row_path}.{key}"),
                        "unknown_field",
                        "field is not defined on this resource",
                    ));
                }
            }
            for field in &resource.fields {
                let path = format!("{row_path}.{}", field.name);
                match row.get(&field.name) {
                    None => {
                        if field.required {
                            issues.push(ValidationIssue::new(path, "required", "is required"));
                        }
                    }
                    Some(Value::Null) => {
                        if !field.nullable {
                            issues.push(ValidationIssue::new(path, "nullable", "must not be null"));
                        }
                    }
                    Some(value) => validate_seed_value(field, value, &path, issues),
                }
            }
            if let Some(key) = row.get(&resource.primary_key).and_then(scalar_key)
                && !primary_keys.insert(key)
            {
                issues.push(ValidationIssue::new(
                    format!("{row_path}.{}", resource.primary_key),
                    "duplicate_key",
                    "primary key value is not unique in seed",
                ));
            }
        }
    }
}

fn validate_seed_value(
    field: &Field,
    value: &Value,
    path: &str,
    issues: &mut Vec<ValidationIssue>,
) {
    let type_ok = match field.ty {
        FieldType::String | FieldType::Text | FieldType::Email | FieldType::Url => {
            value.is_string()
        }
        FieldType::Date | FieldType::Datetime | FieldType::Uuid => value.is_string(),
        FieldType::Integer => value.as_i64().is_some(),
        FieldType::Number => value.is_number(),
        FieldType::Boolean => value.is_boolean(),
        FieldType::Enum => match value.as_str() {
            Some(text) => {
                if field.enum_values.iter().any(|allowed| allowed == text) {
                    true
                } else {
                    issues.push(ValidationIssue::new(
                        path.to_owned(),
                        "enum",
                        format!("must be one of: {}", field.enum_values.join(", ")),
                    ));
                    false
                }
            }
            None => false,
        },
        FieldType::Json => true,
    };
    if !type_ok {
        issues.push(ValidationIssue::new(
            path.to_owned(),
            "type",
            format!("expected {}", field_type_name(field.ty)),
        ));
        return;
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = field.min
            && number < min
        {
            issues.push(ValidationIssue::new(
                path.to_owned(),
                "min",
                format!("must be >= {min}"),
            ));
        }
        if let Some(max) = field.max
            && number > max
        {
            issues.push(ValidationIssue::new(
                path.to_owned(),
                "max",
                format!("must be <= {max}"),
            ));
        }
    }
    if let Some(text) = value.as_str()
        && let Some(max_length) = field.max_length
        && text.chars().count() as u32 > max_length
    {
        issues.push(ValidationIssue::new(
            path.to_owned(),
            "max_length",
            format!("must be at most {max_length} characters"),
        ));
    }
}

fn validate_seed_references(
    blueprint: &ProjectBlueprint,
    resource_map: &BTreeMap<&str, &Resource>,
    issues: &mut Vec<ValidationIssue>,
) {
    let mut seed_keys: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for resource in &blueprint.resources {
        let keys = resource
            .seed
            .iter()
            .filter_map(|row| row.get(&resource.primary_key).and_then(scalar_key))
            .collect();
        seed_keys.entry(resource.name.as_str()).or_insert(keys);
    }

    for (index, resource) in blueprint.resources.iter().enumerate() {
        for field in &resource.fields {
            let Some(reference) = &field.references else {
                continue;
            };
            let Some(target) = resource_map.get(reference.resource.as_str()) else {
                continue;
            };
            if target.primary_key != reference.field {
                continue;
            }
            let Some(target_keys) = seed_keys.get(reference.resource.as_str()) else {
                continue;
            };
            for (row_index, row) in resource.seed.iter().enumerate() {
                let Some(value) = row.get(&field.name) else {
                    continue;
                };
                if value.is_null() {
                    continue;
                }
                let Some(key) = scalar_key(value) else {
                    continue;
                };
                if !target_keys.contains(&key) {
                    issues.push(ValidationIssue::new(
                        format!("resources[{index}].seed[{row_index}].{}", field.name),
                        "reference_not_found",
                        format!("no '{}' seed record with key {key}", reference.resource),
                    ));
                }
            }
        }
    }
}

fn validate_endpoints(
    blueprint: &ProjectBlueprint,
    resource_map: &BTreeMap<&str, &Resource>,
    issues: &mut Vec<ValidationIssue>,
) {
    if blueprint.endpoints.len() > MAX_ENDPOINTS {
        issues.push(ValidationIssue::new(
            "endpoints",
            "too_many",
            format!("at most {MAX_ENDPOINTS} endpoints are allowed"),
        ));
    }

    let mut endpoint_ids: BTreeSet<&str> = BTreeSet::new();
    let mut routes: BTreeSet<(HttpMethod, String)> = BTreeSet::new();

    for (index, endpoint) in blueprint.endpoints.iter().enumerate() {
        let base = format!("endpoints[{index}]");

        if !is_valid_endpoint_id(&endpoint.id) {
            issues.push(ValidationIssue::new(
                format!("{base}.id"),
                "invalid_id",
                "must be '<resource>.<action>' or 'custom.<slug>'",
            ));
        }
        if !endpoint_ids.insert(endpoint.id.as_str()) {
            issues.push(ValidationIssue::new(
                format!("{base}.id"),
                "duplicate_id",
                format!("endpoint '{}' is defined more than once", endpoint.id),
            ));
        }
        if !endpoint.path.starts_with('/') {
            issues.push(ValidationIssue::new(
                format!("{base}.path"),
                "invalid_path",
                "path must start with '/'",
            ));
        }
        if blueprint.auth.enabled
            && (endpoint.path == "/auth" || endpoint.path.starts_with("/auth/"))
        {
            issues.push(ValidationIssue::new(
                format!("{base}.path"),
                "reserved_path",
                "paths under /auth/ are reserved when auth is enabled",
            ));
        }
        if !routes.insert((endpoint.method, normalize_path(&endpoint.path))) {
            issues.push(ValidationIssue::new(
                format!("{base}.path"),
                "duplicate_route",
                "another endpoint already handles this method and path",
            ));
        }

        if endpoint.action == Action::Custom {
            if let Some(resource_name) = &endpoint.resource
                && !resource_map.contains_key(resource_name.as_str())
            {
                issues.push(ValidationIssue::new(
                    format!("{base}.resource"),
                    "unknown_resource",
                    format!("resource '{resource_name}' does not exist"),
                ));
            }
            if !endpoint.id.starts_with("custom.") {
                issues.push(ValidationIssue::new(
                    format!("{base}.id"),
                    "invalid_id",
                    "custom endpoints must use a 'custom.<slug>' id",
                ));
            }
            if let Some(custom) = &endpoint.custom_response
                && json_depth(custom) > MAX_JSON_DEPTH
            {
                issues.push(ValidationIssue::new(
                    format!("{base}.custom_response"),
                    "json_too_deep",
                    format!("custom_response exceeds JSON depth {MAX_JSON_DEPTH}"),
                ));
            }
            continue;
        }

        let Some(resource_name) = &endpoint.resource else {
            issues.push(ValidationIssue::new(
                format!("{base}.resource"),
                "missing_resource",
                "CRUD endpoints must name a resource",
            ));
            continue;
        };
        let Some(resource) = resource_map.get(resource_name.as_str()) else {
            issues.push(ValidationIssue::new(
                format!("{base}.resource"),
                "unknown_resource",
                format!("resource '{resource_name}' does not exist"),
            ));
            continue;
        };

        let expected_id = format!("{resource_name}.{}", endpoint.action.as_str());
        if endpoint.id != expected_id {
            issues.push(ValidationIssue::new(
                format!("{base}.id"),
                "invalid_id",
                format!("expected '{expected_id}'"),
            ));
        }
        if let Some(required_method) = endpoint.action.crud_method()
            && endpoint.method != required_method
        {
            issues.push(ValidationIssue::new(
                format!("{base}.method"),
                "method_mismatch",
                format!("{} requires {required_method}", endpoint.action.as_str()),
            ));
        }
        let expected_path = match endpoint.action {
            Action::List | Action::Create => format!("/{resource_name}"),
            _ => format!("/{resource_name}/{{{}}}", resource.primary_key),
        };
        if endpoint.path != expected_path {
            issues.push(ValidationIssue::new(
                format!("{base}.path"),
                "path_mismatch",
                format!("expected '{expected_path}'"),
            ));
        }
    }
}

fn validate_screens(blueprint: &ProjectBlueprint, issues: &mut Vec<ValidationIssue>) {
    if blueprint.screens.len() > MAX_SCREENS {
        issues.push(ValidationIssue::new(
            "screens",
            "too_many",
            format!("at most {MAX_SCREENS} screens are allowed"),
        ));
    }
    let endpoint_ids: BTreeSet<&str> = blueprint.endpoints.iter().map(|e| e.id.as_str()).collect();
    let mut screen_ids: BTreeSet<&str> = BTreeSet::new();

    for (index, screen) in blueprint.screens.iter().enumerate() {
        let base = format!("screens[{index}]");
        if screen.id.trim().is_empty() {
            issues.push(ValidationIssue::new(
                format!("{base}.id"),
                "required",
                "must not be empty",
            ));
        }
        if !screen_ids.insert(screen.id.as_str()) {
            issues.push(ValidationIssue::new(
                format!("{base}.id"),
                "duplicate_id",
                format!("screen '{}' is defined more than once", screen.id),
            ));
        }
        for (endpoint_index, endpoint_id) in screen.endpoint_ids.iter().enumerate() {
            if !endpoint_ids.contains(endpoint_id.as_str()) {
                issues.push(ValidationIssue::new(
                    format!("{base}.endpoint_ids[{endpoint_index}]"),
                    "unknown_endpoint",
                    format!("endpoint '{endpoint_id}' does not exist"),
                ));
            }
        }
    }
}

fn validate_size(blueprint: &ProjectBlueprint, issues: &mut Vec<ValidationIssue>) {
    match serde_json::to_vec(blueprint) {
        Ok(bytes) if bytes.len() > MAX_BLUEPRINT_BYTES => {
            issues.push(ValidationIssue::new(
                "",
                "blueprint_too_large",
                format!(
                    "serialized blueprint is {} bytes, limit is {MAX_BLUEPRINT_BYTES} bytes",
                    bytes.len()
                ),
            ));
        }
        Ok(_) => {}
        Err(error) => issues.push(ValidationIssue::new(
            "",
            "serialization_failed",
            error.to_string(),
        )),
    }
}

fn validate_source_ref(source_ref: &SourceRef, path: &str, issues: &mut Vec<ValidationIssue>) {
    if source_ref.line == Some(0) {
        issues.push(ValidationIssue::new(
            format!("{path}.line"),
            "invalid_line",
            "line numbers start at 1",
        ));
    }
}

/// Nesting depth of a JSON value; scalars are depth 1.
pub fn json_depth(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(json_depth).max().unwrap_or(0),
        Value::Object(map) => 1 + map.values().map(json_depth).max().unwrap_or(0),
        _ => 1,
    }
}

fn scalar_key(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn field_type_name(ty: FieldType) -> &'static str {
    match ty {
        FieldType::String => "string",
        FieldType::Text => "text",
        FieldType::Integer => "integer",
        FieldType::Number => "number",
        FieldType::Boolean => "boolean",
        FieldType::Datetime => "datetime",
        FieldType::Date => "date",
        FieldType::Uuid => "uuid",
        FieldType::Email => "email",
        FieldType::Url => "url",
        FieldType::Enum => "enum",
        FieldType::Json => "json",
    }
}

fn is_valid_resource_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    name.len() <= 48 && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_valid_field_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    name.len() <= 64 && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_valid_endpoint_id(id: &str) -> bool {
    let Some((resource_part, action_part)) = id.split_once('.') else {
        return false;
    };
    is_lower_identifier(resource_part, false) && is_lower_identifier(action_part, true)
}

fn is_lower_identifier(value: &str, allow_hyphen: bool) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => {}
        _ => return false,
    }
    chars.all(|c| {
        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || (allow_hyphen && c == '-')
    })
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

impl Resource {
    fn id_strategy_name(&self) -> &'static str {
        match self.id_strategy {
            IdStrategy::Increment => "increment",
            IdStrategy::Uuid => "uuid",
        }
    }
}
