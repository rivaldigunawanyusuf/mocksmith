use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_analyzer::{
    AiError, ChatMessage, FireworksClient, FireworksConfig, analyze_image, analyze_notes,
    build_blueprint_from_scan, diff_blueprints, enrich_github_blueprint, import_sql_spec,
    parse_json_content, revise_blueprint,
};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use core_types::{FieldType, ProjectBlueprint, Provenance, SeedSource, SourceKind};
use serde_json::{Value, json};

struct MockReply {
    status: u16,
    content: Option<String>,
    delay_ms: u64,
}

impl MockReply {
    fn ok(content: Value) -> Self {
        Self {
            status: 200,
            content: Some(content.to_string()),
            delay_ms: 0,
        }
    }

    fn raw_ok(content: impl Into<String>) -> Self {
        Self {
            status: 200,
            content: Some(content.into()),
            delay_ms: 0,
        }
    }

    fn status(status: u16) -> Self {
        Self {
            status,
            content: None,
            delay_ms: 0,
        }
    }

    fn slow(status: u16, delay_ms: u64) -> Self {
        Self {
            status,
            content: None,
            delay_ms,
        }
    }
}

#[derive(Default)]
struct MockState {
    replies: Mutex<VecDeque<MockReply>>,
    requests: Mutex<Vec<Value>>,
}

async fn handle_chat(
    State(state): State<Arc<MockState>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    state.requests.lock().expect("lock").push(body);
    let reply = state
        .replies
        .lock()
        .expect("lock")
        .pop_front()
        .unwrap_or(MockReply::status(500));
    if reply.delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(reply.delay_ms)).await;
    }
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if reply.status != 200 {
        return (
            status,
            Json(json!({ "error": { "message": "mock failure" } })),
        );
    }
    (
        status,
        Json(json!({
            "choices": [{ "message": { "role": "assistant", "content": reply.content.unwrap_or_default() } }]
        })),
    )
}

async fn spawn_mock(replies: Vec<MockReply>) -> (String, Arc<MockState>) {
    let state = Arc::new(MockState {
        replies: Mutex::new(replies.into()),
        requests: Mutex::new(Vec::new()),
    });
    let app = Router::new()
        .route("/chat/completions", post(handle_chat))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), state)
}

fn config(base_url: &str) -> FireworksConfig {
    FireworksConfig {
        api_key: "test-key".to_owned(),
        base_url: base_url.to_owned(),
        model_text: "accounts/fireworks/models/test-text".to_owned(),
        model_vision: "accounts/fireworks/models/test-vision".to_owned(),
    }
}

fn make_client(base_url: &str) -> FireworksClient {
    FireworksClient::new(config(base_url)).expect("client")
}

fn crud(resource: &str) -> Vec<Value> {
    vec![
        json!({ "id": format!("{resource}.list"), "method": "GET", "path": format!("/{resource}"), "resource": resource, "action": "list", "summary": format!("List {resource}"), "response_shape": "envelope", "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.get"), "method": "GET", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "get", "summary": format!("Get one {resource} record"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.create"), "method": "POST", "path": format!("/{resource}"), "resource": resource, "action": "create", "summary": format!("Create {resource}"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.replace"), "method": "PUT", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "replace", "summary": format!("Replace {resource}"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.update"), "method": "PATCH", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "update", "summary": format!("Update {resource}"), "provenance": "schema_verified" }),
        json!({ "id": format!("{resource}.delete"), "method": "DELETE", "path": format!("/{resource}/{{id}}"), "resource": resource, "action": "delete", "summary": format!("Delete {resource}"), "provenance": "schema_verified" }),
    ]
}

fn base_blueprint_json() -> Value {
    let mut endpoints = crud("customers");
    endpoints.extend(crud("orders"));
    json!({
        "schema_version": 1,
        "name": "Shop API",
        "description": "Sample storefront blueprint",
        "source": { "kind": "preset", "label": "Fixture" },
        "resources": [
            {
                "name": "customers",
                "label": "Customers",
                "description": "People who shop",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "description": "Customer key", "provenance": "schema_verified" },
                    { "name": "name", "type": "string", "required": true, "description": "Display name", "provenance": "schema_verified" },
                    { "name": "email", "type": "email", "required": true, "unique": true, "description": "Contact email", "provenance": "schema_verified" }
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
                "description": "Orders placed by customers",
                "fields": [
                    { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "description": "Order key", "provenance": "schema_verified" },
                    { "name": "customer_id", "type": "integer", "required": true, "references": { "resource": "customers", "field": "id" }, "description": "Owning customer", "provenance": "schema_verified" },
                    { "name": "status", "type": "enum", "enum_values": ["pending", "paid"], "required": true, "description": "Order state", "provenance": "schema_verified" },
                    { "name": "total", "type": "number", "required": true, "description": "Order total", "provenance": "schema_verified" }
                ],
                "seed": [
                    { "id": 1, "customer_id": 1, "status": "paid", "total": 42.5 },
                    { "id": 2, "customer_id": 2, "status": "pending", "total": 10 }
                ],
                "seed_source": "fixture",
                "provenance": "schema_verified"
            }
        ],
        "endpoints": endpoints,
        "screens": [
            { "id": "home", "name": "Home", "endpoint_ids": ["customers.list", "orders.list"], "provenance": "user_edited" }
        ]
    })
}

fn base_blueprint() -> ProjectBlueprint {
    let blueprint: ProjectBlueprint =
        serde_json::from_value(base_blueprint_json()).expect("deserializes");
    blueprint.validate().expect("valid fixture");
    blueprint
}

#[tokio::test]
async fn client_sends_json_schema_and_parses_fenced_json() {
    let (base, state) = spawn_mock(vec![MockReply::raw_ok(
        "```json\n{\"ok\": true, \"items\": [1, 2]}\n```",
    )])
    .await;
    let client = make_client(&base);
    let messages = vec![ChatMessage::text("user", "hello")];
    let chat = client
        .chat_json(
            "accounts/fireworks/models/test-text",
            &messages,
            "demo",
            &json!({ "type": "object" }),
        )
        .await
        .expect("chat succeeds");
    assert_eq!(chat.value["ok"], json!(true));
    assert_eq!(chat.value["items"], json!([1, 2]));
    assert_eq!(chat.model, "accounts/fireworks/models/test-text");
    let requests = state.requests.lock().expect("lock");
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(
        request["model"],
        json!("accounts/fireworks/models/test-text")
    );
    assert_eq!(request["response_format"]["type"], json!("json_schema"));
    assert_eq!(
        request["response_format"]["json_schema"]["name"],
        json!("demo")
    );
    assert_eq!(request["messages"][0]["content"], json!("hello"));
}

#[test]
fn parse_json_content_handles_fences_and_surrounding_text() {
    assert_eq!(
        parse_json_content("{\"a\":1}").expect("plain"),
        json!({"a": 1})
    );
    assert_eq!(
        parse_json_content("```json\n{\"a\":2}\n```").expect("fenced"),
        json!({"a": 2})
    );
    assert_eq!(
        parse_json_content("Here is the result: {\"a\":3} thanks").expect("prose"),
        json!({"a": 3})
    );
    assert!(parse_json_content("not json at all").is_err());
}

#[tokio::test]
async fn client_retries_transient_failures_and_maps_errors() {
    let (base, state) = spawn_mock(vec![
        MockReply::status(500),
        MockReply::ok(json!({"ok": true})),
    ])
    .await;
    let client = make_client(&base);
    let messages = vec![ChatMessage::text("user", "hi")];
    let chat = client
        .chat_json("m", &messages, "demo", &json!({}))
        .await
        .expect("retry succeeds");
    assert_eq!(chat.value["ok"], json!(true));
    assert_eq!(state.requests.lock().expect("lock").len(), 2);

    let (base, state) = spawn_mock(vec![MockReply::status(500), MockReply::status(503)]).await;
    let error = make_client(&base)
        .chat_json("m", &messages, "demo", &json!({}))
        .await
        .expect_err("fails after retry");
    assert!(matches!(error, AiError::Upstream(_)));
    assert_eq!(state.requests.lock().expect("lock").len(), 2);

    let (base, state) = spawn_mock(vec![MockReply::status(401)]).await;
    let error = make_client(&base)
        .chat_json("m", &messages, "demo", &json!({}))
        .await
        .expect_err("auth error");
    assert!(matches!(error, AiError::Upstream(_)));
    assert!(!error.to_string().contains("test-key"));
    assert_eq!(state.requests.lock().expect("lock").len(), 1);

    let (base, state) =
        spawn_mock(vec![MockReply::slow(200, 500), MockReply::slow(200, 500)]).await;
    let impatient = FireworksClient::with_timeouts(
        config(&base),
        Duration::from_millis(100),
        Duration::from_millis(120),
    )
    .expect("client");
    let error = impatient
        .chat_json("m", &messages, "demo", &json!({}))
        .await
        .expect_err("timeout");
    assert!(matches!(error, AiError::Timeout));
    assert_eq!(state.requests.lock().expect("lock").len(), 2);

    let mut disabled_config = config(&base);
    disabled_config.api_key.clear();
    let disabled = FireworksClient::new(disabled_config).expect("client");
    assert!(matches!(
        disabled.chat_json("m", &messages, "demo", &json!({})).await,
        Err(AiError::Disabled)
    ));
}

#[tokio::test]
async fn image_analysis_forces_ai_inferred_provenance() {
    let (base, state) = spawn_mock(vec![MockReply::ok(base_blueprint_json())]).await;
    let client = make_client(&base);
    let outcome = analyze_image(&client, b"fake-png-bytes", "image/png")
        .await
        .expect("image analysis");
    let blueprint = &outcome.blueprint;
    assert_eq!(blueprint.source.kind, SourceKind::Image);
    assert_eq!(
        blueprint.source.ai_model.as_deref(),
        Some("accounts/fireworks/models/test-vision")
    );
    for resource in &blueprint.resources {
        assert_eq!(resource.provenance, Provenance::AiInferred);
        assert_eq!(resource.seed_source, SeedSource::AiGenerated);
        for field in &resource.fields {
            assert_eq!(field.provenance, Provenance::AiInferred);
        }
    }
    assert!(
        blueprint
            .endpoints
            .iter()
            .all(|e| e.provenance == Provenance::AiInferred)
    );
    assert!(
        blueprint
            .screens
            .iter()
            .all(|s| s.provenance == Provenance::AiInferred)
    );
    assert_eq!(outcome.report.kind, "image");
    assert_eq!(outcome.report.verified_items, 0);
    assert!(outcome.report.inferred_items > 10);
    assert_eq!(
        outcome.report.ai_model.as_deref(),
        Some("accounts/fireworks/models/test-vision")
    );
    assert!(outcome.report.ai_latency_ms.is_some());

    {
        let requests = state.requests.lock().expect("lock");
        let request = &requests[0];
        assert_eq!(
            request["model"],
            json!("accounts/fireworks/models/test-vision")
        );
        let content = request["messages"][1]["content"].to_string();
        assert!(content.contains("data:image/png;base64,"), "{content}");
        assert!(content.contains("image_url"));
    }

    let mut unconfigured = config(&base);
    unconfigured.api_key.clear();
    let disabled = FireworksClient::new(unconfigured).expect("client");
    assert!(matches!(
        analyze_image(&disabled, b"bytes", "image/png").await,
        Err(AiError::Disabled)
    ));
}

#[tokio::test]
async fn image_analysis_retries_once_on_validation_failure() {
    let mut invalid = base_blueprint_json();
    invalid["resources"] = json!([]);
    let (base, state) = spawn_mock(vec![
        MockReply::ok(invalid),
        MockReply::ok(base_blueprint_json()),
    ])
    .await;
    let client = make_client(&base);
    let outcome = analyze_image(&client, b"png", "image/png")
        .await
        .expect("retry succeeds");
    assert!(!outcome.blueprint.resources.is_empty());
    let requests = state.requests.lock().expect("lock");
    assert_eq!(requests.len(), 2);
    let retry_messages = requests[1]["messages"].as_array().expect("messages");
    assert_eq!(retry_messages.len(), 4);
    assert!(
        retry_messages[3]["content"]
            .as_str()
            .is_some_and(|text| text.contains("failed validation"))
    );
}

const SQL_SCHEMA: &str = r#"
CREATE TABLE customers (
    id SERIAL PRIMARY KEY,
    name VARCHAR(80) NOT NULL,
    email VARCHAR(320) NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE orders (
    id BIGSERIAL PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    status VARCHAR(20) NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'paid')),
    total NUMERIC(10, 2) NOT NULL
);
"#;

#[tokio::test]
async fn sql_deterministic_import_works_without_ai() {
    let outcome = import_sql_spec(None, SQL_SCHEMA, false)
        .await
        .expect("deterministic sql import");
    assert_eq!(outcome.report.kind, "sql");
    assert!(outcome.report.verified_items > 20);
    assert_eq!(outcome.report.inferred_items, 0);
    assert!(outcome.report.ai_model.is_none());
    let customers = outcome.blueprint.resource("customers").expect("customers");
    assert!(customers.seed.is_empty());
    assert!(
        customers
            .fields
            .iter()
            .all(|f| f.provenance == Provenance::SchemaVerified)
    );
    assert_eq!(
        outcome
            .blueprint
            .resource("orders")
            .expect("orders")
            .field("status")
            .expect("status")
            .ty,
        FieldType::Enum
    );
    assert!(matches!(
        import_sql_spec(None, SQL_SCHEMA, true).await,
        Err(AiError::Disabled)
    ));
    assert!(matches!(
        import_sql_spec(None, "SELECT 1", false).await,
        Err(AiError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn sql_import_with_enrichment_merges_descriptions_and_seed() {
    let enrichment = json!({
        "resources": [
            {
                "name": "customers",
                "description": "Customers of the coffee shop",
                "fields": [
                    { "name": "name", "description": "Display name used on receipts" },
                    { "name": "email", "description": "Contact email for order updates" }
                ],
                "seed": [
                    { "id": 1, "name": "Ava Mercer", "email": "ava.mercer@example.com", "created_at": "2026-10-01T10:00:00Z" },
                    { "id": 2, "name": "Noah Fields", "email": "noah.fields@example.org", "created_at": "2026-10-02T11:30:00Z" }
                ]
            },
            {
                "name": "orders",
                "description": "Orders placed by customers",
                "fields": [
                    { "name": "status", "description": "Fulfilment state of the order" }
                ],
                "seed": [
                    { "id": 1, "customer_id": 1, "status": "paid", "total": 42.5 },
                    { "id": 2, "customer_id": 2, "status": "pending", "total": 10.0 }
                ]
            }
        ]
    });
    let (base, _state) = spawn_mock(vec![MockReply::ok(enrichment)]).await;
    let client = make_client(&base);
    let outcome = import_sql_spec(Some(&client), SQL_SCHEMA, true)
        .await
        .expect("enriched sql import");
    let blueprint = &outcome.blueprint;
    let customers = blueprint.resource("customers").expect("customers");
    assert_eq!(
        customers.description.as_deref(),
        Some("Customers of the coffee shop")
    );
    assert_eq!(customers.provenance, Provenance::AiInferred);
    let name = customers.field("name").expect("name");
    assert_eq!(
        name.description.as_deref(),
        Some("Display name used on receipts")
    );
    assert_eq!(name.provenance, Provenance::AiInferred);
    assert_eq!(
        customers.field("id").expect("id").provenance,
        Provenance::SchemaVerified
    );
    assert_eq!(customers.seed.len(), 2);
    assert_eq!(customers.seed_source, SeedSource::AiGenerated);
    let orders = blueprint.resource("orders").expect("orders");
    assert_eq!(
        orders.field("status").expect("status").provenance,
        Provenance::AiInferred
    );
    assert_eq!(orders.seed.len(), 2);
    assert_eq!(outcome.report.kind, "sql");
    assert!(outcome.report.inferred_items > 0);
    assert!(outcome.report.verified_items > 0);
    assert_eq!(
        outcome.report.ai_model.as_deref(),
        Some("accounts/fireworks/models/test-text")
    );
    assert!(outcome.report.ai_latency_ms.is_some());
}

#[tokio::test]
async fn notes_analysis_marks_everything_ai_inferred() {
    let (base, state) = spawn_mock(vec![MockReply::ok(base_blueprint_json())]).await;
    let client = make_client(&base);
    let outcome = analyze_notes(&client, "Build a shop API with customers and orders.")
        .await
        .expect("notes analysis");
    assert_eq!(outcome.blueprint.source.kind, SourceKind::Notes);
    assert_eq!(
        outcome.blueprint.source.ai_model.as_deref(),
        Some("accounts/fireworks/models/test-text")
    );
    assert!(outcome.blueprint.resources.iter().all(
        |r| r.provenance == Provenance::AiInferred && r.seed_source == SeedSource::AiGenerated
    ));
    assert_eq!(outcome.report.kind, "notes");
    assert_eq!(outcome.report.verified_items, 0);
    assert!(outcome.report.inferred_items > 0);
    {
        let requests = state.requests.lock().expect("lock");
        assert_eq!(
            requests[0]["model"],
            json!("accounts/fireworks/models/test-text")
        );
        assert!(
            requests[0]["messages"][1]["content"]
                .as_str()
                .is_some_and(|text| text.contains("shop API"))
        );
    }

    assert!(matches!(
        analyze_notes(&client, "   ").await,
        Err(AiError::InvalidInput(_))
    ));
    let mut unconfigured = config(&base);
    unconfigured.api_key.clear();
    let disabled = FireworksClient::new(unconfigured).expect("client");
    assert!(matches!(
        analyze_notes(&disabled, "text").await,
        Err(AiError::Disabled)
    ));
}

fn frontend_scan() -> ast_engine::ScanReport {
    let files = vec![
        (
            "src/api.ts".to_owned(),
            include_str!("../../ast-engine/tests/fixtures/api.ts").to_owned(),
        ),
        (
            "src/Widget.svelte".to_owned(),
            include_str!("../../ast-engine/tests/fixtures/Widget.svelte").to_owned(),
        ),
        (
            "src/ProductList.tsx".to_owned(),
            include_str!("../../ast-engine/tests/fixtures/component.tsx").to_owned(),
        ),
        (
            "src/legacy.js".to_owned(),
            include_str!("../../ast-engine/tests/fixtures/legacy.js").to_owned(),
        ),
    ];
    ast_engine::scan_files(&files)
}

#[test]
fn github_blueprint_from_scan_is_deterministic() {
    let scan = frontend_scan();
    let blueprint =
        build_blueprint_from_scan(&scan, "https://github.com/acme/shop").expect("blueprint");
    blueprint.validate().expect("valid");
    assert_eq!(blueprint.name, "shop API");
    assert_eq!(blueprint.source.kind, SourceKind::GithubRepo);
    let resource_names: Vec<&str> = blueprint
        .resources
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert!(resource_names.contains(&"users"));
    assert!(resource_names.contains(&"orders"));
    assert!(resource_names.contains(&"widgets"));

    let users = blueprint.resource("users").expect("users");
    assert_eq!(users.field("role").expect("role").ty, FieldType::Enum);
    assert_eq!(
        users.field("role").expect("role").enum_values,
        vec!["admin", "member", "guest"]
    );
    assert!(users.field("website_url").expect("website_url").ty == FieldType::Url);
    assert!(!users.field("website_url").expect("website_url").required);

    let ids: Vec<&str> = blueprint.endpoints.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"users.list"));
    assert!(ids.contains(&"users.get"));
    assert!(ids.contains(&"users.create"));
    assert!(ids.contains(&"users.update"));
    assert!(ids.contains(&"users.delete"));
    assert!(ids.contains(&"orders.create"));
    assert!(ids.contains(&"widgets.create"));
    assert!(!ids.contains(&"widgets.list"));
    let widget_custom = blueprint
        .endpoints
        .iter()
        .find(|e| e.path == "/widgets-api/items/{id}")
        .expect("custom widget item endpoint");
    assert!(widget_custom.id.starts_with("custom."));
    let items_custom = blueprint
        .endpoints
        .iter()
        .find(|e| e.action == core_types::Action::Custom && e.path == "/items")
        .expect("custom /items endpoint");
    assert!(items_custom.id.starts_with("custom."));
    assert!(
        blueprint
            .endpoints
            .iter()
            .all(|e| e.provenance == Provenance::SchemaVerified)
    );
    assert!(blueprint.resources.iter().all(|r| r.seed.is_empty()));

    assert!(matches!(
        build_blueprint_from_scan(
            &ast_engine::ScanReport::default(),
            "https://github.com/acme/shop"
        ),
        Err(AiError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn github_enrichment_merges_relations_screens_and_seed() {
    let scan = frontend_scan();
    let mut blueprint =
        build_blueprint_from_scan(&scan, "https://github.com/acme/shop").expect("blueprint");
    let enrichment = json!({
        "resources": [
            {
                "name": "users",
                "description": "People who use the storefront",
                "fields": [
                    { "name": "email", "description": "Primary contact email" },
                    { "name": "role", "description": "Permission level" }
                ],
                "seed": [
                    { "id": 1, "email": "ava.mercer@example.com", "website_url": "https://ava.example.com", "role": "admin", "createdAt": "2026-01-02T03:04:05Z", "bio": null, "active": true, "settings": {} },
                    { "id": 2, "email": "noah.fields@example.org", "role": "member", "createdAt": "2026-02-03T04:05:06Z", "bio": "Regular shopper", "active": true, "settings": { "theme": "dark" } }
                ]
            },
            {
                "name": "orders",
                "description": "Orders placed by users",
                "fields": [
                    { "name": "userId", "description": "User who placed the order", "references": { "resource": "users", "field": "id" } },
                    { "name": "status", "description": "Fulfilment state" }
                ],
                "seed": [
                    { "id": 1, "userId": 1, "status": "paid", "total": 42.5 },
                    { "id": 2, "userId": 2, "status": "pending", "total": 10.0 }
                ]
            }
        ],
        "screens": [
            { "id": "checkout", "name": "Checkout", "description": "Place an order", "endpoint_ids": ["orders.list", "orders.create", "users.get", "does.not.exist"] }
        ]
    });
    let (base, _state) = spawn_mock(vec![MockReply::ok(enrichment)]).await;
    let client = make_client(&base);
    let mut warnings = Vec::new();
    let meta = enrich_github_blueprint(&client, &mut blueprint, &scan, &mut warnings)
        .await
        .expect("enrichment");
    assert_eq!(meta.model, "accounts/fireworks/models/test-text");
    blueprint.validate().expect("valid after enrichment");

    let orders = blueprint.resource("orders").expect("orders");
    let user_id = orders.field("userId").expect("userId");
    assert_eq!(
        user_id
            .references
            .as_ref()
            .map(|r| (r.resource.as_str(), r.field.as_str())),
        Some(("users", "id"))
    );
    assert_eq!(user_id.provenance, Provenance::AiInferred);
    assert_eq!(orders.seed.len(), 2);
    assert_eq!(orders.seed_source, SeedSource::AiGenerated);
    let users = blueprint.resource("users").expect("users");
    assert_eq!(users.seed.len(), 2);
    assert_eq!(
        users.field("email").expect("email").provenance,
        Provenance::AiInferred
    );
    assert_eq!(blueprint.screens.len(), 1);
    assert_eq!(blueprint.screens[0].id, "checkout");
    assert_eq!(blueprint.screens[0].provenance, Provenance::AiInferred);
    assert!(
        !blueprint.screens[0]
            .endpoint_ids
            .contains(&"does.not.exist".to_owned())
    );
    assert!(
        blueprint
            .endpoints
            .iter()
            .all(|e| e.provenance == Provenance::SchemaVerified)
    );
}

fn revised_blueprint_json() -> Value {
    let mut value = base_blueprint_json();
    value["resources"][0]["fields"]
        .as_array_mut()
        .expect("fields")
        .push(json!({
            "name": "loyalty_points",
            "type": "integer",
            "required": false,
            "nullable": false,
            "read_only": false,
            "unique": false,
            "default": 0,
            "description": "Points earned on past orders",
            "provenance": "schema_verified"
        }));
    value["endpoints"][0]["summary"] = json!("List every customer");
    value["screens"]
        .as_array_mut()
        .expect("screens")
        .push(json!({
            "id": "loyalty",
            "name": "Loyalty",
            "endpoint_ids": ["customers.list"],
            "provenance": "user_edited"
        }));
    value
}

#[tokio::test]
async fn revision_applies_diff_and_marks_changes() {
    let current = base_blueprint();
    let (base, state) = spawn_mock(vec![MockReply::ok(revised_blueprint_json())]).await;
    let client = make_client(&base);
    let outcome = revise_blueprint(
        &client,
        &current,
        "Add loyalty points to customers and a loyalty screen",
    )
    .await
    .expect("revision");
    assert_eq!(outcome.blueprint.source.kind, SourceKind::Preset);
    assert_eq!(
        outcome.blueprint.source.ai_model.as_deref(),
        Some("accounts/fireworks/models/test-text")
    );
    let customers = outcome.blueprint.resource("customers").expect("customers");
    let points = customers.field("loyalty_points").expect("new field");
    assert_eq!(points.provenance, Provenance::AiInferred);
    assert_eq!(
        customers.field("id").expect("id").provenance,
        Provenance::SchemaVerified
    );
    let list = outcome.blueprint.endpoint("customers.list").expect("list");
    assert_eq!(list.summary, "List every customer");
    assert_eq!(list.provenance, Provenance::AiInferred);
    assert_eq!(
        outcome
            .blueprint
            .endpoint("customers.get")
            .expect("get")
            .provenance,
        Provenance::SchemaVerified
    );
    let loyalty = outcome
        .blueprint
        .screens
        .iter()
        .find(|screen| screen.id == "loyalty")
        .expect("loyalty screen");
    assert_eq!(loyalty.provenance, Provenance::AiInferred);

    assert!(
        outcome
            .diff
            .added
            .contains(&"field customers.loyalty_points".to_owned())
    );
    assert!(outcome.diff.added.contains(&"screen loyalty".to_owned()));
    assert!(
        outcome
            .diff
            .changed
            .contains(&"endpoint customers.list".to_owned())
    );
    assert!(outcome.diff.removed.is_empty());
    assert!(outcome.summary.contains("loyalty_points"));
    assert_eq!(outcome.model, "accounts/fireworks/models/test-text");
    assert!(outcome.latency_ms < 10_000);

    {
        let requests = state.requests.lock().expect("lock");
        let prompt = requests[0]["messages"][1]["content"]
            .as_str()
            .expect("content");
        assert!(prompt.contains("loyalty points"));
        assert!(prompt.contains("Shop API"));
    }

    let mut unconfigured = config(&base);
    unconfigured.api_key.clear();
    let disabled = FireworksClient::new(unconfigured).expect("client");
    assert!(matches!(
        revise_blueprint(&disabled, &current, "change something").await,
        Err(AiError::Disabled)
    ));
    assert!(matches!(
        revise_blueprint(&client, &current, "  ").await,
        Err(AiError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn revision_retries_once_on_invalid_output() {
    let current = base_blueprint();
    let mut invalid = revised_blueprint_json();
    invalid["endpoints"][0]["path"] = json!("/wrong");
    let (base, state) =
        spawn_mock(vec![MockReply::ok(invalid.clone()), MockReply::ok(invalid)]).await;
    let client = make_client(&base);
    let error = revise_blueprint(&client, &current, "Add loyalty points")
        .await
        .expect_err("still invalid after retry");
    assert!(matches!(error, AiError::Validation(_)), "{error:?}");
    assert_eq!(state.requests.lock().expect("lock").len(), 2);

    let mut invalid = revised_blueprint_json();
    invalid["endpoints"][0]["path"] = json!("/wrong");
    let (base, state) = spawn_mock(vec![
        MockReply::ok(invalid),
        MockReply::ok(revised_blueprint_json()),
    ])
    .await;
    let outcome = revise_blueprint(&make_client(&base), &current, "Add loyalty points")
        .await
        .expect("retry succeeds");
    assert!(
        outcome
            .diff
            .added
            .contains(&"field customers.loyalty_points".to_owned())
    );
    assert_eq!(state.requests.lock().expect("lock").len(), 2);
}

#[test]
fn diff_blueprints_reports_added_removed_and_changed() {
    let old = base_blueprint();
    let unchanged = diff_blueprints(&old, &old);
    assert!(unchanged.added.is_empty());
    assert!(unchanged.removed.is_empty());
    assert!(unchanged.changed.is_empty());
    assert!(unchanged.summary.is_empty());

    let mut new = old.clone();
    new.resources[0].fields.push(core_types::Field {
        name: "loyalty_points".to_owned(),
        ty: FieldType::Integer,
        required: false,
        nullable: false,
        read_only: false,
        unique: false,
        enum_values: Vec::new(),
        min: None,
        max: None,
        max_length: None,
        default: Some(json!(0)),
        references: None,
        description: None,
        provenance: Provenance::AiInferred,
        source_ref: None,
    });
    new.endpoints
        .retain(|endpoint| endpoint.id != "customers.delete");
    new.resources[1].description = Some("Changed description".to_owned());
    new.screens[0].endpoint_ids.push("orders.get".to_owned());
    let diff = diff_blueprints(&old, &new);
    assert_eq!(
        diff.added,
        vec!["field customers.loyalty_points".to_owned()]
    );
    assert_eq!(diff.removed, vec!["endpoint customers.delete".to_owned()]);
    assert_eq!(
        diff.changed,
        vec!["resource orders".to_owned(), "screen home".to_owned()]
    );
    assert_eq!(
        diff.summary,
        "field customers.loyalty_points; endpoint customers.delete; resource orders; screen home"
    );
    assert_eq!(diff, diff_blueprints(&old, &new));
}

#[test]
fn github_blueprint_derives_resources_from_paths_when_no_types_exist() {
    let source = r#"
        export const listArticles = () => fetch('/api/articles');
        export const getArticle = (slug) => fetch(`/api/articles/${slug}`);
        export const login = (body) => fetch('/api/users/login', { method: 'POST', body });
    "#;
    let scan = ast_engine::scan_files(&[("src/lib/api.js".to_owned(), source.to_owned())]);
    assert!(scan.types.is_empty());
    let blueprint =
        build_blueprint_from_scan(&scan, "https://github.com/acme/blog").expect("blueprint");
    let names: Vec<&str> = blueprint
        .resources
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert!(names.contains(&"articles"), "resources: {names:?}");
    assert!(blueprint.endpoints.iter().any(|e| e.id == "articles.list"));
}

#[test]
fn github_blueprint_caps_resources_for_large_repos() {
    let mut source = String::new();
    for index in 0..40 {
        source.push_str(&format!(
            "export interface Model{index} {{ id: number; name: string; }}\n"
        ));
    }
    source.push_str("export const load = () => fetch('/api/model5s');\n");
    let scan = ast_engine::scan_files(&[("src/types.ts".to_owned(), source)]);
    assert!(scan.types.len() > core_types::MAX_RESOURCES);
    let blueprint =
        build_blueprint_from_scan(&scan, "https://github.com/acme/big").expect("blueprint");
    assert_eq!(blueprint.resources.len(), core_types::MAX_RESOURCES);
    assert!(blueprint.resources.iter().any(|r| r.name == "model5s"));
}
