//! OpenAPI 3.x JSON importer: component schemas become resources, operations become endpoints.

use std::collections::BTreeSet;

use core_types::{
    Action, Endpoint, Field, FieldType, HttpMethod, IdStrategy, ProjectBlueprint, Provenance,
    Resource, ResponseShape, Screen, SeedSource, SourceKind,
};
use serde_json::{Map, Value};

use super::{ImportError, humanize, pluralize, sanitize_resource_name, to_snake_case};

#[derive(Debug, Clone)]
pub struct OpenApiImport {
    pub blueprint: ProjectBlueprint,
    pub verified_items: usize,
    pub warnings: Vec<String>,
}

/// Parses an OpenAPI 3.x JSON document into a blueprint.
pub fn import_openapi(text: &str) -> Result<OpenApiImport, ImportError> {
    let document: Value = serde_json::from_str(text).map_err(|error| {
        ImportError::parse(format!("OpenAPI input must be JSON: {error}"), None)
    })?;
    let version = document
        .get("openapi")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !version.starts_with("3.") {
        return Err(ImportError::Unsupported(
            "only OpenAPI 3.x JSON documents are supported".to_owned(),
        ));
    }

    let mut warnings = Vec::new();
    let schemas = document
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if schemas.is_empty() {
        return Err(ImportError::Empty(
            "no components.schemas found in the OpenAPI document".to_owned(),
        ));
    }

    let mut resources: Vec<Resource> = Vec::new();
    let mut seen_resources: BTreeSet<String> = BTreeSet::new();
    for (schema_name, schema) in &schemas {
        if schema.get("type").and_then(Value::as_str) == Some("array")
            || schema.get("enum").is_some()
        {
            warnings.push(format!("skipped non-object schema `{schema_name}`"));
            continue;
        }
        let resource = build_resource(schema_name, schema);
        if seen_resources.insert(resource.name.clone()) {
            resources.push(resource);
        } else {
            warnings.push(format!("skipped duplicate schema `{schema_name}`"));
        }
    }
    if resources.is_empty() {
        return Err(ImportError::Empty(
            "no object schemas found in the OpenAPI document".to_owned(),
        ));
    }

    let mut endpoints: Vec<Endpoint> = Vec::new();
    let mut seen_routes: BTreeSet<(HttpMethod, String)> = BTreeSet::new();
    let mut auth_enabled = false;
    if let Some(paths) = document.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            let Some(item_object) = item.as_object() else {
                continue;
            };
            for (method_key, method) in [
                ("get", HttpMethod::Get),
                ("post", HttpMethod::Post),
                ("put", HttpMethod::Put),
                ("patch", HttpMethod::Patch),
                ("delete", HttpMethod::Delete),
            ] {
                let Some(operation) = item_object.get(method_key).and_then(Value::as_object) else {
                    continue;
                };
                let secured = operation
                    .get("security")
                    .and_then(Value::as_array)
                    .is_some_and(|requirements| !requirements.is_empty());
                if secured {
                    auth_enabled = true;
                }
                if let Some(endpoint) = build_endpoint(
                    &resources,
                    path,
                    method,
                    operation,
                    secured,
                    &mut seen_routes,
                    &mut warnings,
                ) {
                    endpoints.push(endpoint);
                }
            }
        }
    }

    let info = document.get("info").cloned().unwrap_or(Value::Null);
    let name = info
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("OpenAPI Import");
    let description = info
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let screens: Vec<Screen> = resources
        .iter()
        .filter_map(|resource| {
            let endpoint_ids: Vec<String> = endpoints
                .iter()
                .filter(|endpoint| endpoint.resource.as_deref() == Some(resource.name.as_str()))
                .map(|endpoint| endpoint.id.clone())
                .collect();
            if endpoint_ids.is_empty() {
                return None;
            }
            Some(Screen {
                id: format!("{}-screen", resource.name),
                name: resource.label.clone(),
                description: Some(format!("Manage {}", resource.label.to_ascii_lowercase())),
                endpoint_ids,
                provenance: Provenance::SchemaVerified,
            })
        })
        .collect();
    let verified_items = resources.len()
        + resources
            .iter()
            .map(|resource| resource.fields.len())
            .sum::<usize>()
        + endpoints.len()
        + screens.len();
    let blueprint = ProjectBlueprint {
        schema_version: core_types::SCHEMA_VERSION,
        name: name.chars().take(80).collect(),
        description: description.map(|text| text.chars().take(500).collect()),
        source: core_types::SourceInfo {
            kind: SourceKind::Openapi,
            label: "OpenAPI document".to_owned(),
            ai_model: None,
        },
        auth: core_types::AuthConfig {
            enabled: auth_enabled,
            token_ttl_secs: core_types::DEFAULT_TOKEN_TTL_SECS,
        },
        resources,
        endpoints,
        screens,
    };
    blueprint.validate()?;
    Ok(OpenApiImport {
        blueprint,
        verified_items,
        warnings,
    })
}

fn build_resource(schema_name: &str, schema: &Value) -> Resource {
    let snake = to_snake_case(schema_name);
    let resource_name = if snake.ends_with('s') {
        sanitize_resource_name(&snake)
    } else {
        sanitize_resource_name(&pluralize(&snake))
    };
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let required_names: BTreeSet<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let mut fields: Vec<Field> = Vec::new();
    for (property_name, property) in &properties {
        let field_name = sanitize_field_name(&to_snake_case(property_name));
        let (ty, enum_values, nullable) = property_type(property);
        let format = property.get("format").and_then(Value::as_str);
        let ty = match (ty, format) {
            (FieldType::String, Some("email")) => FieldType::Email,
            (FieldType::String, Some("uri" | "url")) => FieldType::Url,
            (FieldType::String, Some("uuid")) => FieldType::Uuid,
            (FieldType::String, Some("date")) => FieldType::Date,
            (FieldType::String, Some("date-time")) => FieldType::Datetime,
            (other, _) => other,
        };
        let read_only = property
            .get("readOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut description = property
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if description.is_none() {
            description = Some(format!(
                "Property `{property_name}` from schema `{schema_name}`"
            ));
        }
        fields.push(Field {
            name: field_name.clone(),
            ty,
            required: required_names.contains(property_name) && !read_only,
            nullable,
            read_only,
            unique: false,
            enum_values,
            min: property.get("minimum").and_then(Value::as_f64),
            max: property.get("maximum").and_then(Value::as_f64),
            max_length: property
                .get("maxLength")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok()),
            default: property.get("default").cloned(),
            references: None,
            description,
            provenance: Provenance::SchemaVerified,
            source_ref: None,
        });
    }

    // Primary key: a field named `id`, or a synthetic key.
    let pk_index = fields.iter().position(|field| field.name == "id");
    let mut id_strategy = IdStrategy::Increment;
    match pk_index {
        Some(index) => {
            let field = &mut fields[index];
            field.read_only = true;
            field.unique = true;
            field.required = true;
            field.nullable = false;
            if field.ty == FieldType::Uuid {
                id_strategy = IdStrategy::Uuid;
            } else {
                field.ty = FieldType::Integer;
                field.enum_values.clear();
                id_strategy = IdStrategy::Increment;
            }
        }
        None => {
            fields.insert(
                0,
                Field {
                    name: "id".to_owned(),
                    ty: FieldType::Integer,
                    required: true,
                    nullable: false,
                    read_only: true,
                    unique: true,
                    enum_values: Vec::new(),
                    min: None,
                    max: None,
                    max_length: None,
                    default: None,
                    references: None,
                    description: Some(format!("Synthetic primary key for `{schema_name}`")),
                    provenance: Provenance::SchemaVerified,
                    source_ref: None,
                },
            );
        }
    }

    let label = humanize(&resource_name);
    Resource {
        name: resource_name,
        label: label.clone(),
        description: Some(
            schema
                .get("description")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map_or_else(
                    || format!("Records described by the `{schema_name}` schema"),
                    str::to_owned,
                ),
        ),
        primary_key: "id".to_owned(),
        id_strategy,
        fields,
        seed: Vec::new(),
        seed_source: SeedSource::Deterministic,
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    }
}

fn property_type(property: &Value) -> (FieldType, Vec<String>, bool) {
    let mut nullable = property
        .get("nullable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let type_name: Option<String> = match property.get("type") {
        Some(Value::String(name)) => Some(name.clone()),
        Some(Value::Array(names)) => {
            if names.iter().any(|name| name == "null") {
                nullable = true;
            }
            names
                .iter()
                .filter_map(Value::as_str)
                .find(|name| *name != "null")
                .map(str::to_owned)
        }
        _ => None,
    };
    if let Some(values) = property.get("enum").and_then(Value::as_array) {
        let strings: Vec<String> = values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if !strings.is_empty() {
            return (FieldType::Enum, strings, nullable);
        }
    }
    let ty = match type_name.as_deref() {
        Some("integer") => FieldType::Integer,
        Some("number") => FieldType::Number,
        Some("boolean") => FieldType::Boolean,
        Some("string") => FieldType::String,
        _ => FieldType::Json,
    };
    (ty, Vec::new(), nullable)
}

fn sanitize_field_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
    {
        cleaned
    } else {
        format!("f_{cleaned}")
    }
}

fn build_endpoint(
    resources: &[Resource],
    path: &str,
    method: HttpMethod,
    operation: &Map<String, Value>,
    secured: bool,
    seen_routes: &mut BTreeSet<(HttpMethod, String)>,
    warnings: &mut Vec<String>,
) -> Option<Endpoint> {
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let summary = operation
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);

    let matched = resources.iter().find_map(|resource| {
        let index = segments
            .iter()
            .position(|segment| *segment == resource.name)?;
        Some((resource, index))
    });

    if let Some((resource, index)) = matched {
        let rest = &segments[index + 1..];
        let action = match (method, rest.len()) {
            (HttpMethod::Get, 0) => Some(Action::List),
            (HttpMethod::Post, 0) => Some(Action::Create),
            (HttpMethod::Get, 1) if rest[0].starts_with('{') => Some(Action::Get),
            (HttpMethod::Put, 1) if rest[0].starts_with('{') => Some(Action::Replace),
            (HttpMethod::Patch, 1) if rest[0].starts_with('{') => Some(Action::Update),
            (HttpMethod::Delete, 1) if rest[0].starts_with('{') => Some(Action::Delete),
            _ => None,
        };
        if let Some(action) = action {
            let endpoint_path = match action {
                Action::List | Action::Create => format!("/{}", resource.name),
                _ => format!("/{}/{{{}}}", resource.name, resource.primary_key),
            };
            if !seen_routes.insert((method, endpoint_path.clone())) {
                warnings.push(format!(
                    "skipped duplicate route {} {}",
                    method.as_str(),
                    endpoint_path
                ));
                return None;
            }
            return Some(Endpoint {
                id: format!("{}.{}", resource.name, action.as_str()),
                method,
                path: endpoint_path,
                resource: Some(resource.name.clone()),
                action,
                auth_required: secured,
                summary: summary.unwrap_or_else(|| default_summary(action, &resource.label)),
                response_shape: if action == Action::List {
                    ResponseShape::Envelope
                } else {
                    ResponseShape::Object
                },
                custom_response: None,
                provenance: Provenance::SchemaVerified,
                source_ref: None,
            });
        }
    }

    // Anything else becomes a custom endpoint.
    let normalized = if path.starts_with('/') {
        path.trim_end_matches('/').to_owned()
    } else {
        format!("/{}", path.trim_end_matches('/'))
    };
    let normalized = if normalized.is_empty() {
        "/".to_owned()
    } else {
        normalized
    };
    if !seen_routes.insert((method, normalized.clone())) {
        warnings.push(format!(
            "skipped duplicate route {} {}",
            method.as_str(),
            normalized
        ));
        return None;
    }
    let base_slug = operation
        .get("operationId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}_{}", method.as_str().to_lowercase(), normalized));
    let mut slug = sanitize_custom_slug(&base_slug);
    let mut suffix = 2;
    while seen_routes.contains(&(method, format!("custom.{slug}"))) {
        slug = format!("{}_{suffix}", sanitize_custom_slug(&base_slug));
        suffix += 1;
    }
    Some(Endpoint {
        id: format!("custom.{slug}"),
        method,
        path: normalized,
        resource: None,
        action: Action::Custom,
        auth_required: secured,
        summary: summary.unwrap_or_else(|| format!("{} {}", method.as_str(), path)),
        response_shape: ResponseShape::Object,
        custom_response: None,
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    })
}

fn default_summary(action: Action, label: &str) -> String {
    match action {
        Action::List => format!("List {label}"),
        Action::Get => format!("Get one record from {label}"),
        Action::Create => format!("Create a record in {label}"),
        Action::Replace => format!("Replace a record in {label}"),
        Action::Update => format!("Update a record in {label}"),
        Action::Delete => format!("Delete a record from {label}"),
        Action::Custom => format!("Custom endpoint on {label}"),
    }
}

fn sanitize_custom_slug(input: &str) -> String {
    let mut out: String = to_snake_case(input)
        .chars()
        .map(|ch| {
            if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let trimmed = out.trim_matches('_').to_owned();
    let bounded: String = trimmed.chars().take(40).collect();
    if bounded.is_empty() || bounded.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("op_{bounded}")
    } else {
        bounded
    }
}
