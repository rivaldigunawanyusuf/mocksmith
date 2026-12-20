//! Pure exporters: OpenAPI 3.1 (JSON and YAML), PostgreSQL DDL, Prisma, and TypeScript.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::blueprint::{
    Action, Endpoint, Field, FieldType, HttpMethod, IdStrategy, ProjectBlueprint, Resource,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    OpenapiJson,
    OpenapiYaml,
    Sql,
    Prisma,
    TypeScript,
}

impl ExportFormat {
    /// Accepts the short slugs and the file-style names used by the API contract.
    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "openapi-json" | "openapi.json" => Some(Self::OpenapiJson),
            "openapi-yaml" | "openapi.yaml" => Some(Self::OpenapiYaml),
            "sql" | "schema.sql" => Some(Self::Sql),
            "prisma" | "schema.prisma" => Some(Self::Prisma),
            "typescript" | "types.ts" => Some(Self::TypeScript),
            _ => None,
        }
    }

    pub const fn filename(self) -> &'static str {
        match self {
            Self::OpenapiJson => "openapi.json",
            Self::OpenapiYaml => "openapi.yaml",
            Self::Sql => "schema.sql",
            Self::Prisma => "schema.prisma",
            Self::TypeScript => "types.ts",
        }
    }

    pub const fn content_type(self) -> &'static str {
        match self {
            Self::OpenapiJson => "application/json",
            Self::OpenapiYaml => "application/yaml",
            Self::Sql => "application/sql",
            Self::Prisma => "text/plain; charset=utf-8",
            Self::TypeScript => "text/plain; charset=utf-8",
        }
    }

    pub fn render(self, blueprint: &ProjectBlueprint) -> String {
        match self {
            Self::OpenapiJson => {
                serde_json::to_string_pretty(&openapi_json(blueprint)).unwrap_or_default()
            }
            Self::OpenapiYaml => openapi_yaml(blueprint),
            Self::Sql => postgres_ddl(blueprint),
            Self::Prisma => prisma_schema(blueprint),
            Self::TypeScript => typescript(blueprint),
        }
    }
}

// ---------------------------------------------------------------------------
// OpenAPI 3.1
// ---------------------------------------------------------------------------

pub fn openapi_json(blueprint: &ProjectBlueprint) -> Value {
    let mut schemas = Map::new();
    for resource in &blueprint.resources {
        schemas.insert(pascal_case(&resource.name), resource_schema(resource));
        schemas.insert(
            format!("{}Create", pascal_case(&resource.name)),
            writable_schema(resource, true),
        );
        schemas.insert(
            format!("{}Update", pascal_case(&resource.name)),
            writable_schema(resource, false),
        );
    }
    schemas.insert("ListMeta".to_owned(), list_meta_schema());
    schemas.insert("ListEnvelope".to_owned(), list_envelope_schema());
    schemas.insert("Problem".to_owned(), problem_schema());

    let mut paths: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for endpoint in &blueprint.endpoints {
        let operation = operation_object(blueprint, endpoint);
        paths
            .entry(endpoint.path.clone())
            .or_default()
            .insert(endpoint.method.as_str().to_ascii_lowercase(), operation);
    }
    let paths_object: Map<String, Value> = paths
        .into_iter()
        .map(|(path, methods)| (path, Value::Object(methods)))
        .collect();

    let mut components = Map::new();
    components.insert("schemas".to_owned(), Value::Object(schemas));
    if blueprint.auth.enabled {
        components.insert(
            "securitySchemes".to_owned(),
            json!({
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "bearerFormat": "JWT",
                    "description": "Token issued by /auth/register or /auth/login"
                }
            }),
        );
    }

    let mut info = Map::new();
    info.insert("title".to_owned(), Value::String(blueprint.name.clone()));
    info.insert("version".to_owned(), Value::String("1.0.0".to_owned()));
    if let Some(description) = &blueprint.description {
        info.insert("description".to_owned(), Value::String(description.clone()));
    }

    let mut root = Map::new();
    root.insert("openapi".to_owned(), Value::String("3.1.0".to_owned()));
    root.insert("info".to_owned(), Value::Object(info));
    root.insert(
        "servers".to_owned(),
        json!([{ "url": "/", "description": "Mock base URL" }]),
    );
    root.insert("paths".to_owned(), Value::Object(paths_object));
    root.insert("components".to_owned(), Value::Object(components));
    Value::Object(root)
}

fn resource_schema(resource: &Resource) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in &resource.fields {
        properties.insert(field.name.clone(), field_schema(field, true));
        if field.required {
            required.push(Value::String(field.name.clone()));
        }
    }
    let mut schema = Map::new();
    schema.insert("type".to_owned(), Value::String("object".to_owned()));
    schema.insert("properties".to_owned(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".to_owned(), Value::Array(required));
    }
    schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    Value::Object(schema)
}

fn writable_schema(resource: &Resource, require_required: bool) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in resource.fields.iter().filter(|field| !field.read_only) {
        properties.insert(field.name.clone(), field_schema(field, true));
        if require_required && field.required {
            required.push(Value::String(field.name.clone()));
        }
    }
    let mut schema = Map::new();
    schema.insert("type".to_owned(), Value::String("object".to_owned()));
    schema.insert("properties".to_owned(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".to_owned(), Value::Array(required));
    }
    schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    Value::Object(schema)
}

fn field_schema(field: &Field, include_read_only: bool) -> Value {
    let mut schema = Map::new();
    let base_type: Value = match field.ty {
        FieldType::String | FieldType::Text => json!("string"),
        FieldType::Email => json!("string"),
        FieldType::Url => json!("string"),
        FieldType::Uuid => json!("string"),
        FieldType::Date => json!("string"),
        FieldType::Datetime => json!("string"),
        FieldType::Integer => json!("integer"),
        FieldType::Number => json!("number"),
        FieldType::Boolean => json!("boolean"),
        FieldType::Enum => json!("string"),
        FieldType::Json => Value::Object(Map::new()),
    };
    if field.nullable {
        match &base_type {
            Value::String(name) => {
                schema.insert("type".to_owned(), json!([name, "null"]));
            }
            _ if field.ty == FieldType::Json => {
                schema.insert(
                    "type".to_owned(),
                    json!(["object", "array", "string", "number", "boolean", "null"]),
                );
            }
            other => {
                schema.insert("type".to_owned(), other.clone());
            }
        }
    } else {
        schema.insert("type".to_owned(), base_type.clone());
    }
    match field.ty {
        FieldType::Email => {
            schema.insert("format".to_owned(), json!("email"));
        }
        FieldType::Url => {
            schema.insert("format".to_owned(), json!("uri"));
        }
        FieldType::Uuid => {
            schema.insert("format".to_owned(), json!("uuid"));
        }
        FieldType::Date => {
            schema.insert("format".to_owned(), json!("date"));
        }
        FieldType::Datetime => {
            schema.insert("format".to_owned(), json!("date-time"));
        }
        FieldType::Enum => {
            schema.insert("enum".to_owned(), json!(field.enum_values));
        }
        _ => {}
    }
    if let Some(max_length) = field.max_length {
        schema.insert("maxLength".to_owned(), json!(max_length));
    }
    if let Some(min) = field.min {
        schema.insert("minimum".to_owned(), json!(min));
    }
    if let Some(max) = field.max {
        schema.insert("maximum".to_owned(), json!(max));
    }
    if let Some(default) = &field.default {
        schema.insert("default".to_owned(), default.clone());
    }
    if include_read_only && field.read_only {
        schema.insert("readOnly".to_owned(), json!(true));
    }
    if let Some(description) = &field.description {
        schema.insert("description".to_owned(), Value::String(description.clone()));
    }
    Value::Object(schema)
}

fn list_meta_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "page": { "type": "integer", "minimum": 1 },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
            "total": { "type": "integer", "minimum": 0 },
            "total_pages": { "type": "integer", "minimum": 0 }
        },
        "required": ["page", "limit", "total", "total_pages"]
    })
}

fn list_envelope_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "data": { "type": "array", "items": {} },
            "meta": { "$ref": "#/components/schemas/ListMeta" }
        },
        "required": ["data", "meta"]
    })
}

fn problem_schema() -> Value {
    json!({
        "type": "object",
        "description": "RFC 9457 problem details with Mocksmith extensions",
        "properties": {
            "type": { "type": "string" },
            "title": { "type": "string" },
            "status": { "type": "integer" },
            "code": { "type": "string" },
            "detail": { "type": "string" },
            "errors": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "field": { "type": "string" },
                        "code": { "type": "string" },
                        "message": { "type": "string" }
                    },
                    "required": ["field", "code", "message"]
                }
            },
            "hint": { "type": "string" },
            "chaos": { "type": "boolean" }
        },
        "required": ["type", "title", "status", "code", "detail"]
    })
}

fn operation_object(blueprint: &ProjectBlueprint, endpoint: &Endpoint) -> Value {
    let resource = endpoint
        .resource
        .as_deref()
        .and_then(|name| blueprint.resource(name));
    let resource_ref: Value = match resource {
        Some(resource) => {
            json!({ "$ref": format!("#/components/schemas/{}", pascal_case(&resource.name)) })
        }
        None => json!({}),
    };

    let mut operation = Map::new();
    operation.insert("operationId".to_owned(), Value::String(endpoint.id.clone()));
    let summary = if endpoint.summary.trim().is_empty() {
        endpoint.id.clone()
    } else {
        endpoint.summary.clone()
    };
    operation.insert("summary".to_owned(), Value::String(summary));
    operation.insert(
        "tags".to_owned(),
        json!([endpoint
            .resource
            .clone()
            .unwrap_or_else(|| "custom".to_owned())]),
    );

    let mut parameters: Vec<Value> = Vec::new();
    for param in path_params(&endpoint.path) {
        let schema = if let (Some(resource), Some(field)) = (
            resource,
            resource.and_then(|resource| resource.primary_key_field()),
        ) && param == resource.primary_key
        {
            field_schema(field, false)
        } else {
            json!({ "type": "string" })
        };
        parameters.push(json!({
            "name": param,
            "in": "path",
            "required": true,
            "schema": schema
        }));
    }
    if endpoint.action == Action::List {
        parameters.extend(list_query_parameters());
    }
    if !parameters.is_empty() {
        operation.insert("parameters".to_owned(), Value::Array(parameters));
    }

    if blueprint.auth.enabled {
        if endpoint.auth_required {
            operation.insert("security".to_owned(), json!([{ "bearerAuth": [] }]));
        } else {
            operation.insert("security".to_owned(), json!([]));
        }
    }

    if let Some(resource) = resource {
        let resource_name = pascal_case(&resource.name);
        match endpoint.action {
            Action::Create => {
                operation.insert(
                    "requestBody".to_owned(),
                    json!({
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": format!("#/components/schemas/{resource_name}Create") }
                            }
                        }
                    }),
                );
            }
            Action::Replace => {
                operation.insert(
                    "requestBody".to_owned(),
                    json!({
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": format!("#/components/schemas/{resource_name}Create") }
                            }
                        }
                    }),
                );
            }
            Action::Update => {
                operation.insert(
                    "requestBody".to_owned(),
                    json!({
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": format!("#/components/schemas/{resource_name}Update") }
                            }
                        }
                    }),
                );
            }
            _ => {}
        }
    }

    let problem_ref = json!({
        "description": "Problem details",
        "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } }
    });
    let mut responses = Map::new();
    match endpoint.action {
        Action::List => {
            let schema = match endpoint.response_shape {
                crate::blueprint::ResponseShape::BareArray => json!({
                    "type": "array",
                    "items": resource_ref.clone()
                }),
                _ => json!({
                    "type": "object",
                    "properties": {
                        "data": {
                            "type": "array",
                            "items": resource_ref.clone()
                        },
                        "meta": { "$ref": "#/components/schemas/ListMeta" }
                    },
                    "required": ["data", "meta"]
                }),
            };
            responses.insert(
                "200".to_owned(),
                json!({
                    "description": "List of records",
                    "headers": {
                        "X-Total-Count": { "schema": { "type": "integer" }, "description": "Total rows after filters" }
                    },
                    "content": { "application/json": { "schema": schema } }
                }),
            );
            responses.insert("422".to_owned(), problem_ref.clone());
        }
        Action::Get => {
            responses.insert(
                "200".to_owned(),
                json!({
                    "description": "Record",
                    "content": { "application/json": { "schema": resource_ref.clone() } }
                }),
            );
            responses.insert("404".to_owned(), problem_ref.clone());
        }
        Action::Create => {
            responses.insert(
                "201".to_owned(),
                json!({
                    "description": "Created record",
                    "headers": {
                        "Location": { "schema": { "type": "string" }, "description": "URL of the created record" }
                    },
                    "content": { "application/json": { "schema": resource_ref.clone() } }
                }),
            );
            responses.insert("422".to_owned(), problem_ref.clone());
            responses.insert("409".to_owned(), problem_ref.clone());
        }
        Action::Replace | Action::Update => {
            responses.insert(
                "200".to_owned(),
                json!({
                    "description": "Updated record",
                    "content": { "application/json": { "schema": resource_ref.clone() } }
                }),
            );
            responses.insert("404".to_owned(), problem_ref.clone());
            responses.insert("422".to_owned(), problem_ref.clone());
            responses.insert("409".to_owned(), problem_ref.clone());
        }
        Action::Delete => {
            responses.insert("204".to_owned(), json!({ "description": "Deleted" }));
            responses.insert("404".to_owned(), problem_ref.clone());
            responses.insert("409".to_owned(), problem_ref.clone());
        }
        Action::Custom => {
            let schema = endpoint
                .custom_response
                .as_ref()
                .map(schema_from_value)
                .unwrap_or_else(|| json!({ "type": "object" }));
            responses.insert(
                "200".to_owned(),
                json!({
                    "description": "Custom response",
                    "content": { "application/json": { "schema": schema } }
                }),
            );
        }
    }
    if blueprint.auth.enabled && (endpoint.auth_required || endpoint.action != Action::Custom) {
        responses.insert("401".to_owned(), problem_ref);
    }
    operation.insert("responses".to_owned(), Value::Object(responses));
    Value::Object(operation)
}

fn list_query_parameters() -> Vec<Value> {
    vec![
        json!({ "name": "page", "in": "query", "required": false, "schema": { "type": "integer", "minimum": 1, "default": 1 } }),
        json!({ "name": "limit", "in": "query", "required": false, "schema": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 } }),
        json!({ "name": "search", "in": "query", "required": false, "schema": { "type": "string" } }),
        json!({ "name": "sort", "in": "query", "required": false, "schema": { "type": "string" }, "description": "Comma separated fields, prefix with - for descending" }),
    ]
}

fn path_params(path: &str) -> Vec<String> {
    path.split('/')
        .filter_map(|segment| {
            segment
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
                .map(str::to_owned)
        })
        .collect()
}

fn schema_from_value(value: &Value) -> Value {
    match value {
        Value::Null => json!({ "type": "null" }),
        Value::Bool(_) => json!({ "type": "boolean" }),
        Value::Number(number) if number.is_i64() || number.is_u64() => json!({ "type": "integer" }),
        Value::Number(_) => json!({ "type": "number" }),
        Value::String(_) => json!({ "type": "string" }),
        Value::Array(items) => json!({
            "type": "array",
            "items": items.first().map(schema_from_value).unwrap_or_else(|| json!({}))
        }),
        Value::Object(map) => {
            let mut properties = Map::new();
            for (key, inner) in map {
                properties.insert(key.clone(), schema_from_value(inner));
            }
            json!({ "type": "object", "properties": properties })
        }
    }
}

pub fn openapi_yaml(blueprint: &ProjectBlueprint) -> String {
    let value = openapi_json(blueprint);
    to_yaml(&value)
}

/// Deterministic block-style YAML serializer for JSON values.
pub fn to_yaml(value: &Value) -> String {
    let mut out = String::new();
    write_yaml(value, 0, &mut out, true);
    out
}

fn write_yaml(value: &Value, indent: usize, out: &mut String, root: bool) {
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                if root {
                    out.push_str("{}\n");
                }
                return;
            }
            for (key, inner) in map {
                push_indent(out, indent);
                out.push_str(&yaml_key(key));
                out.push(':');
                write_yaml_child(inner, indent, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                push_indent(out, indent);
                out.push_str("- ");
                match item {
                    Value::Object(map) if map.is_empty() => out.push_str("{}\n"),
                    Value::Array(items) if items.is_empty() => out.push_str("[]\n"),
                    Value::Object(map) => {
                        for (index, (key, inner)) in map.iter().enumerate() {
                            if index > 0 {
                                push_indent(out, indent + 2);
                            }
                            out.push_str(&yaml_key(key));
                            out.push(':');
                            write_yaml_child(inner, indent + 2, out);
                        }
                    }
                    Value::Array(_) => {
                        out.push('\n');
                        write_yaml(item, indent + 2, out, false);
                    }
                    scalar => {
                        out.push_str(&yaml_scalar(scalar));
                        out.push('\n');
                    }
                }
            }
        }
        scalar => {
            push_indent(out, indent);
            out.push_str(&yaml_scalar(scalar));
            out.push('\n');
        }
    }
}

fn write_yaml_child(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Object(map) if map.is_empty() => out.push_str(" {}\n"),
        Value::Array(items) if items.is_empty() => out.push_str(" []\n"),
        Value::Object(_) | Value::Array(_) => {
            out.push('\n');
            write_yaml(value, indent + 2, out, false);
        }
        scalar => {
            out.push(' ');
            out.push_str(&yaml_scalar(scalar));
            out.push('\n');
        }
    }
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn yaml_key(key: &str) -> String {
    if needs_quoting(key) {
        serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""))
    } else {
        key.to_owned()
    }
}

fn yaml_scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => {
            if needs_quoting(text) {
                serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))
            } else {
                text.clone()
            }
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn needs_quoting(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
    ) {
        return true;
    }
    if text.parse::<f64>().is_ok() {
        return true;
    }
    if text.starts_with('-') && text.len() > 1 && text[1..].starts_with(' ') {
        return true;
    }
    if text.starts_with([
        '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@',
        '`', ' ',
    ]) || text.ends_with(' ')
    {
        return true;
    }
    text.chars().any(|c| {
        matches!(
            c,
            ':' | '#'
                | '\n'
                | '\r'
                | '\t'
                | '{'
                | '}'
                | '['
                | ']'
                | ','
                | '&'
                | '*'
                | '!'
                | '|'
                | '>'
                | '\''
                | '"'
                | '%'
                | '@'
                | '`'
        )
    })
}

// ---------------------------------------------------------------------------
// PostgreSQL DDL
// ---------------------------------------------------------------------------

pub fn postgres_ddl(blueprint: &ProjectBlueprint) -> String {
    let ordered = dependency_order(blueprint);
    let mut out = String::new();
    for (index, resource) in ordered.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&format!("CREATE TABLE {} (\n", resource.name));
        let mut lines: Vec<String> = Vec::new();
        for field in &resource.fields {
            let mut line = format!("    {} {}", field.name, sql_type(resource, field));
            if field.name == resource.primary_key {
                line.push_str(" PRIMARY KEY");
            } else {
                if field.required && !field.nullable {
                    line.push_str(" NOT NULL");
                }
                if field.unique {
                    line.push_str(" UNIQUE");
                }
                if let Some(default) = &field.default {
                    line.push_str(&format!(" DEFAULT {}", sql_literal(default)));
                }
                if let Some(reference) = &field.references {
                    line.push_str(&format!(
                        " REFERENCES {}({})",
                        reference.resource, reference.field
                    ));
                    if field.nullable {
                        line.push_str(" ON DELETE SET NULL");
                    }
                }
                if let Some(min) = field.min {
                    line.push_str(&format!(" CHECK ({} >= {})", field.name, sql_number(min)));
                }
                if let Some(max) = field.max {
                    line.push_str(&format!(" CHECK ({} <= {})", field.name, sql_number(max)));
                }
                if field.ty == FieldType::Enum && !field.enum_values.is_empty() {
                    let allowed: Vec<String> = field
                        .enum_values
                        .iter()
                        .map(|value| sql_string(value))
                        .collect();
                    line.push_str(&format!(
                        " CHECK ({} IN ({}))",
                        field.name,
                        allowed.join(", ")
                    ));
                }
            }
            lines.push(line);
        }
        out.push_str(&lines.join(",\n"));
        out.push_str("\n);\n");
    }
    out
}

fn sql_type(resource: &Resource, field: &Field) -> String {
    if field.name == resource.primary_key {
        return match resource.id_strategy {
            IdStrategy::Increment => "INTEGER GENERATED BY DEFAULT AS IDENTITY".to_owned(),
            IdStrategy::Uuid => "UUID DEFAULT gen_random_uuid()".to_owned(),
        };
    }
    match field.ty {
        FieldType::Integer => "INTEGER".to_owned(),
        FieldType::Number => "DOUBLE PRECISION".to_owned(),
        FieldType::Boolean => "BOOLEAN".to_owned(),
        FieldType::String => match field.max_length {
            Some(max) => format!("VARCHAR({max})"),
            None => "VARCHAR(255)".to_owned(),
        },
        FieldType::Text => "TEXT".to_owned(),
        FieldType::Email => "VARCHAR(320)".to_owned(),
        FieldType::Url => "TEXT".to_owned(),
        FieldType::Uuid => "UUID".to_owned(),
        FieldType::Date => "DATE".to_owned(),
        FieldType::Datetime => "TIMESTAMPTZ".to_owned(),
        FieldType::Enum => "TEXT".to_owned(),
        FieldType::Json => "JSONB".to_owned(),
    }
}

fn sql_literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::Bool(flag) => if *flag { "TRUE" } else { "FALSE" }.to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => sql_string(text),
        other => sql_string(&other.to_string()),
    }
}

fn sql_string(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn sql_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

/// Orders resources so referenced tables come before referencing tables.
fn dependency_order(blueprint: &ProjectBlueprint) -> Vec<&Resource> {
    let names: BTreeSet<&str> = blueprint
        .resources
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut ordered: Vec<&Resource> = Vec::new();
    fn visit<'a>(
        resource: &'a Resource,
        blueprint: &'a ProjectBlueprint,
        names: &BTreeSet<&str>,
        visited: &mut BTreeSet<&'a str>,
        ordered: &mut Vec<&'a Resource>,
    ) {
        if visited.contains(resource.name.as_str()) {
            return;
        }
        visited.insert(resource.name.as_str());
        for field in &resource.fields {
            if let Some(reference) = &field.references
                && reference.resource != resource.name
                && names.contains(reference.resource.as_str())
                && let Some(target) = blueprint.resource(&reference.resource)
            {
                visit(target, blueprint, names, visited, ordered);
            }
        }
        ordered.push(resource);
    }
    for resource in &blueprint.resources {
        visit(resource, blueprint, &names, &mut visited, &mut ordered);
    }
    ordered
}

// ---------------------------------------------------------------------------
// Prisma
// ---------------------------------------------------------------------------

pub fn prisma_schema(blueprint: &ProjectBlueprint) -> String {
    let mut enums = String::new();
    let mut models = String::new();

    for resource in &blueprint.resources {
        let resource_pascal = pascal_case(&resource.name);
        for field in &resource.fields {
            if field.ty == FieldType::Enum && !field.enum_values.is_empty() {
                enums.push_str(&format!("enum {} {{\n", prisma_enum_name(resource, field)));
                for value in &field.enum_values {
                    enums.push_str(&format!("  {}\n", prisma_ident(value)));
                }
                enums.push_str("}\n\n");
            }
        }
        models.push_str(&format!("model {resource_pascal} {{\n"));
        for field in &resource.fields {
            for line in prisma_field_lines(blueprint, resource, field) {
                models.push_str(&format!("  {line}\n"));
            }
        }
        // Inverse relation lists for resources that reference this one.
        for source in &blueprint.resources {
            for field in &source.fields {
                if let Some(reference) = &field.references
                    && reference.resource == resource.name
                {
                    let inverse_name = camel_case(&format!("{}_{}", source.name, field.name));
                    models.push_str(&format!(
                        "  {} {}[] @relation(\"{}\")",
                        inverse_name,
                        pascal_case(&source.name),
                        field.name
                    ));
                    models.push('\n');
                }
            }
        }
        models.push_str(&format!("\n  @@map(\"{}\")\n}}\n\n", resource.name));
    }

    let mut out = String::new();
    out.push_str("generator client {\n  provider = \"prisma-client-js\"\n}\n\n");
    out.push_str(
        "datasource db {\n  provider = \"postgresql\"\n  url      = env(\"DATABASE_URL\")\n}\n\n",
    );
    out.push_str(&enums);
    out.push_str(models.trim_end());
    out.push('\n');
    out
}

fn prisma_field_lines(
    blueprint: &ProjectBlueprint,
    resource: &Resource,
    field: &Field,
) -> Vec<String> {
    let is_pk = field.name == resource.primary_key;
    let base_type = match field.ty {
        FieldType::Integer => "Int".to_owned(),
        FieldType::Number => "Float".to_owned(),
        FieldType::Boolean => "Boolean".to_owned(),
        FieldType::Date | FieldType::Datetime => "DateTime".to_owned(),
        FieldType::Uuid => "String".to_owned(),
        FieldType::Enum => prisma_enum_name(resource, field),
        FieldType::Json => "Json".to_owned(),
        FieldType::String | FieldType::Text | FieldType::Email | FieldType::Url => {
            "String".to_owned()
        }
    };

    let mut attrs: Vec<String> = Vec::new();
    let optional = !is_pk && !field.required;

    if is_pk {
        if resource.id_strategy == IdStrategy::Increment {
            attrs.push("@id".to_owned());
            attrs.push("@default(autoincrement())".to_owned());
        } else {
            attrs.push("@id".to_owned());
            attrs.push("@default(uuid())".to_owned());
            attrs.push("@db.Uuid".to_owned());
        }
    } else {
        if field.unique {
            attrs.push("@unique".to_owned());
        }
        if let Some(default) = &field.default {
            attrs.push(prisma_default(default));
        }
    }
    if field.ty == FieldType::Date {
        attrs.push("@db.Date".to_owned());
    }
    if field.ty == FieldType::Uuid && !is_pk {
        attrs.push("@db.Uuid".to_owned());
    }
    if let Some(max) = field.max_length {
        attrs.push(format!("@db.VarChar({max})"));
    }
    if camel_case(&field.name) != field.name {
        attrs.push(format!("@map(\"{}\")", field.name));
    }

    let mut lines = Vec::new();
    let mut scalar = format!(
        "{} {}{}",
        camel_case(&field.name),
        base_type,
        if optional { "?" } else { "" }
    );
    if !attrs.is_empty() {
        scalar.push(' ');
        scalar.push_str(&attrs.join(" "));
    }
    lines.push(scalar);

    if let Some(reference) = &field.references {
        let target_name = blueprint
            .resource(&reference.resource)
            .map(|target| pascal_case(&target.name))
            .unwrap_or_else(|| pascal_case(&reference.resource));
        let relation_name = field
            .name
            .strip_suffix("_id")
            .map_or_else(|| format!("{}_ref", camel_case(&field.name)), camel_case);
        let mut relation = format!(
            "{} {}{} @relation(\"{}\", fields: [{}], references: [{}])",
            relation_name,
            target_name,
            if optional { "?" } else { "" },
            field.name,
            camel_case(&field.name),
            camel_case(&reference.field)
        );
        relation.push_str("");
        lines.push(relation);
    }
    lines
}

fn prisma_default(value: &Value) -> String {
    match value {
        Value::Null => "@default(dbgenerated(\"NULL\"))".to_owned(),
        Value::Bool(flag) => format!("@default({flag})"),
        Value::Number(number) => format!("@default({number})"),
        Value::String(text) => format!(
            "@default(\"{}\")",
            text.replace('\\', "\\\\").replace('"', "\\\"")
        ),
        other => format!("@default(\"{}\")", other.to_string().replace('"', "\\\"")),
    }
}

fn prisma_enum_name(resource: &Resource, field: &Field) -> String {
    format!(
        "{}{}",
        pascal_case(&resource.name),
        pascal_case(&field.name)
    )
}

fn prisma_ident(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("v_{cleaned}")
    } else if cleaned.is_empty() {
        "empty".to_owned()
    } else {
        cleaned
    }
}

// ---------------------------------------------------------------------------
// TypeScript
// ---------------------------------------------------------------------------

pub fn typescript(blueprint: &ProjectBlueprint) -> String {
    let mut out = String::new();
    out.push_str("// Generated by Mocksmith. Do not edit by hand.\n\n");

    for resource in &blueprint.resources {
        let name = pascal_case(&resource.name);
        out.push_str(&format!("export interface {name} {{\n"));
        for field in &resource.fields {
            out.push_str(&format!("  {}\n", ts_field_line(field, false)));
        }
        out.push_str("}\n\n");

        out.push_str(&format!("export interface {name}Create {{\n"));
        for field in resource.fields.iter().filter(|field| !field.read_only) {
            out.push_str(&format!("  {}\n", ts_field_line(field, true)));
        }
        out.push_str("}\n\n");

        out.push_str(&format!("export interface {name}Update {{\n"));
        for field in resource.fields.iter().filter(|field| !field.read_only) {
            out.push_str(&format!("  {}?: {};\n", field.name, ts_type(field)));
        }
        out.push_str("}\n\n");
    }

    out.push_str(
        "export interface ListResponse<T> {\n  data: T[];\n  meta: {\n    page: number;\n    limit: number;\n    total: number;\n    total_pages: number;\n  };\n}\n\n",
    );
    out.push_str(
        "export interface Problem {\n  type: string;\n  title: string;\n  status: number;\n  code: string;\n  detail: string;\n  errors?: { field: string; code: string; message: string }[];\n  hint?: string;\n  chaos?: boolean;\n}\n\n",
    );
    out.push_str(
        "export interface ListQuery {\n  page?: number;\n  limit?: number;\n  search?: string;\n  sort?: string;\n  [filter: string]: string | number | boolean | undefined;\n}\n\n",
    );

    out.push_str("export interface ApiClient {\n");
    for endpoint in &blueprint.endpoints {
        out.push_str(&format!("  {}\n", ts_client_method(blueprint, endpoint)));
    }
    out.push_str("}\n");
    out
}

fn ts_field_line(field: &Field, for_create: bool) -> String {
    let optional = if for_create && !field.required {
        "?"
    } else {
        ""
    };
    format!("{}{}: {};", field.name, optional, ts_type(field))
}

fn ts_type(field: &Field) -> String {
    let base = match field.ty {
        FieldType::Integer | FieldType::Number => "number".to_owned(),
        FieldType::Boolean => "boolean".to_owned(),
        FieldType::Enum => {
            if field.enum_values.is_empty() {
                "string".to_owned()
            } else {
                field
                    .enum_values
                    .iter()
                    .map(|value| {
                        serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
                    })
                    .collect::<Vec<_>>()
                    .join(" | ")
            }
        }
        FieldType::Json => "unknown".to_owned(),
        _ => "string".to_owned(),
    };
    if field.nullable {
        format!("{base} | null")
    } else {
        base
    }
}

fn ts_client_method(blueprint: &ProjectBlueprint, endpoint: &Endpoint) -> String {
    let method_name = camel_case(&endpoint.id.replace('.', "_"));
    let resource = endpoint
        .resource
        .as_deref()
        .and_then(|name| blueprint.resource(name));
    let Some(resource) = resource else {
        return format!("{method_name}(): Promise<unknown>;");
    };
    let name = pascal_case(&resource.name);
    let pk_type = resource
        .primary_key_field()
        .map(ts_type)
        .unwrap_or_else(|| "string".to_owned());
    match endpoint.action {
        Action::List => {
            if endpoint.response_shape == crate::blueprint::ResponseShape::BareArray {
                format!("{method_name}(query?: ListQuery): Promise<{name}[]>;")
            } else {
                format!("{method_name}(query?: ListQuery): Promise<ListResponse<{name}>>;")
            }
        }
        Action::Get => format!("{method_name}(id: {pk_type}): Promise<{name}>;"),
        Action::Create => format!("{method_name}(body: {name}Create): Promise<{name}>;"),
        Action::Replace => {
            format!("{method_name}(id: {pk_type}, body: {name}Create): Promise<{name}>;")
        }
        Action::Update => {
            format!("{method_name}(id: {pk_type}, body: {name}Update): Promise<{name}>;")
        }
        Action::Delete => format!("{method_name}(id: {pk_type}): Promise<void>;"),
        Action::Custom => format!("{method_name}(): Promise<unknown>;"),
    }
}

// ---------------------------------------------------------------------------
// Naming helpers
// ---------------------------------------------------------------------------

pub fn pascal_case(value: &str) -> String {
    let mut out = String::new();
    for part in value.split(['_', '-', ' ', '.']) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    out
}

pub fn camel_case(value: &str) -> String {
    let pascal = pascal_case(value);
    let mut chars = pascal.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_ascii_lowercase().to_string();
            out.extend(chars);
            out
        }
        None => String::new(),
    }
}

/// Small helper used by the YAML writer for HTTP methods in key positions.
pub fn method_key(method: HttpMethod) -> &'static str {
    match method {
        HttpMethod::Get => "get",
        HttpMethod::Post => "post",
        HttpMethod::Put => "put",
        HttpMethod::Patch => "patch",
        HttpMethod::Delete => "delete",
    }
}
