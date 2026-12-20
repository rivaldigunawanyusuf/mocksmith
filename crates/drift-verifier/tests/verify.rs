use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use core_types::ProjectBlueprint;
use drift_verifier::{CheckOutcome, EndpointResult, VerifyError, VerifyOptions, verify_blueprint};
use serde_json::{Value, json};

#[derive(Default)]
struct BackendState {
    deletes: AtomicUsize,
}

const TOKEN: &str = "Bearer secret-token";

fn blueprint_json() -> Value {
    json!({
        "schema_version": 1,
        "name": "Shop API",
        "source": { "kind": "preset", "label": "Fixture" },
        "auth": { "enabled": true, "token_ttl_secs": 3600 },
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
                "seed": [ { "id": 1, "name": "Ava Mercer", "email": "ava@example.com" } ],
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
                "seed": [ { "id": 1, "customer_id": 1, "status": "paid", "total": 42.5, "notes": null } ],
                "seed_source": "fixture",
                "provenance": "schema_verified"
            }
        ],
        "endpoints": [
            { "id": "customers.list", "method": "GET", "path": "/customers", "resource": "customers", "action": "list", "auth_required": true, "summary": "List customers", "response_shape": "envelope", "provenance": "schema_verified" },
            { "id": "customers.get", "method": "GET", "path": "/customers/{id}", "resource": "customers", "action": "get", "auth_required": true, "summary": "Get customer", "provenance": "schema_verified" },
            { "id": "orders.list", "method": "GET", "path": "/orders", "resource": "orders", "action": "list", "summary": "List orders", "response_shape": "envelope", "provenance": "schema_verified" },
            { "id": "orders.get", "method": "GET", "path": "/orders/{id}", "resource": "orders", "action": "get", "summary": "Get order", "provenance": "schema_verified" },
            { "id": "orders.create", "method": "POST", "path": "/orders", "resource": "orders", "action": "create", "summary": "Create order", "provenance": "schema_verified" },
            { "id": "orders.update", "method": "PATCH", "path": "/orders/{id}", "resource": "orders", "action": "update", "summary": "Update order", "provenance": "schema_verified" },
            { "id": "orders.delete", "method": "DELETE", "path": "/orders/{id}", "resource": "orders", "action": "delete", "summary": "Delete order", "provenance": "schema_verified" }
        ]
    })
}

fn blueprint() -> ProjectBlueprint {
    let blueprint: ProjectBlueprint =
        serde_json::from_value(blueprint_json()).expect("blueprint deserializes");
    blueprint.validate().expect("blueprint valid");
    blueprint
}

fn meta() -> Value {
    json!({ "page": 1, "limit": 20, "total": 1, "total_pages": 1 })
}

async fn list_customers(headers: HeaderMap) -> (StatusCode, Json<Value>) {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some(TOKEN)
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "code": "unauthorized" })),
        );
    }
    (
        StatusCode::OK,
        Json(json!({
            "data": [ { "id": 1, "name": "Ava Mercer", "email": "ava@example.com" } ],
            "meta": meta()
        })),
    )
}

async fn get_customer(Path(_id): Path<i64>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some(TOKEN)
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "code": "unauthorized" })),
        );
    }
    (
        StatusCode::OK,
        Json(json!({ "id": 1, "name": "Ava Mercer", "email": "ava@example.com" })),
    )
}

async fn list_orders() -> Json<Value> {
    Json(json!({
        "data": [ {
            "id": 1,
            "customer_id": 1,
            "status": "paid",
            "total": "42.5",
            "notes": null,
            "internal_note": "leaked column"
        } ],
        "meta": meta()
    }))
}

async fn get_order(Path(_id): Path<i64>) -> Json<Value> {
    Json(json!({ "id": 1, "customer_id": 1, "status": "paid", "total": 42.5, "notes": null }))
}

async fn create_order(Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let valid = body.get("customer_id").is_some()
        && body.get("status").is_some()
        && body.get("total").is_some()
        && body.get("__mocksmith_invalid__").is_none();
    if !valid {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "type": "about:blank",
                "title": "Validation failed",
                "status": 422,
                "code": "validation_failed",
                "detail": "invalid body",
                "errors": [ { "field": "status", "code": "required", "message": "is required" } ]
            })),
        );
    }
    (
        StatusCode::CREATED,
        Json(json!({
            "id": 2,
            "customer_id": body["customer_id"],
            "status": body["status"],
            "total": body["total"],
            "notes": null
        })),
    )
}

async fn update_order(Path(_id): Path<i64>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    if body.get("__mocksmith_invalid__").is_some() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "code": "validation_failed" })),
        );
    }
    (
        StatusCode::OK,
        Json(
            json!({ "id": 1, "customer_id": 1, "status": "shipped", "total": 42.5, "notes": null }),
        ),
    )
}

async fn delete_order(State(state): State<Arc<BackendState>>, Path(_id): Path<i64>) -> StatusCode {
    state.deletes.fetch_add(1, Ordering::Relaxed);
    StatusCode::NO_CONTENT
}

async fn spawn_backend() -> (String, Arc<BackendState>) {
    let state = Arc::new(BackendState::default());
    let app = Router::new()
        .route("/customers", get(list_customers))
        .route("/customers/{id}", get(get_customer))
        .route("/orders", get(list_orders).post(create_order))
        .route(
            "/orders/{id}",
            get(get_order).patch(update_order).delete(delete_order),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), state)
}

fn options(base: &str, include_writes: bool) -> VerifyOptions {
    VerifyOptions {
        target_base_url: base.to_owned(),
        blueprint_version: 3,
        include_writes,
        auth_header: Some(TOKEN.to_owned()),
        allow_private_targets: true,
        progress: None,
    }
}

#[tokio::test]
async fn verify_reports_pass_drift_info_and_skip_without_writes() {
    let (base, _state) = spawn_backend().await;
    let blueprint = blueprint();
    let progress_calls = Arc::new(AtomicUsize::new(0));
    let counter = progress_calls.clone();
    let mut opts = options(&base, false);
    opts.progress = Some(Arc::new(move |_done, total, endpoint_id| {
        assert_eq!(total, 7);
        assert!(!endpoint_id.is_empty());
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    let report = verify_blueprint(&blueprint, &opts).await.expect("report");
    assert_eq!(report.blueprint_version, 3);
    assert_eq!(report.target_base_url, base);
    assert!(report.started_at.ends_with('Z'));
    assert_eq!(progress_calls.load(Ordering::Relaxed), 7);

    let by_id = |id: &str| {
        report
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };

    let customers_list = by_id("customers.list");
    assert_eq!(customers_list.result, EndpointResult::Pass);
    let auth_check = customers_list
        .checks
        .iter()
        .find(|check| check.check == "auth_enforced")
        .expect("auth check");
    assert_eq!(auth_check.expected.as_deref(), Some("401"));
    assert_eq!(auth_check.actual.as_deref(), Some("401"));
    assert_eq!(auth_check.result, CheckOutcome::Pass);
    assert!(
        customers_list
            .checks
            .iter()
            .any(|check| check.check == "status_class" && check.result == CheckOutcome::Pass)
    );
    assert!(customers_list.checks.iter().any(|check| {
        check.check == "field_type"
            && check.field.as_deref() == Some("email")
            && check.result == CheckOutcome::Pass
    }));

    let orders_list = by_id("orders.list");
    assert_eq!(orders_list.result, EndpointResult::Drift);
    let total_check = orders_list
        .checks
        .iter()
        .find(|check| check.check == "field_type" && check.field.as_deref() == Some("total"))
        .expect("total check");
    assert_eq!(total_check.expected.as_deref(), Some("number"));
    assert_eq!(total_check.actual.as_deref(), Some("string"));
    assert_eq!(total_check.result, CheckOutcome::Drift);
    let extra = orders_list
        .checks
        .iter()
        .find(|check| check.check == "extra_field")
        .expect("extra field");
    assert_eq!(extra.field.as_deref(), Some("internal_note"));
    assert_eq!(extra.result, CheckOutcome::Info);
    let envelope = orders_list
        .checks
        .iter()
        .find(|check| check.check == "envelope_shape")
        .expect("envelope check");
    assert_eq!(envelope.result, CheckOutcome::Pass);

    let orders_get = by_id("orders.get");
    assert_eq!(orders_get.result, EndpointResult::Pass);
    assert!(
        orders_get.checks.iter().any(|check| {
            check.check == "field_presence" && check.field.as_deref() == Some("id")
        })
    );

    for write in ["orders.create", "orders.update", "orders.delete"] {
        let endpoint = by_id(write);
        assert_eq!(endpoint.result, EndpointResult::Skip, "{write}");
        assert!(
            endpoint
                .checks
                .iter()
                .any(|check| check.result == CheckOutcome::Skip)
        );
    }

    assert_eq!(report.summary.pass, 3);
    assert_eq!(report.summary.drift, 1);
    assert_eq!(report.summary.skip, 3);
    assert_eq!(report.summary.error, 0);

    let value = serde_json::to_value(&report).expect("serializes");
    assert_eq!(value["summary"]["pass"], json!(3));
    assert_eq!(value["endpoints"][0]["result"], json!("pass"));
    assert!(value["endpoints"][2]["checks"][0]["check"].is_string());
}

#[tokio::test]
async fn verify_runs_write_checks_and_cleans_up_created_records() {
    let (base, state) = spawn_backend().await;
    let blueprint = blueprint();
    let report = verify_blueprint(&blueprint, &options(&base, true))
        .await
        .expect("report");
    let by_id = |id: &str| {
        report
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };

    let create = by_id("orders.create");
    assert_eq!(create.result, EndpointResult::Pass, "{create:?}");
    assert!(create.checks.iter().any(|check| {
        check.check == "status_class"
            && check.actual.as_deref() == Some("201")
            && check.result == CheckOutcome::Pass
    }));
    assert!(create.checks.iter().any(|check| {
        check.check == "validation_enforced" && check.result == CheckOutcome::Pass
    }));
    assert!(
        create
            .checks
            .iter()
            .any(|check| { check.check == "cleanup" && check.result == CheckOutcome::Pass })
    );
    assert_eq!(state.deletes.load(Ordering::Relaxed), 2);

    let update = by_id("orders.update");
    assert_eq!(update.result, EndpointResult::Pass, "{update:?}");
    assert!(update.checks.iter().any(|check| {
        check.check == "validation_enforced" && check.result == CheckOutcome::Pass
    }));

    let delete = by_id("orders.delete");
    assert_eq!(delete.result, EndpointResult::Pass, "{delete:?}");
    assert!(delete.checks.iter().any(|check| {
        check.check == "status_class"
            && check.actual.as_deref() == Some("204")
            && check.result == CheckOutcome::Pass
    }));

    assert_eq!(report.summary.pass, 6);
    assert_eq!(report.summary.drift, 1);
    assert_eq!(report.summary.skip, 0);
    assert_eq!(report.summary.error, 0);
}

#[tokio::test]
async fn verify_detects_envelope_shape_drift() {
    let (base, _state) = spawn_backend().await;
    let mut value = blueprint_json();
    value["endpoints"][2]["response_shape"] = json!("bare_array");
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let report = verify_blueprint(&blueprint, &options(&base, false))
        .await
        .expect("report");
    let orders_list = report
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == "orders.list")
        .expect("orders.list");
    assert_eq!(orders_list.result, EndpointResult::Drift);
    let shape = orders_list
        .checks
        .iter()
        .find(|check| check.check == "envelope_shape")
        .expect("shape check");
    assert_eq!(shape.expected.as_deref(), Some("array"));
    assert_eq!(shape.actual.as_deref(), Some("object"));
    assert_eq!(shape.result, CheckOutcome::Drift);
}

#[tokio::test]
async fn verify_skips_paths_without_seed_rows_and_handles_auth_only() {
    let (base, _state) = spawn_backend().await;
    let mut value = blueprint_json();
    value["resources"][1]["seed"] = json!([]);
    value["resources"][1]["fields"][1]["required"] = json!(false);
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let report = verify_blueprint(&blueprint, &options(&base, false))
        .await
        .expect("report");
    let get = report
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == "orders.get")
        .expect("orders.get");
    assert_eq!(get.result, EndpointResult::Skip);
    assert!(get.checks.iter().any(|check| {
        check
            .note
            .as_deref()
            .is_some_and(|note| note.contains("path parameter"))
    }));

    let mut opts = options(&base, false);
    opts.auth_header = None;
    let report = verify_blueprint(&blueprint, &opts).await.expect("report");
    let customers_list = report
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == "customers.list")
        .expect("customers.list");
    assert_eq!(customers_list.result, EndpointResult::Pass);
    assert_eq!(customers_list.checks.len(), 1);
    assert_eq!(customers_list.checks[0].check, "auth_enforced");
}

#[tokio::test]
async fn verify_blocks_ssrf_targets_and_reports_network_errors() {
    let blueprint = blueprint();
    let mut opts = options("https://169.254.169.254/latest/meta-data", false);
    opts.allow_private_targets = false;
    let error = verify_blueprint(&blueprint, &opts)
        .await
        .expect_err("blocked");
    assert!(matches!(
        error,
        VerifyError::Target(drift_verifier::TargetError::BlockedAddress(_))
    ));

    let mut opts = options("http://127.0.0.1:9", false);
    opts.allow_private_targets = false;
    let error = verify_blueprint(&blueprint, &opts)
        .await
        .expect_err("http blocked");
    assert!(matches!(
        error,
        VerifyError::Target(drift_verifier::TargetError::Disallowed(_))
    ));

    // A closed local port produces per-endpoint errors, not a failed run.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    let report = verify_blueprint(&blueprint, &options(&format!("http://{addr}"), false))
        .await
        .expect("report");
    assert!(report.summary.error > 0);
    assert!(
        report
            .endpoints
            .iter()
            .any(|endpoint| endpoint.result == EndpointResult::Error)
    );
}
