use core_types::ProjectBlueprint;
use mcp_server::audit_blueprint;
use serde_json::{Value, json};

fn crud_endpoints(resource: &str) -> Vec<Value> {
    vec![
        json!({ "id": format!("{resource}.list"), "method": "GET", "path": format!("/{resource}"), "resource": resource, "action": "list", "summary": format!("List {resource}"), "response_shape": "envelope", "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.get"), "method": "GET", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "get", "summary": format!("Get one {resource} record"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.create"), "method": "POST", "path": format!("/{resource}"), "resource": resource, "action": "create", "summary": format!("Create {resource}"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.replace"), "method": "PUT", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "replace", "summary": format!("Replace {resource}"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.update"), "method": "PATCH", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "update", "summary": format!("Update {resource}"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.delete"), "method": "DELETE", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "delete", "summary": format!("Delete {resource}"), "provenance": "schema_verified" }),
    ]
}

fn good_blueprint() -> ProjectBlueprint {
    let mut endpoints = crud_endpoints("customers");
    endpoints.extend(crud_endpoints("orders"));
    let value = json!({
        "schema_version": 1,
        "name": "Ready API",
        "source": { "kind": "preset", "label": "Fixture" },
        "resources": [
            {
                "name": "customers",
                "label": "Customers",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "description": "Customer key", "provenance": "schema_verified" },
                    { "name": "name", "type": "string", "required": true, "description": "Display name", "provenance": "schema_verified" },
                    { "name": "email", "type": "email", "required": true, "unique": true, "description": "Contact email", "provenance": "schema_verified" },
                    { "name": "status", "type": "enum", "enum_values": ["active", "blocked"], "required": true, "description": "Account state", "provenance": "schema_verified" }
                ],
                "seed": [
                    { "id": 1, "name": "Ava Mercer", "email": "ava@example.com", "status": "active" },
                    { "id": 2, "name": "Noah Fields", "email": "noah@example.org", "status": "active" },
                    { "id": 3, "name": "Maya Stone", "email": "maya@example.com", "status": "blocked" }
                ],
                "provenance": "schema_verified"
            },
            {
                "name": "orders",
                "label": "Orders",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "description": "Order key", "provenance": "schema_verified" },
                    { "name": "customer_id", "type": "integer", "required": true, "references": { "resource": "customers", "field": "id" }, "description": "Owning customer", "provenance": "schema_verified" },
                    { "name": "total", "type": "number", "required": true, "description": "Order total", "provenance": "schema_verified" },
                    { "name": "notes", "type": "text", "nullable": true, "description": "Free-form notes", "provenance": "schema_verified" }
                ],
                "seed": [
                    { "id": 1, "customer_id": 1, "total": 42.5, "notes": null },
                    { "id": 2, "customer_id": 2, "total": 10.0, "notes": "gift" },
                    { "id": 3, "customer_id": 3, "total": 7.25, "notes": null }
                ],
                "provenance": "schema_verified"
            }
        ],
        "endpoints": endpoints
    });
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    blueprint.validate().expect("valid");
    blueprint
}

fn weak_blueprint() -> ProjectBlueprint {
    let value = json!({
        "schema_version": 1,
        "name": "Weak API",
        "source": { "kind": "notes", "label": "Draft" },
        "resources": [
            {
                "name": "products",
                "label": "Products",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "provenance": "ai_inferred" },
                    { "name": "name", "type": "string", "required": true, "provenance": "ai_inferred" },
                    { "name": "status", "type": "string", "provenance": "ai_inferred" },
                    { "name": "metadata", "type": "json", "nullable": true, "provenance": "ai_inferred" }
                ],
                "seed": [ { "id": 1, "name": "Mug", "status": "active", "metadata": {} } ],
                "provenance": "ai_inferred"
            }
        ],
        "endpoints": [
            { "id": "products.list", "method": "GET", "path": "/products", "resource": "products", "action": "list", "summary": "", "response_shape": "object", "provenance": "ai_inferred" },
            { "id": "products.get", "method": "GET", "path": "/products/{id}", "resource": "products", "action": "get", "summary": "Get product", "provenance": "ai_inferred" },
            { "id": "products.create", "method": "POST", "path": "/products", "resource": "products", "action": "create", "summary": "Create product", "provenance": "ai_inferred" },
            { "id": "custom.delete_all", "method": "GET", "path": "/products/delete", "action": "custom", "summary": "Delete everything", "provenance": "ai_inferred" }
        ]
    });
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    blueprint.validate().expect("valid");
    blueprint
}

fn check<'a>(report: &'a mcp_server::AuditReport, id: &str) -> &'a mcp_server::AuditCheck {
    report
        .checks
        .iter()
        .find(|check| check.id == id)
        .unwrap_or_else(|| panic!("missing check {id}"))
}

#[test]
fn complete_blueprint_scores_one_hundred() {
    let report = audit_blueprint(&good_blueprint());
    assert_eq!(report.score, 100, "{report:?}");
    assert_eq!(report.checks.len(), 10);
    let weights: u32 = report.checks.iter().map(|check| check.weight).sum();
    assert_eq!(weights, 100);
    for check in &report.checks {
        assert_eq!(check.points, f64::from(check.weight), "{}", check.id);
        assert_eq!(check.passed, check.total, "{}", check.id);
        assert!(check.findings.is_empty(), "{}", check.id);
    }
    let ids: Vec<&str> = report
        .checks
        .iter()
        .map(|check| check.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            "endpoint_summaries",
            "field_descriptions",
            "typed_fields",
            "write_required_flags",
            "enums_enumerated",
            "auth_declared",
            "list_pagination",
            "consistent_naming",
            "examples_present",
            "safe_methods"
        ]
    );
}

#[test]
fn weak_blueprint_scores_low_with_actionable_findings() {
    let report = audit_blueprint(&weak_blueprint());
    assert_eq!(report.score, 52, "{report:?}");

    let summaries = check(&report, "endpoint_summaries");
    assert_eq!((summaries.passed, summaries.total), (3, 4));
    assert_eq!(summaries.points, 7.5);
    assert!(
        summaries
            .findings
            .iter()
            .any(|finding| finding.target == "endpoints.products.list")
    );

    let descriptions = check(&report, "field_descriptions");
    assert_eq!((descriptions.passed, descriptions.total), (0, 4));
    assert_eq!(descriptions.findings.len(), 4);

    let typed = check(&report, "typed_fields");
    assert_eq!((typed.passed, typed.total), (3, 4));
    assert!(
        typed
            .findings
            .iter()
            .any(|finding| finding.target == "resources.products.fields.metadata")
    );

    let enums = check(&report, "enums_enumerated");
    assert_eq!((enums.passed, enums.total), (0, 1));
    assert!(enums.findings[0].fix.contains("enum"));

    let pagination = check(&report, "list_pagination");
    assert_eq!((pagination.passed, pagination.total), (0, 1));

    let examples = check(&report, "examples_present");
    assert_eq!((examples.passed, examples.total), (0, 1));

    let safe = check(&report, "safe_methods");
    assert_eq!((safe.passed, safe.total), (2, 3));
    assert!(
        safe.findings
            .iter()
            .any(|finding| finding.target == "endpoints.custom.delete_all")
    );

    let writes = check(&report, "write_required_flags");
    assert_eq!((writes.passed, writes.total), (1, 1));

    let auth = check(&report, "auth_declared");
    assert_eq!(auth.points, 10.0);

    let naming = check(&report, "consistent_naming");
    assert_eq!((naming.passed, naming.total), (4, 4));
}

#[test]
fn report_serializes_with_documented_keys() {
    let report = audit_blueprint(&weak_blueprint());
    let value = serde_json::to_value(&report).expect("serializes");
    assert_eq!(value["score"], json!(52));
    let first = &value["checks"][0];
    for key in ["id", "weight", "points", "passed", "total", "findings"] {
        assert!(first.get(key).is_some(), "missing {key}");
    }
    let finding = &value["checks"][0]["findings"][0];
    for key in ["target", "message", "fix"] {
        assert!(finding.get(key).is_some(), "missing {key}");
    }
}

#[test]
fn audit_is_deterministic() {
    let blueprint = good_blueprint();
    assert_eq!(audit_blueprint(&blueprint), audit_blueprint(&blueprint));
}
