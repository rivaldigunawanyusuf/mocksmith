use axum::http::HeaderMap;
use core_types::ProjectBlueprint;
use mcp_server::{handle_post, tools_for_blueprint};
use mock_router::{AppState, RouterConfig};
use serde_json::{Value, json};
use sqlx::PgPool;
use storage::projects::NewProject;

fn blueprint_json() -> Value {
    json!({
        "schema_version": 1,
        "name": "Shop API",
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
                    { "id": 2, "customer_id": 2, "status": "pending", "total": 10, "notes": null }
                ],
                "seed_source": "fixture",
                "provenance": "schema_verified"
            }
        ],
        "endpoints": [
            { "id": "customers.list", "method": "GET", "path": "/customers", "resource": "customers", "action": "list", "summary": "List customers", "provenance": "schema_verified" },
            { "id": "customers.create", "method": "POST", "path": "/customers", "resource": "customers", "action": "create", "summary": "Create customer", "provenance": "schema_verified" },
            { "id": "orders.list", "method": "GET", "path": "/orders", "resource": "orders", "action": "list", "summary": "List orders", "provenance": "schema_verified" },
            { "id": "orders.get", "method": "GET", "path": "/orders/{id}", "resource": "orders", "action": "get", "summary": "Get order", "provenance": "schema_verified" },
            { "id": "orders.create", "method": "POST", "path": "/orders", "resource": "orders", "action": "create", "summary": "Create order", "provenance": "schema_verified" },
            { "id": "orders.delete", "method": "DELETE", "path": "/orders/{id}", "resource": "orders", "action": "delete", "summary": "Delete order", "provenance": "schema_verified" }
        ],
        "screens": [
            { "id": "home", "name": "Home", "endpoint_ids": ["orders.list", "orders.get"], "provenance": "user_edited" }
        ]
    })
}

fn blueprint() -> ProjectBlueprint {
    let blueprint: ProjectBlueprint =
        serde_json::from_value(blueprint_json()).expect("deserializes");
    blueprint.validate().expect("valid");
    blueprint
}

const PROJECT_ID: &str = "proj00000001";
const PUBLIC_ORIGIN: &str = "http://localhost:8080";

async fn setup(pool: &PgPool) -> AppState {
    storage::migrate(pool).await.expect("migrations");
    storage::projects::create_project(
        pool,
        NewProject {
            id: PROJECT_ID.to_owned(),
            name: "Shop API".to_owned(),
            owner_token_hash: "hash".to_owned(),
            jwt_secret: vec![9u8; 32],
            blueprint: blueprint(),
            ttl: time::Duration::hours(72),
        },
    )
    .await
    .expect("project created");
    AppState::new(
        pool.clone(),
        RouterConfig {
            ip_hash_salt: "test-salt".to_owned(),
            ..RouterConfig::default()
        },
    )
}

async fn rpc(state: &AppState, headers: &HeaderMap, message: &Value) -> mcp_server::McpResponse {
    let body = serde_json::to_vec(message).expect("serialize");
    handle_post(state, PUBLIC_ORIGIN, PROJECT_ID, headers, &body).await
}

async fn call(state: &AppState, method: &str, params: Value) -> Value {
    let response = rpc(
        state,
        &HeaderMap::new(),
        &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
    )
    .await;
    assert_eq!(response.status, 200);
    response.body.expect("body")
}

async fn call_tool(state: &AppState, name: &str, arguments: Value) -> Value {
    let response = call(
        state,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
    .await;
    response["result"].clone()
}

fn structured(result: &Value) -> &Value {
    assert_eq!(result["isError"], json!(false), "{result}");
    &result["structuredContent"]
}

fn error_text(result: &Value) -> String {
    assert_eq!(result["isError"], json!(true), "{result}");
    result["content"][0]["text"]
        .as_str()
        .expect("error text")
        .to_owned()
}

#[sqlx::test]
async fn initialize_lists_tools_and_rejects_bad_requests(pool: PgPool) {
    let state = setup(&pool).await;
    let headers = HeaderMap::new();

    let init = rpc(
        &state,
        &headers,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    )
    .await;
    assert_eq!(init.status, 200);
    let body = init.body.expect("body");
    assert_eq!(body["jsonrpc"], json!("2.0"));
    assert_eq!(body["id"], json!(1));
    assert_eq!(body["result"]["protocolVersion"], json!("2026-07-28"));
    assert_eq!(body["result"]["serverInfo"]["name"], json!("mocksmith"));
    assert!(
        body["result"]["instructions"]
            .as_str()
            .is_some_and(|text| text.contains("reset_sandbox"))
    );
    assert_eq!(
        body["result"]["capabilities"]["tools"]["listChanged"],
        json!(false)
    );

    let discover = rpc(
        &state,
        &headers,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "server/discover" }),
    )
    .await;
    assert_eq!(
        discover.body.expect("body")["result"]["protocolVersion"],
        json!("2026-07-28")
    );

    let ping = rpc(
        &state,
        &headers,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
    )
    .await;
    assert_eq!(ping.body.expect("body")["result"], json!({}));

    let tools = call(&state, "tools/list", json!({})).await;
    let tools = tools["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("name"))
        .collect();
    assert_eq!(
        names,
        vec![
            "describe_api",
            "list_records",
            "get_record",
            "create_record",
            "update_record",
            "delete_record",
            "reset_sandbox"
        ]
    );
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], json!("object"), "{tool}");
        assert_eq!(tool["annotations"]["openWorldHint"], json!(false));
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
    }
    let list_records = tools
        .iter()
        .find(|tool| tool["name"] == "list_records")
        .expect("list_records");
    assert_eq!(
        list_records["inputSchema"]["properties"]["resource"]["enum"],
        json!(["customers", "orders"])
    );
    let delete_record = tools
        .iter()
        .find(|tool| tool["name"] == "delete_record")
        .expect("delete_record");
    assert_eq!(delete_record["annotations"]["destructiveHint"], json!(true));
    let describe = tools
        .iter()
        .find(|tool| tool["name"] == "describe_api")
        .expect("describe_api");
    assert_eq!(describe["annotations"]["readOnlyHint"], json!(true));

    // Notifications get 202 and no body.
    let notification = rpc(
        &state,
        &headers,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(notification.status, 202);
    assert!(notification.body.is_none());

    // Unknown method and unknown tool are JSON-RPC errors.
    let unknown_method = rpc(
        &state,
        &headers,
        &json!({ "jsonrpc": "2.0", "id": 4, "method": "prompts/list" }),
    )
    .await
    .body
    .expect("body");
    assert_eq!(unknown_method["error"]["code"], json!(-32601));
    let unknown_tool = rpc(
        &state,
        &headers,
        &json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "drop_tables" } }),
    )
    .await
    .body
    .expect("body");
    assert_eq!(unknown_tool["error"]["code"], json!(-32602));

    // Malformed JSON and non-object messages.
    let parse_error = handle_post(&state, PUBLIC_ORIGIN, PROJECT_ID, &headers, b"{nope").await;
    assert_eq!(
        parse_error.body.expect("body")["error"]["code"],
        json!(-32700)
    );
    let invalid = handle_post(&state, PUBLIC_ORIGIN, PROJECT_ID, &headers, b"[1,2]").await;
    assert_eq!(invalid.body.expect("body")["error"]["code"], json!(-32600));

    // Origin check: browser origins other than the public origin are rejected.
    let mut bad_headers = HeaderMap::new();
    bad_headers.insert("origin", "https://evil.example".parse().expect("header"));
    let rejected = rpc(
        &state,
        &bad_headers,
        &json!({ "jsonrpc": "2.0", "id": 6, "method": "ping" }),
    )
    .await;
    assert_eq!(rejected.status, 403);
    assert_eq!(rejected.body.expect("body")["code"], json!("forbidden"));

    let mut good_headers = HeaderMap::new();
    good_headers.insert("origin", PUBLIC_ORIGIN_HEADER.parse().expect("header"));
    let allowed = rpc(
        &state,
        &good_headers,
        &json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" }),
    )
    .await;
    assert_eq!(allowed.status, 200);

    // Unknown project → 404 problem.
    let missing = handle_post(
        &state,
        PUBLIC_ORIGIN,
        "projmissing1",
        &headers,
        br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
    )
    .await;
    assert_eq!(missing.status, 404);
    assert_eq!(
        missing.body.expect("body")["code"],
        json!("project_not_found")
    );
}

const PUBLIC_ORIGIN_HEADER: &str = "http://localhost:8080";

#[test]
fn tool_catalog_is_deterministic() {
    let blueprint = blueprint();
    assert_eq!(
        tools_for_blueprint(&blueprint),
        tools_for_blueprint(&blueprint)
    );
    assert_eq!(tools_for_blueprint(&blueprint).len(), 7);
}

#[sqlx::test]
async fn tools_describe_list_and_get_records(pool: PgPool) {
    let state = setup(&pool).await;

    let described = call_tool(&state, "describe_api", json!({})).await;
    let data = structured(&described);
    assert_eq!(data["name"], json!("Shop API"));
    assert_eq!(data["auth"]["enabled"], json!(false));
    let resources = data["resources"].as_array().expect("resources");
    assert_eq!(resources.len(), 2);
    assert_eq!(resources[0]["name"], json!("customers"));
    assert_eq!(resources[0]["record_count"], json!(2));
    assert_eq!(resources[1]["fields"].as_array().map(Vec::len), Some(5));
    assert_eq!(data["endpoints"].as_array().map(Vec::len), Some(6));
    assert_eq!(data["screens"][0]["id"], json!("home"));

    let listed = call_tool(
        &state,
        "list_records",
        json!({ "resource": "orders", "page": 1, "limit": 1, "sort": "-total" }),
    )
    .await;
    let page = structured(&listed);
    assert_eq!(
        page["meta"],
        json!({ "page": 1, "limit": 1, "total": 2, "total_pages": 2 })
    );
    assert_eq!(page["data"][0]["id"], json!(1));

    let filtered = call_tool(
        &state,
        "list_records",
        json!({ "resource": "orders", "filters": { "status": "pending" } }),
    )
    .await;
    let filtered = structured(&filtered);
    assert_eq!(filtered["meta"]["total"], json!(1));
    assert_eq!(filtered["data"][0]["id"], json!(2));

    let searched = call_tool(
        &state,
        "list_records",
        json!({ "resource": "customers", "search": "AVA" }),
    )
    .await;
    let searched = structured(&searched);
    assert_eq!(searched["meta"]["total"], json!(1));
    assert_eq!(searched["data"][0]["email"], json!("ava@example.com"));

    let unknown = call_tool(&state, "list_records", json!({ "resource": "ghosts" })).await;
    assert!(error_text(&unknown).contains("route_not_found"));

    let bad_filter = call_tool(
        &state,
        "list_records",
        json!({ "resource": "orders", "filters": { "bogus": "1" } }),
    )
    .await;
    assert!(error_text(&bad_filter).contains("validation_failed"));

    let fetched = call_tool(
        &state,
        "get_record",
        json!({ "resource": "orders", "id": 1 }),
    )
    .await;
    let order = structured(&fetched);
    assert_eq!(order["status"], json!("paid"));
    assert_eq!(order["total"], json!(42.5));

    let missing = call_tool(
        &state,
        "get_record",
        json!({ "resource": "orders", "id": 99 }),
    )
    .await;
    assert!(error_text(&missing).contains("record_not_found"));
}

#[sqlx::test]
async fn tools_create_update_delete_reset_and_emit_mcp_events(pool: PgPool) {
    let state = setup(&pool).await;
    let mut receiver = state.events.subscribe(PROJECT_ID);

    let created = call_tool(
        &state,
        "create_record",
        json!({ "resource": "orders", "data": { "customer_id": 1, "status": "paid", "total": 12.5 } }),
    )
    .await;
    let order = structured(&created);
    assert_eq!(order["id"], json!(3));
    assert_eq!(order["notes"], Value::Null);

    // Both a records_changed and a request event are broadcast with origin mcp.
    let mut saw_records_changed = false;
    let mut saw_request = false;
    for _ in 0..2 {
        let event = receiver.try_recv().expect("mcp event");
        match event {
            core_types::SseEvent::RecordsChanged(change) => {
                assert_eq!(change.origin, core_types::Origin::Mcp);
                assert_eq!(change.resource, "orders");
                assert_eq!(change.op, core_types::RecordOp::Create);
                saw_records_changed = true;
            }
            core_types::SseEvent::Request(request) => {
                assert_eq!(request.origin, core_types::Origin::Mcp);
                assert_eq!(request.endpoint_id, "mcp.create_record");
                assert_eq!(request.resource.as_deref(), Some("orders"));
                assert_eq!(request.screen_ids, vec!["home".to_owned()]);
                saw_request = true;
            }
            other => panic!("unexpected event {other:?}"),
        }
    }
    assert!(saw_records_changed && saw_request);

    let bad_reference = call_tool(
        &state,
        "create_record",
        json!({ "resource": "orders", "data": { "customer_id": 999, "status": "paid", "total": 1 } }),
    )
    .await;
    assert!(error_text(&bad_reference).contains("reference_not_found"));

    let invalid = call_tool(
        &state,
        "create_record",
        json!({ "resource": "orders", "data": { "customer_id": 1, "status": "bogus", "total": -1 } }),
    )
    .await;
    let text = error_text(&invalid);
    assert!(text.contains("validation_failed"));
    assert!(text.contains("\"status\""));
    assert!(text.contains("\"total\""));

    let updated = call_tool(
        &state,
        "update_record",
        json!({ "resource": "orders", "id": 3, "data": { "status": "shipped" } }),
    )
    .await;
    let updated = structured(&updated);
    assert_eq!(updated["status"], json!("shipped"));
    assert_eq!(updated["total"], json!(12.5));

    let referenced = call_tool(
        &state,
        "delete_record",
        json!({ "resource": "customers", "id": 1 }),
    )
    .await;
    assert!(error_text(&referenced).contains("referenced_by"));

    let deleted = call_tool(
        &state,
        "delete_record",
        json!({ "resource": "orders", "id": 3 }),
    )
    .await;
    assert_eq!(structured(&deleted)["deleted"], json!(true));
    let gone = call_tool(
        &state,
        "get_record",
        json!({ "resource": "orders", "id": 3 }),
    )
    .await;
    assert!(error_text(&gone).contains("record_not_found"));

    let reset = call_tool(&state, "reset_sandbox", json!({})).await;
    assert_eq!(
        structured(&reset)["resources"],
        json!({ "customers": 2, "orders": 2 })
    );
    let listed = call_tool(&state, "list_records", json!({ "resource": "orders" })).await;
    assert_eq!(structured(&listed)["meta"]["total"], json!(2));

    // MCP calls are persisted in request logs with origin mcp.
    let logs = storage::logs::list_request_logs(&pool, PROJECT_ID, Some(50), None)
        .await
        .expect("logs");
    assert!(
        logs.iter()
            .all(|entry| entry.origin == core_types::Origin::Mcp)
    );
    assert!(
        logs.iter()
            .any(|entry| entry.endpoint_id.as_deref() == Some("mcp.create_record"))
    );
    assert!(
        logs.iter()
            .any(|entry| entry.endpoint_id.as_deref() == Some("mcp.reset_sandbox"))
    );
}
