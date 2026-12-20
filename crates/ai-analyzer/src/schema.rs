//! Reduced JSON schemas used as Fireworks `response_format` hints.
//!
//! The schemas avoid `$ref`, unions of objects, and string length keywords. Every response is
//! still validated by the full Rust blueprint validation afterwards.

use serde_json::{Value, json};

fn nullable(kind: &str) -> Value {
    json!({ "type": [kind, "null"] })
}

fn source_ref_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "additionalProperties": false,
        "properties": {
            "file": nullable("string"),
            "line": nullable("integer"),
            "note": nullable("string")
        }
    })
}

fn field_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "type", "provenance"],
        "properties": {
            "name": { "type": "string" },
            "type": { "type": "string", "enum": ["string", "text", "integer", "number", "boolean", "datetime", "date", "uuid", "email", "url", "enum", "json"] },
            "required": { "type": "boolean" },
            "nullable": { "type": "boolean" },
            "read_only": { "type": "boolean" },
            "unique": { "type": "boolean" },
            "enum_values": { "type": "array", "items": { "type": "string" } },
            "min": nullable("number"),
            "max": nullable("number"),
            "max_length": nullable("integer"),
            "default": {},
            "references": {
                "type": ["object", "null"],
                "additionalProperties": false,
                "required": ["resource", "field"],
                "properties": { "resource": { "type": "string" }, "field": { "type": "string" } }
            },
            "description": nullable("string"),
            "provenance": { "type": "string", "enum": ["schema_verified", "ai_inferred", "user_edited"] },
            "source_ref": source_ref_schema()
        }
    })
}

fn resource_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "label", "fields", "provenance"],
        "properties": {
            "name": { "type": "string" },
            "label": { "type": "string" },
            "description": nullable("string"),
            "primary_key": { "type": "string" },
            "id_strategy": { "type": "string", "enum": ["increment", "uuid"] },
            "fields": { "type": "array", "items": field_schema() },
            "seed": { "type": "array", "items": { "type": "object" } },
            "seed_source": { "type": "string", "enum": ["fixture", "deterministic", "ai_generated"] },
            "provenance": { "type": "string", "enum": ["schema_verified", "ai_inferred", "user_edited"] },
            "source_ref": source_ref_schema()
        }
    })
}

fn endpoint_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "method", "path", "action", "provenance"],
        "properties": {
            "id": { "type": "string" },
            "method": { "type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"] },
            "path": { "type": "string" },
            "resource": nullable("string"),
            "action": { "type": "string", "enum": ["list", "get", "create", "replace", "update", "delete", "custom"] },
            "auth_required": { "type": "boolean" },
            "summary": { "type": "string" },
            "response_shape": { "type": "string", "enum": ["envelope", "bare_array", "object"] },
            "custom_response": {},
            "provenance": { "type": "string", "enum": ["schema_verified", "ai_inferred", "user_edited"] },
            "source_ref": source_ref_schema()
        }
    })
}

fn screen_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "name", "provenance"],
        "properties": {
            "id": { "type": "string" },
            "name": { "type": "string" },
            "description": nullable("string"),
            "endpoint_ids": { "type": "array", "items": { "type": "string" } },
            "provenance": { "type": "string", "enum": ["schema_verified", "ai_inferred", "user_edited"] }
        }
    })
}

/// Draft schema for a complete `ProjectBlueprint`.
pub fn blueprint_draft_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["schema_version", "name", "source", "resources", "endpoints"],
        "properties": {
            "schema_version": { "type": "integer", "enum": [1] },
            "name": { "type": "string" },
            "description": nullable("string"),
            "source": {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "label"],
                "properties": {
                    "kind": { "type": "string", "enum": ["preset", "sql", "prisma", "openapi", "json_sample", "github_repo", "image", "notes"] },
                    "label": { "type": "string" },
                    "ai_model": nullable("string")
                }
            },
            "auth": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "enabled": { "type": "boolean" },
                    "token_ttl_secs": { "type": "integer" }
                }
            },
            "resources": { "type": "array", "items": resource_schema() },
            "endpoints": { "type": "array", "items": endpoint_schema() },
            "screens": { "type": "array", "items": screen_schema() }
        }
    })
}

/// Schema for enrichment responses: descriptions and seed rows, plus optional relations and screens.
pub fn enrichment_schema(include_references: bool, include_screens: bool) -> Value {
    let mut field_properties = serde_json::Map::new();
    field_properties.insert("name".to_owned(), json!({ "type": "string" }));
    field_properties.insert("description".to_owned(), nullable("string"));
    if include_references {
        field_properties.insert(
            "references".to_owned(),
            json!({
                "type": ["object", "null"],
                "additionalProperties": false,
                "required": ["resource", "field"],
                "properties": { "resource": { "type": "string" }, "field": { "type": "string" } }
            }),
        );
    }
    let mut resource_properties = serde_json::Map::new();
    resource_properties.insert("name".to_owned(), json!({ "type": "string" }));
    resource_properties.insert("description".to_owned(), nullable("string"));
    resource_properties.insert(
        "fields".to_owned(),
        json!({
            "type": "array",
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["name"],
                "properties": Value::Object(field_properties)
            }
        }),
    );
    resource_properties.insert(
        "seed".to_owned(),
        json!({ "type": "array", "items": { "type": "object" } }),
    );
    let mut properties = serde_json::Map::new();
    properties.insert(
        "resources".to_owned(),
        json!({
            "type": "array",
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["name"],
                "properties": Value::Object(resource_properties)
            }
        }),
    );
    if include_screens {
        properties.insert(
            "screens".to_owned(),
            json!({
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "name", "endpoint_ids"],
                    "properties": {
                        "id": { "type": "string" },
                        "name": { "type": "string" },
                        "description": nullable("string"),
                        "endpoint_ids": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
        );
    }
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["resources"],
        "properties": Value::Object(properties)
    })
}
