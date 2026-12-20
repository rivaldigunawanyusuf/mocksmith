#![allow(dead_code)]

use core_types::ProjectBlueprint;
use serde_json::{Value, json};
use storage::projects::NewProject;
use time::Duration;

fn crud_endpoints(resource: &str, primary_key: &str) -> Vec<Value> {
    vec![
        json!({
            "id": format!("{resource}.list"),
            "method": "GET",
            "path": format!("/{resource}"),
            "resource": resource,
            "action": "list",
            "summary": format!("List {resource}"),
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.get"),
            "method": "GET",
            "path": format!("/{resource}/{{{primary_key}}}"),
            "resource": resource,
            "action": "get",
            "summary": format!("Get one {resource} record"),
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.create"),
            "method": "POST",
            "path": format!("/{resource}"),
            "resource": resource,
            "action": "create",
            "summary": format!("Create {resource}"),
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.replace"),
            "method": "PUT",
            "path": format!("/{resource}/{{{primary_key}}}"),
            "resource": resource,
            "action": "replace",
            "summary": format!("Replace {resource}"),
            "provenance": "schema_verified"
        }),
        json!({
            "id": format!("{resource}.update"),
            "method": "PATCH",
            "path": format!("/{resource}/{{{primary_key}}}"),
            "resource": resource,
            "action": "update",
            "summary": format!("Update {resource}"),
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

pub fn blueprint_json() -> Value {
    let mut endpoints = crud_endpoints("customers", "id");
    endpoints.extend(crud_endpoints("orders", "id"));

    json!({
        "schema_version": 1,
        "name": "Shop API",
        "description": "Sample storefront blueprint",
        "source": { "kind": "preset", "label": "Fixture" },
        "resources": [
            {
                "name": "customers",
                "label": "Customers",
                "primary_key": "id",
                "id_strategy": "increment",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "provenance": "schema_verified" },
                    { "name": "name", "type": "string", "required": true, "provenance": "schema_verified" },
                    { "name": "email", "type": "email", "required": true, "unique": true, "provenance": "schema_verified" }
                ],
                "seed": [
                    { "id": 1, "name": "Ava Mercer", "email": "ava@example.com" },
                    { "id": 2, "name": "Noah Fields", "email": "noah@example.org" }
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
                "endpoint_ids": ["customers.list", "orders.list"],
                "provenance": "user_edited"
            }
        ]
    })
}

pub fn blueprint() -> ProjectBlueprint {
    let blueprint: ProjectBlueprint =
        serde_json::from_value(blueprint_json()).expect("fixture blueprint deserializes");
    blueprint.validate().expect("fixture blueprint is valid");
    blueprint
}

pub fn blueprint_v2() -> ProjectBlueprint {
    let mut blueprint = blueprint();
    blueprint.name = "Shop API v2".to_owned();
    blueprint.description = Some("Second revision".to_owned());
    blueprint
}

pub fn new_project(id: &str) -> NewProject {
    NewProject {
        id: id.to_owned(),
        name: "Shop API".to_owned(),
        owner_token_hash: "owner-token-hash".to_owned(),
        jwt_secret: vec![7u8; 32],
        blueprint: blueprint(),
        ttl: Duration::hours(72),
    }
}
