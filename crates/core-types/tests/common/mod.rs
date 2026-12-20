#![allow(dead_code)]

use core_types::ProjectBlueprint;
use serde_json::{Value, json};

pub fn crud_endpoints(resource: &str, primary_key: &str) -> Vec<Value> {
    vec![
        json!({
            "id": format!("{resource}.list"),
            "method": "GET",
            "path": format!("/{resource}"),
            "resource": resource,
            "action": "list",
            "summary": format!("List {resource}"),
            "response_shape": "envelope",
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.get"),
            "method": "GET",
            "path": format!("/{resource}/{{{primary_key}}}"),
            "resource": resource,
            "action": "get",
            "summary": format!("Get one {resource} record"),
            "response_shape": "object",
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.create"),
            "method": "POST",
            "path": format!("/{resource}"),
            "resource": resource,
            "action": "create",
            "summary": format!("Create {resource}"),
            "response_shape": "object",
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.replace"),
            "method": "PUT",
            "path": format!("/{resource}/{{{primary_key}}}"),
            "resource": resource,
            "action": "replace",
            "summary": format!("Replace {resource}"),
            "response_shape": "object",
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.update"),
            "method": "PATCH",
            "path": format!("/{resource}/{{{primary_key}}}"),
            "resource": resource,
            "action": "update",
            "summary": format!("Update {resource}"),
            "response_shape": "object",
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.delete"),
            "method": "DELETE",
            "path": format!("/{resource}/{{{primary_key}}}"),
            "resource": resource,
            "action": "delete",
            "summary": format!("Delete {resource}"),
            "provenance": "schema_verified"
        }),
    ]
}

pub fn valid_blueprint_json() -> Value {
    let mut endpoints = crud_endpoints("customers", "id");
    endpoints.extend(crud_endpoints("orders", "id"));
    endpoints.push(json!({
        "id": "custom.health",
        "method": "GET",
        "path": "/health",
        "action": "custom",
        "summary": "Health check",
        "response_shape": "object",
        "custom_response": { "ok": true },
        "provenance": "user_edited"
    }));

    json!({
        "schema_version": 1,
        "name": "Shop API",
        "description": "Sample storefront blueprint",
        "source": { "kind": "preset", "label": "Fixture" },
        "auth": { "enabled": false, "token_ttl_secs": 3600 },
        "resources": [
            {
                "name": "customers",
                "label": "Customers",
                "primary_key": "id",
                "id_strategy": "increment",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "provenance": "schema_verified" },
                    { "name": "name", "type": "string", "required": true, "max_length": 80, "provenance": "schema_verified" },
                    { "name": "email", "type": "email", "required": true, "unique": true, "provenance": "schema_verified" },
                    { "name": "created_at", "type": "datetime", "read_only": true, "provenance": "schema_verified" }
                ],
                "seed": [
                    { "id": 1, "name": "Ava Mercer", "email": "ava@example.com", "created_at": "2026-01-02T03:04:05Z" },
                    { "id": 2, "name": "Noah Fields", "email": "noah@example.org", "created_at": "2026-01-03T03:04:05Z" }
                ],
                "seed_source": "fixture",
                "provenance": "schema_verified"
            },
            {
                "name": "orders",
                "label": "Orders",
                "primary_key": "id",
                "id_strategy": "increment",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "provenance": "schema_verified" },
                    { "name": "customer_id", "type": "integer", "required": true, "references": { "resource": "customers", "field": "id" }, "provenance": "schema_verified" },
                    { "name": "status", "type": "enum", "enum_values": ["pending", "paid", "shipped"], "required": true, "provenance": "schema_verified" },
                    { "name": "total", "type": "number", "min": 0.0, "required": true, "provenance": "schema_verified" },
                    { "name": "notes", "type": "text", "nullable": true, "provenance": "schema_verified" }
                ],
                "seed": [
                    { "id": 1, "customer_id": 1, "status": "paid", "total": 42.5, "notes": null },
                    { "id": 2, "customer_id": 2, "status": "pending", "total": 10 }
                ],
                "seed_source": "fixture",
                "provenance": "schema_verified"
            }
        ],
        "endpoints": endpoints,
        "screens": [
            {
                "id": "home",
                "name": "Home",
                "endpoint_ids": ["customers.list", "custom.health"],
                "provenance": "user_edited"
            }
        ]
    })
}

pub fn valid_blueprint() -> ProjectBlueprint {
    serde_json::from_value(valid_blueprint_json()).expect("fixture blueprint deserializes")
}
