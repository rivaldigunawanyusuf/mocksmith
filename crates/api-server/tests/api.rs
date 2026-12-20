mod common;

use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request};
use common::*;
use core_types::{ChaosEffect, ErrorCode, VersionAuthor};
use serde_json::{Value, json};
use sqlx::PgPool;

#[sqlx::test]
async fn healthz_reports_db_ok(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let response = send(&app.app, plain_request(Method::GET, "/healthz")).await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    assert_eq!(body["status"], json!("ok"));
    assert_eq!(body["db"], json!("ok"));
    assert!(body["version"].is_string());
}

#[sqlx::test]
async fn management_requires_owner_cookie_and_origin(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let uri = format!("/api/projects/{}", app.project_id);

    let response = send(&app.app, plain_request(Method::GET, &uri)).await;
    assert_eq!(response.status(), 401);
    assert_eq!(json_of(response).await["code"], json!("unauthorized"));

    let wrong = format!("ms_owner_{}=wrong-token", app.project_id);
    let response = send(&app.app, owner_request(Method::GET, &uri, &wrong, None)).await;
    assert_eq!(response.status(), 401);

    let response = send(
        &app.app,
        owner_request(Method::GET, &uri, &app.cookie, None),
    )
    .await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    assert_eq!(body["project"]["id"], json!(app.project_id));
    assert_eq!(body["project"]["current_version"], json!(1));
    assert_eq!(
        body["urls"]["base_url"],
        json!(format!("http://localhost:8080/api/m/{}", app.project_id))
    );
    assert_eq!(
        body["urls"]["mcp_url"],
        json!(format!("http://localhost:8080/api/mcp/{}", app.project_id))
    );
    assert_eq!(
        body["blueprint"]["resources"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(body["chaos"], json!({}));

    // State-changing requests require the configured Origin.
    let chaos_uri = format!("/api/projects/{}/chaos", app.project_id);
    let request = Request::builder()
        .method(Method::DELETE)
        .uri(&chaos_uri)
        .header("cookie", &app.cookie)
        .body(Body::empty())
        .expect("request");
    let response = send(&app.app, request).await;
    assert_eq!(response.status(), 403);
    assert_eq!(json_of(response).await["code"], json!("forbidden"));

    // PATCH renames the project; empty names are rejected.
    let response = app
        .owner(Method::PATCH, "", Some(&json!({ "name": "Renamed API" })))
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        json_of(response).await["project"]["name"],
        json!("Renamed API")
    );
    let response = app
        .owner(Method::PATCH, "", Some(&json!({ "name": "  " })))
        .await;
    assert_eq!(response.status(), 422);
}

#[sqlx::test]
async fn crud_round_trip_persists_and_enforces_constraints(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;

    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("2"));
    assert_eq_headers(&response);
    let body = json_of(response).await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        body["meta"],
        json!({ "page": 1, "limit": 20, "total": 2, "total_pages": 1 })
    );

    // Create fills the server-managed id and created_at timestamp.
    let response = app
        .mock(
            Method::POST,
            "/customers",
            Some(&json!({ "name": "Maya Stone", "email": "maya@example.com" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 201);
    let location = header(&response, "location").expect("location header");
    assert!(location.ends_with("/customers/3"), "{location}");
    let created = json_of(response).await;
    assert_eq!(created["id"], json!(3));
    assert_eq!(created["name"], json!("Maya Stone"));
    assert!(
        created["created_at"]
            .as_str()
            .is_some_and(|value| value.ends_with('Z'))
    );

    // Unique fields reject duplicates with 409.
    let response = app
        .mock(
            Method::POST,
            "/customers",
            Some(&json!({ "name": "Other", "email": "ava@example.com" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 409);
    assert_eq!(json_of(response).await["code"], json!("unique_violation"));

    // Create order.
    let response = app
        .mock(
            Method::POST,
            "/orders",
            Some(&json!({ "customer_id": 1, "status": "paid", "total": 25.5 })),
            None,
        )
        .await;
    assert_eq!(response.status(), 201);
    let order = json_of(response).await;
    assert_eq!(order["id"], json!(3));
    assert_eq!(order["notes"], Value::Null);

    // Read.
    let response = app.mock(Method::GET, "/orders/3", None, None).await;
    assert_eq!(response.status(), 200);
    assert_eq!(json_of(response).await["total"], json!(25.5));

    // Partial update keeps untouched fields.
    let response = app
        .mock(
            Method::PATCH,
            "/orders/3",
            Some(&json!({ "status": "shipped" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 200);
    let patched = json_of(response).await;
    assert_eq!(patched["status"], json!("shipped"));
    assert_eq!(patched["total"], json!(25.5));
    assert_eq!(patched["customer_id"], json!(1));

    // Full replace validates every required field.
    let response = app
        .mock(
            Method::PUT,
            "/orders/3",
            Some(&json!({
                "customer_id": 2,
                "status": "pending",
                "total": 7.25,
                "notes": "replaced"
            })),
            None,
        )
        .await;
    assert_eq!(response.status(), 200);
    let replaced = json_of(response).await;
    assert_eq!(replaced["customer_id"], json!(2));
    assert_eq!(replaced["notes"], json!("replaced"));

    let stored = storage::records::get_record(&app.pool, &app.project_id, "orders", "3")
        .await
        .expect("record query")
        .expect("record exists");
    assert_eq!(stored.data["status"], json!("pending"));

    // Foreign keys must exist.
    let response = app
        .mock(
            Method::POST,
            "/orders",
            Some(&json!({ "customer_id": 999, "status": "paid", "total": 1 })),
            None,
        )
        .await;
    assert_eq!(response.status(), 422);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("reference_not_found"));
    assert_eq!(body["errors"][0]["field"], json!("customer_id"));
    assert_eq!(body["errors"][0]["code"], json!("reference_not_found"));

    // Deleting a referenced record is refused.
    let response = app.mock(Method::DELETE, "/customers/1", None, None).await;
    assert_eq!(response.status(), 409);
    assert_eq!(json_of(response).await["code"], json!("referenced_by"));

    // Delete then confirm 404.
    let response = app.mock(Method::DELETE, "/orders/3", None, None).await;
    assert_eq!(response.status(), 204);
    let response = app.mock(Method::GET, "/orders/3", None, None).await;
    assert_eq!(response.status(), 404);
    assert_eq!(json_of(response).await["code"], json!("record_not_found"));

    // Custom endpoints return their configured body.
    let response = app.mock(Method::GET, "/health", None, None).await;
    assert_eq!(response.status(), 200);
    assert_eq!(json_of(response).await, json!({ "ok": true }));
}

fn assert_eq_headers(response: &axum::http::Response<Body>) {
    assert!(header(response, "server-timing").is_some_and(|value| value.starts_with("app;dur=")));
    assert_eq!(
        header(response, "x-mocksmith-endpoint").as_deref(),
        Some("orders.list")
    );
    assert_eq!(
        header(response, "x-mocksmith-version").as_deref(),
        Some("1")
    );
    assert_eq!(
        header(response, "access-control-allow-origin").as_deref(),
        Some("*")
    );
    assert_eq!(
        header(response, "cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(
        header(response, "x-content-type-options").as_deref(),
        Some("nosniff")
    );
}

#[sqlx::test]
async fn list_supports_pagination_search_sort_and_filters(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    for (customer_id, status, total) in [
        (1, "paid", 50.0),
        (2, "pending", 5.0),
        (1, "shipped", 100.0),
        (2, "paid", 20.0),
    ] {
        let response = app
            .mock(
                Method::POST,
                "/orders",
                Some(&json!({ "customer_id": customer_id, "status": status, "total": total })),
                None,
            )
            .await;
        assert_eq!(response.status(), 201);
    }

    let response = app
        .mock(
            Method::GET,
            "/orders?page=1&limit=2&sort=-total",
            None,
            None,
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("6"));
    let body = json_of(response).await;
    assert_eq!(
        body["meta"],
        json!({ "page": 1, "limit": 2, "total": 6, "total_pages": 3 })
    );
    assert_eq!(ids_of(&body), vec![5, 3]);

    let body = json_of(
        app.mock(
            Method::GET,
            "/orders?page=3&limit=2&sort=-total",
            None,
            None,
        )
        .await,
    )
    .await;
    assert_eq!(ids_of(&body), vec![2, 4]);

    // Case-insensitive search over string fields.
    let response = app
        .mock(Method::GET, "/customers?search=AVA", None, None)
        .await;
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("1"));
    let body = json_of(response).await;
    assert_eq!(body["data"][0]["email"], json!("ava@example.com"));

    // Typed filters combine with AND.
    let response = app
        .mock(Method::GET, "/orders?status=paid&customer_id=1", None, None)
        .await;
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("2"));

    let body = json_of(
        app.mock(Method::GET, "/customers?sort=name", None, None)
            .await,
    )
    .await;
    let names: Vec<&str> = body["data"]
        .as_array()
        .expect("data")
        .iter()
        .map(|row| row["name"].as_str().expect("name"))
        .collect();
    assert_eq!(names, vec!["Ava Mercer", "Noah Fields"]);

    // Limits clamp to 100.
    let body = json_of(app.mock(Method::GET, "/orders?limit=500", None, None).await).await;
    assert_eq!(body["meta"]["limit"], json!(100));

    let response = app.mock(Method::GET, "/orders?page=0", None, None).await;
    assert_eq!(response.status(), 422);
    assert_eq!(json_of(response).await["errors"][0]["field"], json!("page"));

    let response = app.mock(Method::GET, "/orders?bogus=1", None, None).await;
    assert_eq!(response.status(), 422);
    assert_eq!(
        json_of(response).await["errors"][0]["code"],
        json!("unknown_field")
    );

    let response = app.mock(Method::GET, "/orders?sort=nope", None, None).await;
    assert_eq!(response.status(), 422);
}

fn ids_of(body: &Value) -> Vec<i64> {
    body["data"]
        .as_array()
        .expect("data")
        .iter()
        .map(|row| row["id"].as_i64().expect("id"))
        .collect()
}

#[sqlx::test]
async fn bare_array_list_returns_only_rows(pool: PgPool) {
    let app = setup(&pool, bare_array_blueprint()).await;
    let response = app.mock(Method::GET, "/customers", None, None).await;
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("2"));
    let body = json_of(response).await;
    assert!(body.is_array());
    assert_eq!(body.as_array().map(Vec::len), Some(2));
}

#[sqlx::test]
async fn validation_returns_field_level_422_and_guards_sizes(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;

    let response = app
        .mock(
            Method::POST,
            "/orders",
            Some(&json!({
                "customer_id": "abc",
                "status": "bogus",
                "total": -5,
                "extra": true
            })),
            None,
        )
        .await;
    assert_eq!(response.status(), 422);
    assert_eq!(
        header(&response, "content-type").as_deref(),
        Some("application/problem+json")
    );
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("validation_failed"));
    assert_eq!(body["status"], json!(422));
    assert_eq!(body["detail"], json!("4 fields are invalid"));
    let pairs: Vec<(String, String)> = body["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .map(|error| {
            (
                error["field"].as_str().unwrap_or_default().to_owned(),
                error["code"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert!(pairs.contains(&("customer_id".to_owned(), "type".to_owned())));
    assert!(pairs.contains(&("status".to_owned(), "enum".to_owned())));
    assert!(pairs.contains(&("total".to_owned(), "min".to_owned())));
    assert!(pairs.contains(&("extra".to_owned(), "unknown_field".to_owned())));

    // Missing required fields are all reported.
    let body = json_of(
        app.mock(Method::POST, "/orders", Some(&json!({})), None)
            .await,
    )
    .await;
    assert_eq!(body["errors"].as_array().map(Vec::len), Some(3));

    // Malformed JSON → 400.
    let uri = app.mock_uri("/orders");
    let request = Request::builder()
        .method(Method::POST)
        .uri(&uri)
        .header("content-type", "application/json")
        .body(Body::from("{not json"))
        .expect("request");
    let response = send(&app.app, attach_ip(request, "203.0.113.50")).await;
    assert_eq!(response.status(), 400);
    assert_eq!(json_of(response).await["code"], json!("input_unparseable"));

    // Wrong content type → 415.
    let request = Request::builder()
        .method(Method::POST)
        .uri(&uri)
        .header("content-type", "text/plain")
        .body(Body::from("hello"))
        .expect("request");
    let response = send(&app.app, attach_ip(request, "203.0.113.51")).await;
    assert_eq!(response.status(), 415);
    assert_eq!(
        json_of(response).await["code"],
        json!("unsupported_media_type")
    );

    // Missing body → 422.
    let response = app.mock(Method::POST, "/orders", None, None).await;
    assert_eq!(response.status(), 422);

    // Oversized body → 413.
    let big = json!({ "notes": "x".repeat(300 * 1024) });
    let response = app.mock(Method::POST, "/orders", Some(&big), None).await;
    assert_eq!(response.status(), 413);
    assert_eq!(json_of(response).await["code"], json!("payload_too_large"));

    // Long query → 414.
    let long_query = format!("/orders?search={}", "a".repeat(2100));
    let response = app.mock(Method::GET, &long_query, None, None).await;
    assert_eq!(response.status(), 414);
    assert_eq!(json_of(response).await["code"], json!("uri_too_long"));
}

#[sqlx::test]
async fn unknown_routes_methods_and_preflight(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let before = app.log_count().await;

    // Preflight is answered before matching and never logged.
    let uri = app.mock_uri("/orders");
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri(&uri)
        .body(Body::empty())
        .expect("request");
    let response = send(&app.app, attach_ip(request, "203.0.113.60")).await;
    assert_eq!(response.status(), 204);
    assert_eq!(
        header(&response, "access-control-allow-origin").as_deref(),
        Some("*")
    );
    assert!(
        header(&response, "access-control-allow-methods")
            .is_some_and(|value| value.contains("DELETE"))
    );
    assert_eq!(app.log_count().await, before);

    // Unknown path → 404 with a hint.
    let response = app.mock(Method::GET, "/orderz", None, None).await;
    assert_eq!(response.status(), 404);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("route_not_found"));
    assert!(
        body["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("/orders"))
    );

    // Wrong method → 405 with Allow.
    let response = app.mock(Method::DELETE, "/orders", None, None).await;
    assert_eq!(response.status(), 405);
    let allow = header(&response, "allow").expect("allow header");
    assert!(
        allow.contains("GET") && allow.contains("POST") && allow.contains("OPTIONS"),
        "{allow}"
    );
    assert_eq!(json_of(response).await["code"], json!("method_not_allowed"));

    // Unknown project → 404 project_not_found.
    let response = send(
        &app.app,
        attach_ip(
            plain_request(Method::GET, "/api/m/doesnotexist/orders"),
            "203.0.113.61",
        ),
    )
    .await;
    assert_eq!(response.status(), 404);
    assert_eq!(json_of(response).await["code"], json!("project_not_found"));
}

#[sqlx::test]
async fn jwt_auth_flow_register_login_me_and_protected_routes(pool: PgPool) {
    let app = setup(&pool, auth_blueprint()).await;

    // Protected endpoint without a token → 401 + WWW-Authenticate.
    let response = app.mock(Method::GET, "/customers", None, None).await;
    assert_eq!(response.status(), 401);
    assert_eq!(
        header(&response, "www-authenticate").as_deref(),
        Some("Bearer")
    );
    assert_eq!(json_of(response).await["code"], json!("unauthorized"));

    // Register.
    let response = app
        .mock(
            Method::POST,
            "/auth/register",
            Some(&json!({
                "email": "dana@example.com",
                "password": "correct-horse",
                "name": "Dana Rivers"
            })),
            None,
        )
        .await;
    assert_eq!(response.status(), 201);
    let body = json_of(response).await;
    assert_eq!(body["user"]["email"], json!("dana@example.com"));
    assert_eq!(body["user"]["name"], json!("Dana Rivers"));
    assert!(body["user"].get("password_hash").is_none());
    let register_token = body["token"].as_str().expect("token").to_owned();

    // Duplicate email → 409.
    let response = app
        .mock(
            Method::POST,
            "/auth/register",
            Some(&json!({ "email": "dana@example.com", "password": "correct-horse" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 409);
    assert_eq!(json_of(response).await["code"], json!("unique_violation"));

    // Short password → 422.
    let response = app
        .mock(
            Method::POST,
            "/auth/register",
            Some(&json!({ "email": "eve@example.com", "password": "short" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 422);

    // Wrong password → 401 invalid_credentials.
    let response = app
        .mock(
            Method::POST,
            "/auth/login",
            Some(&json!({ "email": "dana@example.com", "password": "wrong-password" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 401);
    assert_eq!(
        json_of(response).await["code"],
        json!("invalid_credentials")
    );

    // Login succeeds case-insensitively on email.
    let response = app
        .mock(
            Method::POST,
            "/auth/login",
            Some(&json!({ "email": "DANA@example.com", "password": "correct-horse" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    let login_token = body["token"].as_str().expect("token").to_owned();
    assert_eq!(body["user"]["email"], json!("dana@example.com"));

    // /auth/me requires a valid bearer.
    let response = app
        .mock(Method::GET, "/auth/me", None, Some(&login_token))
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(json_of(response).await["email"], json!("dana@example.com"));
    let response = app.mock(Method::GET, "/auth/me", None, None).await;
    assert_eq!(response.status(), 401);

    // Protected endpoint accepts the token.
    let response = app
        .mock(Method::GET, "/customers", None, Some(&login_token))
        .await;
    assert_eq!(response.status(), 200);

    // Garbage token → 401.
    let response = app
        .mock(Method::GET, "/customers", None, Some("not.a.jwt"))
        .await;
    assert_eq!(response.status(), 401);

    // Passwords and tokens are redacted in stored logs.
    let logs = storage::logs::list_request_logs(&app.pool, &app.project_id, None, None)
        .await
        .expect("logs");
    let register_log = logs
        .iter()
        .find(|entry| entry.endpoint_id.as_deref() == Some("auth.register"))
        .expect("register logged");
    let detail = storage::logs::get_request_log(&app.pool, &app.project_id, register_log.id)
        .await
        .expect("detail")
        .expect("exists");
    let request_body = detail.request_body.expect("request body");
    assert!(request_body.contains("[REDACTED]"), "{request_body}");
    assert!(!request_body.contains("correct-horse"));
    let response_body = detail.response_body.expect("response body");
    assert!(!response_body.contains(&register_token));
}

#[sqlx::test]
async fn test_token_requires_auth_enabled_and_issues_usable_token(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;

    // With auth disabled, /auth/* is not a route and test-token returns 400.
    let response = app
        .mock(
            Method::POST,
            "/auth/register",
            Some(&json!({ "email": "x@example.com", "password": "long-enough" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 404);
    let response = app.owner(Method::POST, "/test-token", None).await;
    assert_eq!(response.status(), 400);
    assert_eq!(json_of(response).await["code"], json!("auth_disabled"));

    // A second project with auth enabled.
    let auth_project_id = "proj00000002";
    storage::projects::create_project(
        &pool,
        api_server::management::new_project(
            auth_project_id,
            "Auth API",
            auth_blueprint(),
            OWNER_TOKEN,
            72,
        ),
    )
    .await
    .expect("project created");
    let cookie = owner_cookie(auth_project_id);
    let register_uri = format!("/api/m/{auth_project_id}/auth/register");
    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                &register_uri,
                &json!({ "email": "demo@example.com", "password": "demo-password" }),
            ),
            "203.0.113.70",
        ),
    )
    .await;
    assert_eq!(response.status(), 201);

    let response = send(
        &app.app,
        owner_request(
            Method::POST,
            &format!("/api/projects/{auth_project_id}/test-token"),
            &cookie,
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    let token = body["token"].as_str().expect("token").to_owned();
    assert!(
        body["expires_at"]
            .as_str()
            .is_some_and(|value| value.ends_with('Z'))
    );
    assert_eq!(body["user"]["email"], json!("demo@example.com"));

    let customers_uri = format!("/api/m/{auth_project_id}/customers");
    let response = send(
        &app.app,
        attach_ip(plain_request(Method::GET, &customers_uri), "203.0.113.71"),
    )
    .await;
    assert_eq!(response.status(), 401);
    let mut request = plain_request(Method::GET, &customers_uri);
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {token}").parse().expect("header"),
    );
    let response = send(&app.app, attach_ip(request, "203.0.113.72")).await;
    assert_eq!(response.status(), 200);
}

#[sqlx::test]
async fn chaos_toggles_require_auth_delay_and_forced_errors(pool: PgPool) {
    let app = setup(&pool, auth_blueprint()).await;
    let response = app
        .mock(
            Method::POST,
            "/auth/register",
            Some(&json!({ "email": "chaos@example.com", "password": "chaos-password" })),
            None,
        )
        .await;
    let token = json_of(response).await["token"]
        .as_str()
        .expect("token")
        .to_owned();

    // Require auth and force 500 on an endpoint that is not otherwise protected.
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.list",
            Some(&json!({ "require_auth": true, "delay_ms": 0, "force_status": 500 })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    assert_eq!(body["endpoint_id"], json!("orders.list"));
    assert_eq!(
        body["chaos"],
        json!({ "require_auth": true, "delay_ms": 0, "force_status": 500 })
    );

    // Chaos order: require_auth runs before force_status.
    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(response.status(), 401);
    assert_eq!(
        header(&response, "www-authenticate").as_deref(),
        Some("Bearer")
    );

    let response = app.mock(Method::GET, "/orders", None, Some(&token)).await;
    assert_eq!(response.status(), 500);
    assert_eq!(
        header(&response, "x-mocksmith-endpoint").as_deref(),
        Some("orders.list")
    );
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("chaos_forced_error"));
    assert_eq!(body["chaos"], json!(true));

    // Forced 422.
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.list",
            Some(&json!({ "require_auth": false, "delay_ms": 0, "force_status": 422 })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(response.status(), 422);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("chaos_forced_validation"));
    assert_eq!(body["chaos"], json!(true));

    // Simulated delay is applied and excluded from measured duration.
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.list",
            Some(&json!({ "require_auth": false, "delay_ms": 1500, "force_status": null })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let started = Instant::now();
    let response = app.mock(Method::GET, "/orders", None, None).await;
    let elapsed = started.elapsed();
    assert_eq!(response.status(), 200);
    assert!(
        elapsed >= Duration::from_millis(1400),
        "elapsed {elapsed:?}"
    );
    assert_eq!(
        header(&response, "x-mocksmith-simulated-delay-ms").as_deref(),
        Some("1500")
    );
    let server_timing = header(&response, "server-timing").expect("server timing");
    let app_dur: u64 = server_timing
        .trim_start_matches("app;dur=")
        .parse()
        .expect("duration");
    assert!(
        app_dur < 1000,
        "duration_ms must exclude simulated delay, got {app_dur}"
    );

    let logs = storage::logs::list_request_logs(&app.pool, &app.project_id, Some(1), None)
        .await
        .expect("logs");
    let latest = &logs[0];
    assert_eq!(latest.simulated_delay_ms, 1500);
    assert!(latest.duration_ms < 1000);
    assert_eq!(latest.chaos, vec![ChaosEffect::Delay]);

    // Invalid values and unknown endpoints are rejected.
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.list",
            Some(&json!({ "require_auth": false, "delay_ms": 250, "force_status": null })),
        )
        .await;
    assert_eq!(response.status(), 422);
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.nope",
            Some(&json!({ "require_auth": false, "delay_ms": 0, "force_status": null })),
        )
        .await;
    assert_eq!(response.status(), 422);

    // Clearing all toggles restores normal behavior.
    let response = app.owner(Method::DELETE, "/chaos", None).await;
    assert_eq!(response.status(), 204);
    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(response.status(), 200);

    // An inactive toggle removes the entry instead of storing zeros.
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.get",
            Some(&json!({ "require_auth": false, "delay_ms": 0, "force_status": null })),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(json_of(response).await["chaos"], Value::Null);
}

#[sqlx::test]
async fn rate_limiting_returns_429_with_retry_after(pool: PgPool) {
    let app = setup(&pool, auth_blueprint()).await;
    let ip = "203.0.113.200";
    let mut limited_at = None;
    for index in 0..70 {
        let response = app.mock_from(ip, Method::GET, "/orders", None, None).await;
        if response.status() == 429 {
            assert!(index >= 60, "rate limited too early at request {index}");
            assert!(header(&response, "retry-after").is_some());
            assert_eq!(json_of(response).await["code"], json!("rate_limited"));
            limited_at = Some(index);
            break;
        }
    }
    assert!(limited_at.is_some(), "expected a 429 within 70 requests");

    // Other client IPs are unaffected.
    let response = app
        .mock_from("203.0.113.201", Method::GET, "/orders", None, None)
        .await;
    assert_eq!(response.status(), 200);

    // Auth routes: 10 per minute per IP hash per project.
    let auth_ip = "203.0.113.202";
    let mut auth_limited = false;
    for index in 0..12 {
        let response = app
            .mock_from(
                auth_ip,
                Method::POST,
                "/auth/login",
                Some(&json!({ "email": "nobody@example.com", "password": "whatever-password" })),
                None,
            )
            .await;
        if response.status() == 429 {
            assert!(
                index >= 10,
                "auth rate limited too early at attempt {index}"
            );
            assert!(header(&response, "retry-after").is_some());
            auth_limited = true;
            break;
        }
        assert_eq!(response.status(), 401);
    }
    assert!(auth_limited, "expected an auth 429 within 12 attempts");
}

#[sqlx::test]
async fn rollback_creates_new_version_and_restores_behavior(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;

    // Version 2 drops the custom health endpoint.
    storage::versions::create_version(
        &app.pool,
        &app.project_id,
        Some(1),
        blueprint_v2(),
        VersionAuthor::UserEdit,
        "Drop health endpoint",
    )
    .await
    .expect("version 2");
    let response = app.mock(Method::GET, "/health", None, None).await;
    assert_eq!(response.status(), 404);

    // Rollback to version 1 appends version 3.
    let response = app
        .owner(Method::POST, "/rollback", Some(&json!({ "to_version": 1 })))
        .await;
    assert_eq!(response.status(), 201);
    assert_eq!(json_of(response).await["version"], json!(3));

    let response = app.mock(Method::GET, "/health", None, None).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        header(&response, "x-mocksmith-version").as_deref(),
        Some("3")
    );

    let body = json_of(app.owner(Method::GET, "", None).await).await;
    assert_eq!(body["project"]["current_version"], json!(3));
    assert_eq!(body["blueprint"]["name"], json!("Shop API"));
    assert!(
        body["blueprint"]["endpoints"]
            .as_array()
            .is_some_and(|endpoints| endpoints
                .iter()
                .any(|endpoint| endpoint["id"] == "custom.health"))
    );

    let body = json_of(app.owner(Method::GET, "/versions", None).await).await;
    let versions: Vec<i64> = body["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|entry| entry["version"].as_i64().expect("version"))
        .collect();
    assert_eq!(versions, vec![3, 2, 1]);
    assert_eq!(body["versions"][0]["created_by"], json!("rollback"));
    assert_eq!(body["versions"][0]["parent_version"], json!(1));

    let body = json_of(app.owner(Method::GET, "/versions/1", None).await).await;
    assert_eq!(body["version"], json!(1));
    assert_eq!(body["blueprint"]["name"], json!("Shop API"));

    // Missing target fails without moving the head.
    let response = app
        .owner(
            Method::POST,
            "/rollback",
            Some(&json!({ "to_version": 99 })),
        )
        .await;
    assert_eq!(response.status(), 404);
    let body = json_of(app.owner(Method::GET, "", None).await).await;
    assert_eq!(body["project"]["current_version"], json!(3));

    // Path form: /versions/2/rollback appends version 4.
    let response = app.owner(Method::POST, "/versions/2/rollback", None).await;
    assert_eq!(response.status(), 201);
    assert_eq!(json_of(response).await["version"], json!(4));
    let response = app.mock(Method::GET, "/health", None, None).await;
    assert_eq!(response.status(), 404);

    let response = app.owner(Method::GET, "/versions/abc", None).await;
    assert_eq!(response.status(), 422);
}

#[sqlx::test]
async fn seed_reset_restores_seed_rows(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let response = app.mock(Method::DELETE, "/orders/1", None, None).await;
    assert_eq!(response.status(), 204);
    let response = app
        .mock(
            Method::POST,
            "/customers",
            Some(&json!({ "name": "Temp", "email": "temp@example.com" })),
            None,
        )
        .await;
    assert_eq!(response.status(), 201);

    let response = app.owner(Method::POST, "/reset-seed", None).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        json_of(response).await["resources"],
        json!({ "customers": 2, "orders": 2 })
    );
    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("2"));
    let response = app.mock(Method::GET, "/orders/1", None, None).await;
    assert_eq!(response.status(), 200);

    let response = app.owner(Method::POST, "/reset", None).await;
    assert_eq!(response.status(), 200);
}

#[sqlx::test]
async fn workspace_data_crud_bypasses_chaos_and_logs_redacted(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;

    let response = app
        .owner(Method::GET, "/data/orders?limit=1&sort=-total", None)
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("2"));
    let body = json_of(response).await;
    assert_eq!(body["meta"]["limit"], json!(1));
    assert_eq!(body["data"][0]["id"], json!(1));

    let response = app
        .owner(
            Method::POST,
            "/data/orders",
            Some(&json!({ "customer_id": 1, "status": "paid", "total": 15 })),
        )
        .await;
    assert_eq!(response.status(), 201);
    let created = json_of(response).await;
    assert_eq!(created["id"], json!(3));

    let response = app
        .owner(
            Method::PATCH,
            "/data/orders/3",
            Some(&json!({ "status": "shipped" })),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(json_of(response).await["status"], json!("shipped"));

    // Chaos affects the mock router but never the workspace data endpoints.
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.list",
            Some(&json!({ "require_auth": false, "delay_ms": 0, "force_status": 500 })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let response = app.owner(Method::GET, "/data/orders", None).await;
    assert_eq!(response.status(), 200);
    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(response.status(), 500);

    let response = app.owner(Method::DELETE, "/data/orders/3", None).await;
    assert_eq!(response.status(), 204);
    let response = app.owner(Method::DELETE, "/data/orders/3", None).await;
    assert_eq!(response.status(), 404);

    // Validation rules match the mock router.
    let response = app
        .owner(
            Method::POST,
            "/data/orders",
            Some(&json!({ "status": "bogus" })),
        )
        .await;
    assert_eq!(response.status(), 422);
    let response = app.owner(Method::GET, "/data/ghosts", None).await;
    assert_eq!(response.status(), 404);

    // Log history: newest first, workspace writes tagged with origin.
    let response = app.owner(Method::GET, "/logs?limit=50", None).await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    let entries = body["logs"].as_array().expect("logs");
    assert!(!entries.is_empty());
    let workspace_entries: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry["origin"] == "workspace")
        .collect();
    assert!(workspace_entries.len() >= 3);
    assert_eq!(workspace_entries[0]["method"], json!("DELETE"));

    let detail_id = workspace_entries[0]["id"].as_i64().expect("log id");
    let response = app
        .owner(Method::GET, &format!("/logs/{detail_id}"), None)
        .await;
    assert_eq!(response.status(), 200);
    let detail = json_of(response).await;
    assert_eq!(detail["request_headers"]["cookie"], json!("[REDACTED]"));
    assert!(detail["request_headers"].get("origin").is_some());
    assert!(detail.get("request_body").is_some());

    let external = entries
        .iter()
        .find(|entry| entry["origin"] == "external")
        .expect("external log");
    assert_eq!(external["status"], json!(500));
    assert_eq!(external["chaos"], json!(["force_status"]));
}

#[sqlx::test]
async fn sse_stream_delivers_hello_request_and_management_events(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let events_uri = format!("/api/projects/{}/events", app.project_id);

    // Owner cookie is required.
    let response = send(&app.app, plain_request(Method::GET, &events_uri)).await;
    assert_eq!(response.status(), 401);

    let response = send(
        &app.app,
        owner_request(Method::GET, &events_uri, &app.cookie, None),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert!(
        header(&response, "content-type")
            .is_some_and(|value| value.starts_with("text/event-stream"))
    );
    let mut reader = SseReader::new(response.into_body());

    let (event, data) = reader.next_event().await.expect("hello event");
    assert_eq!(event, "hello");
    assert_eq!(data["project_id"], json!(app.project_id));
    assert_eq!(data["version"], json!(1));
    assert!(data["server_time"].as_str().is_some());

    // One mock request produces one request event with flow map node IDs.
    let response = app.mock(Method::GET, "/orders/1", None, None).await;
    assert_eq!(response.status(), 200);
    let (event, data) = reader.next_event().await.expect("request event");
    assert_eq!(event, "request");
    assert_eq!(data["method"], json!("GET"));
    assert_eq!(
        data["path"],
        json!(format!("/api/m/{}/orders/1", app.project_id))
    );
    assert_eq!(data["endpoint_id"], json!("orders.get"));
    assert_eq!(data["resource"], json!("orders"));
    assert_eq!(data["status"], json!(200));
    assert_eq!(data["origin"], json!("external"));
    assert!(data.get("screen_ids").is_none());
    assert!(data["duration_ms"].is_u64());
    assert!(data["log_id"].as_i64().is_some_and(|id| id > 0));
    assert!(
        data["response_body_preview"]
            .as_str()
            .is_some_and(|preview| preview.contains("\"id\":1"))
    );

    let response = app.mock(Method::GET, "/customers", None, None).await;
    assert_eq!(response.status(), 200);
    let (event, data) = reader.next_event().await.expect("second request event");
    assert_eq!(event, "request");
    assert_eq!(data["screen_ids"], json!(["home"]));

    // Workspace writes emit a request event and a records_changed event.
    let response = app
        .owner(
            Method::POST,
            "/data/orders",
            Some(&json!({ "customer_id": 1, "status": "paid", "total": 3 })),
        )
        .await;
    assert_eq!(response.status(), 201);
    let mut saw_records_changed = false;
    let mut saw_workspace_request = false;
    for _ in 0..4 {
        let (event, data) = reader.next_event().await.expect("workspace events");
        match event.as_str() {
            "records_changed" => {
                assert_eq!(data["resource"], json!("orders"));
                assert_eq!(data["op"], json!("create"));
                assert_eq!(data["origin"], json!("workspace"));
                saw_records_changed = true;
            }
            "request" => {
                assert_eq!(data["origin"], json!("workspace"));
                saw_workspace_request = true;
            }
            other => panic!("unexpected event {other}"),
        }
        if saw_records_changed && saw_workspace_request {
            break;
        }
    }
    assert!(saw_records_changed && saw_workspace_request);

    // Chaos updates emit chaos_changed.
    let response = app
        .owner(
            Method::PUT,
            "/chaos/orders.list",
            Some(&json!({ "require_auth": false, "delay_ms": 1500, "force_status": null })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let (event, data) = reader.next_event().await.expect("chaos event");
    assert_eq!(event, "chaos_changed");
    assert_eq!(data["endpoint_id"], json!("orders.list"));
    assert_eq!(data["chaos"]["delay_ms"], json!(1500));

    // Seed reset emits seed_reset.
    let response = app.owner(Method::POST, "/reset-seed", None).await;
    assert_eq!(response.status(), 200);
    let (event, data) = reader.next_event().await.expect("reset event");
    assert_eq!(event, "seed_reset");
    assert_eq!(data["resources"], json!({ "customers": 2, "orders": 2 }));

    // Rollback emits blueprint_version.
    storage::versions::create_version(
        &app.pool,
        &app.project_id,
        Some(1),
        blueprint_v2(),
        VersionAuthor::UserEdit,
        "Drop health",
    )
    .await
    .expect("version 2");
    let response = app
        .owner(Method::POST, "/rollback", Some(&json!({ "to_version": 1 })))
        .await;
    assert_eq!(response.status(), 201);
    let (event, data) = reader.next_event().await.expect("version event");
    assert_eq!(event, "blueprint_version");
    assert_eq!(data["version"], json!(3));
    assert_eq!(data["created_by"], json!("rollback"));

    // Authorization headers are redacted in SSE previews.
    let uri = app.mock_uri("/orders/1");
    let mut request = plain_request(Method::GET, &uri);
    request.headers_mut().insert(
        "authorization",
        "Bearer super-secret".parse().expect("header"),
    );
    let response = send(&app.app, attach_ip(request, "203.0.113.90")).await;
    assert_eq!(response.status(), 200);
    let (event, data) = reader.next_event().await.expect("redacted event");
    assert_eq!(event, "request");
    assert_eq!(
        data["request_headers"]["authorization"],
        json!("[REDACTED]")
    );
}

#[sqlx::test]
async fn expired_project_is_hidden_and_swept(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let expired_id = "proj00000009";
    let mut project =
        api_server::management::new_project(expired_id, "Old API", blueprint(), OWNER_TOKEN, 72);
    project.ttl = time::Duration::hours(-1);
    storage::projects::create_project(&pool, project)
        .await
        .expect("expired project");

    let response = send(
        &app.app,
        attach_ip(
            plain_request(Method::GET, &format!("/api/m/{expired_id}/orders")),
            "203.0.113.95",
        ),
    )
    .await;
    assert_eq!(response.status(), 404);
    assert_eq!(json_of(response).await["code"], json!("project_not_found"));

    let response = send(
        &app.app,
        owner_request(
            Method::GET,
            &format!("/api/projects/{expired_id}"),
            &owner_cookie(expired_id),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), 404);

    let removed = storage::projects::sweep_expired_projects(&pool, time::OffsetDateTime::now_utc())
        .await
        .expect("sweep");
    assert_eq!(removed, 1);
    assert!(
        storage::projects::get_project(&pool, expired_id)
            .await
            .expect("get")
            .is_none()
    );

    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(response.status(), 200);
}

#[sqlx::test]
async fn record_limits_are_enforced(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;

    let per_resource_state = mock_router::AppState::new(
        pool.clone(),
        mock_router::RouterConfig {
            max_records_per_resource: 2,
            max_records_per_project: 100,
            ..mock_router::RouterConfig::default()
        },
    );
    let runtime = per_resource_state
        .runtimes
        .get_or_load(&pool, &app.project_id)
        .await
        .expect("runtime query")
        .expect("runtime exists");
    let orders = runtime.blueprint.resource("orders").expect("orders");
    let error = mock_router::rules::check_limits(&per_resource_state, &runtime, orders)
        .await
        .expect_err("resource limit reached");
    assert_eq!(error.code, ErrorCode::RecordLimitReached);
    assert!(error.detail.contains("resource 'orders'"));

    let per_project_state = mock_router::AppState::new(
        pool.clone(),
        mock_router::RouterConfig {
            max_records_per_resource: 100,
            max_records_per_project: 3,
            ..mock_router::RouterConfig::default()
        },
    );
    let error = mock_router::rules::check_limits(&per_project_state, &runtime, orders)
        .await
        .expect_err("project limit reached");
    assert_eq!(error.code, ErrorCode::RecordLimitReached);
    assert!(error.detail.contains("project reached"));
}

// ---------------------------------------------------------------------------
// Exporters, drift verification, Agent-Readiness Audit, and MCP endpoint
// ---------------------------------------------------------------------------

#[sqlx::test]
async fn export_endpoints_render_every_format(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let unauthorized = send(
        &app.app,
        plain_request(
            Method::GET,
            &format!("/api/projects/{}/export/openapi-json", app.project_id),
        ),
    )
    .await;
    assert_eq!(unauthorized.status(), 401);

    let cases = [
        ("openapi-json", "openapi.json", "application/json"),
        ("openapi.json", "openapi.json", "application/json"),
        ("openapi-yaml", "openapi.yaml", "application/yaml"),
        ("sql", "schema.sql", "application/sql"),
        ("schema.sql", "schema.sql", "application/sql"),
        ("prisma", "schema.prisma", "text/plain; charset=utf-8"),
        ("typescript", "types.ts", "text/plain; charset=utf-8"),
    ];
    for (slug, filename, content_type) in cases {
        let response = app
            .owner(Method::GET, &format!("/export/{slug}"), None)
            .await;
        assert_eq!(response.status(), 200, "{slug}");
        assert_eq!(
            header(&response, "content-type").as_deref(),
            Some(content_type),
            "{slug}"
        );
        let disposition = header(&response, "content-disposition").expect("disposition");
        assert!(
            disposition.contains(&format!("filename=\"{filename}\"")),
            "{disposition}"
        );
        let body = body_text(response).await;
        assert!(!body.is_empty(), "{slug}");
        match slug {
            "openapi-json" => {
                let spec: Value = serde_json::from_str(&body).expect("valid JSON");
                assert_eq!(spec["openapi"], json!("3.1.0"));
                assert!(spec["paths"]["/orders"]["get"].is_object());
            }
            "openapi-yaml" => assert!(body.starts_with("openapi: 3.1.0"), "{body:.80}"),
            "sql" => assert!(body.contains("CREATE TABLE orders")),
            "prisma" => assert!(body.contains("model Orders")),
            "typescript" => assert!(body.contains("export interface Orders")),
            _ => {}
        }
    }

    let unknown = app.owner(Method::GET, "/export/xml", None).await;
    assert_eq!(unknown.status(), 404);
    assert_eq!(json_of(unknown).await["code"], json!("route_not_found"));
}

#[sqlx::test]
async fn agent_readiness_scores_the_blueprint(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let response = app.owner(Method::GET, "/agent-readiness", None).await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    assert!(body["score"].is_number());
    let checks = body["checks"].as_array().expect("checks");
    assert_eq!(checks.len(), 10);

    let descriptions = checks
        .iter()
        .find(|check| check["id"] == "field_descriptions")
        .expect("field_descriptions");
    assert_eq!(descriptions["passed"], json!(0));
    assert!(
        !descriptions["findings"]
            .as_array()
            .expect("findings")
            .is_empty()
    );

    let summaries = checks
        .iter()
        .find(|check| check["id"] == "endpoint_summaries")
        .expect("endpoint_summaries");
    assert_eq!(summaries["passed"], summaries["total"]);

    let unauthorized = send(
        &app.app,
        plain_request(
            Method::GET,
            &format!("/api/projects/{}/agent-readiness", app.project_id),
        ),
    )
    .await;
    assert_eq!(unauthorized.status(), 401);
}

async fn verify_backend_list() -> axum::Json<Value> {
    axum::Json(json!({
        "data": [ { "id": 1, "customer_id": 1, "status": "paid", "total": "oops", "notes": null } ],
        "meta": { "page": 1, "limit": 20, "total": 1, "total_pages": 1 }
    }))
}

async fn verify_backend_get_order(
    axum::extract::Path(_id): axum::extract::Path<i64>,
) -> axum::Json<Value> {
    axum::Json(json!({ "id": 1, "customer_id": 1, "status": "paid", "total": 42.5, "notes": null }))
}

async fn verify_backend_list_customers() -> axum::Json<Value> {
    axum::Json(json!({
        "data": [ { "id": 1, "name": "Ava Mercer", "email": "ava@example.com", "created_at": "2026-01-02T03:04:05Z" } ],
        "meta": { "page": 1, "limit": 20, "total": 1, "total_pages": 1 }
    }))
}

async fn verify_backend_get_customer(
    axum::extract::Path(_id): axum::extract::Path<i64>,
) -> axum::Json<Value> {
    axum::Json(
        json!({ "id": 1, "name": "Ava Mercer", "email": "ava@example.com", "created_at": "2026-01-02T03:04:05Z" }),
    )
}

async fn verify_backend_create_customer(
    axum::Json(body): axum::Json<Value>,
) -> (axum::http::StatusCode, axum::Json<Value>) {
    if body.get("__mocksmith_invalid__").is_some() {
        return (
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            axum::Json(json!({ "code": "validation_failed" })),
        );
    }
    (
        axum::http::StatusCode::CREATED,
        axum::Json(
            json!({ "id": 3, "name": "New", "email": "new@example.com", "created_at": "2026-01-02T03:04:05Z" }),
        ),
    )
}

async fn verify_backend_create_order(
    axum::Json(body): axum::Json<Value>,
) -> (axum::http::StatusCode, axum::Json<Value>) {
    if body.get("__mocksmith_invalid__").is_some() {
        return (
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            axum::Json(json!({ "code": "validation_failed" })),
        );
    }
    (
        axum::http::StatusCode::CREATED,
        axum::Json(
            json!({ "id": 2, "customer_id": 1, "status": "paid", "total": 5.0, "notes": null }),
        ),
    )
}

async fn verify_backend_update_customer(
    axum::extract::Path(_id): axum::extract::Path<i64>,
    axum::Json(body): axum::Json<Value>,
) -> (axum::http::StatusCode, axum::Json<Value>) {
    if body.get("__mocksmith_invalid__").is_some() {
        return (
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            axum::Json(json!({ "code": "validation_failed" })),
        );
    }
    (
        axum::http::StatusCode::OK,
        axum::Json(
            json!({ "id": 1, "name": "Ava Mercer", "email": "ava@example.com", "created_at": "2026-01-02T03:04:05Z" }),
        ),
    )
}

async fn verify_backend_update_order(
    axum::extract::Path(_id): axum::extract::Path<i64>,
    axum::Json(body): axum::Json<Value>,
) -> (axum::http::StatusCode, axum::Json<Value>) {
    if body.get("__mocksmith_invalid__").is_some() {
        return (
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            axum::Json(json!({ "code": "validation_failed" })),
        );
    }
    (
        axum::http::StatusCode::OK,
        axum::Json(
            json!({ "id": 1, "customer_id": 1, "status": "shipped", "total": 42.5, "notes": null }),
        ),
    )
}

async fn verify_backend_delete() -> axum::http::StatusCode {
    axum::http::StatusCode::NO_CONTENT
}

async fn verify_backend_health() -> axum::Json<Value> {
    axum::Json(json!({ "ok": true }))
}

async fn spawn_verify_backend() -> String {
    let app = axum::Router::new()
        .route(
            "/customers",
            axum::routing::get(verify_backend_list_customers).post(verify_backend_create_customer),
        )
        .route(
            "/customers/{id}",
            axum::routing::get(verify_backend_get_customer)
                .put(verify_backend_update_customer)
                .patch(verify_backend_update_customer)
                .delete(verify_backend_delete),
        )
        .route(
            "/orders",
            axum::routing::get(verify_backend_list).post(verify_backend_create_order),
        )
        .route(
            "/orders/{id}",
            axum::routing::get(verify_backend_get_order)
                .put(verify_backend_update_order)
                .patch(verify_backend_update_order)
                .delete(verify_backend_delete),
        )
        .route("/health", axum::routing::get(verify_backend_health));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind backend");
    let addr = listener.local_addr().expect("backend addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[sqlx::test]
async fn verify_backend_reports_drift_emits_progress_and_rate_limits(pool: PgPool) {
    let mut config = api_server::Config::for_tests(PUBLIC_ORIGIN);
    config.allow_private_targets = true;
    let app = setup_with_config(&pool, blueprint(), config).await;
    let target = spawn_verify_backend().await;

    // Open the SSE stream first to observe verify_progress events.
    let events_uri = format!("/api/projects/{}/events", app.project_id);
    let sse = send(
        &app.app,
        owner_request(Method::GET, &events_uri, &app.cookie, None),
    )
    .await;
    assert_eq!(sse.status(), 200);
    let mut reader = SseReader::new(sse.into_body());
    let (hello, _) = reader.next_event().await.expect("hello");
    assert_eq!(hello, "hello");

    let response = app
        .owner(
            Method::POST,
            "/verify-backend",
            Some(&json!({ "target_base_url": target, "include_writes": true })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let report = json_of(response).await;
    assert_eq!(report["blueprint_version"], json!(1));
    assert!(
        report["started_at"]
            .as_str()
            .is_some_and(|value| value.ends_with('Z'))
    );
    assert_eq!(report["summary"]["drift"], json!(1), "{report}");
    assert_eq!(report["summary"]["pass"], json!(12), "{report}");
    assert_eq!(report["summary"]["skip"], json!(0));
    assert_eq!(report["summary"]["error"], json!(0));
    let orders_list = report["endpoints"]
        .as_array()
        .expect("endpoints")
        .iter()
        .find(|endpoint| endpoint["endpoint_id"] == "orders.list")
        .expect("orders.list");
    assert_eq!(orders_list["result"], json!("drift"));
    assert!(
        orders_list["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .any(|check| {
                check["check"] == "field_type"
                    && check["field"] == "total"
                    && check["expected"] == "number"
            })
    );

    let (event, data) = reader.next_event().await.expect("verify progress");
    assert_eq!(event, "verify_progress");
    assert_eq!(data["total"], json!(13));
    assert!(data["done"].as_u64().is_some_and(|done| done >= 1));
    assert!(
        data["current_endpoint_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );

    // Without include_writes, write endpoints are skipped.
    let response = app
        .owner(
            Method::POST,
            "/verify",
            Some(&json!({ "target_base_url": target })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let report = json_of(response).await;
    assert_eq!(report["summary"]["pass"], json!(4), "{report}");
    assert_eq!(report["summary"]["drift"], json!(1));
    assert_eq!(report["summary"]["skip"], json!(8));

    // Third run succeeds; the fourth is rate limited (3 per project per hour).
    let response = app
        .owner(
            Method::POST,
            "/verify",
            Some(&json!({ "target_base_url": target })),
        )
        .await;
    assert_eq!(response.status(), 200);
    let response = app
        .owner(
            Method::POST,
            "/verify",
            Some(&json!({ "target_base_url": target })),
        )
        .await;
    assert_eq!(response.status(), 429);
    assert_eq!(json_of(response).await["code"], json!("rate_limited"));
}

#[sqlx::test]
async fn verify_backend_blocks_ssrf_targets_by_default(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    for target in [
        "https://169.254.169.254/latest/meta-data",
        "http://127.0.0.1:8080",
    ] {
        let response = app
            .owner(
                Method::POST,
                "/verify-backend",
                Some(&json!({ "target_base_url": target })),
            )
            .await;
        assert_eq!(response.status(), 422, "{target}");
        let body = json_of(response).await;
        assert_eq!(body["code"], json!("validation_failed"));
        assert_eq!(body["errors"][0]["field"], json!("target_base_url"));
    }
    let response = app
        .owner(Method::POST, "/verify-backend", Some(&json!({})))
        .await;
    assert_eq!(response.status(), 422);
}

#[sqlx::test]
async fn mcp_endpoint_lists_and_calls_tools_through_the_app(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let uri = format!("/api/mcp/{}", app.project_id);

    let get = send(&app.app, plain_request(Method::GET, &uri)).await;
    assert_eq!(get.status(), 405);
    assert_eq!(header(&get, "allow").as_deref(), Some("POST"));

    let initialize = send(
        &app.app,
        json_request(
            Method::POST,
            &uri,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        ),
    )
    .await;
    assert_eq!(initialize.status(), 200);
    let body = json_of(initialize).await;
    assert_eq!(body["result"]["protocolVersion"], json!("2026-07-28"));

    let tools = json_of(
        send(
            &app.app,
            json_request(
                Method::POST,
                &uri,
                &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(tools["result"]["tools"].as_array().map(Vec::len), Some(7));

    let listed = json_of(
        send(
            &app.app,
            json_request(
                Method::POST,
                &uri,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": { "name": "list_records", "arguments": { "resource": "orders" } }
                }),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(listed["result"]["isError"], json!(false));
    assert_eq!(
        listed["result"]["structuredContent"]["meta"]["total"],
        json!(2)
    );

    let created = json_of(
        send(
            &app.app,
            json_request(
                Method::POST,
                &uri,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "create_record",
                        "arguments": {
                            "resource": "orders",
                            "data": { "customer_id": 1, "status": "paid", "total": 5 }
                        }
                    }
                }),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(created["result"]["structuredContent"]["id"], json!(3));
    let fetched = app.mock(Method::GET, "/orders/3", None, None).await;
    assert_eq!(fetched.status(), 200);

    let reset = json_of(
        send(
            &app.app,
            json_request(
                Method::POST,
                &uri,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": { "name": "reset_sandbox", "arguments": {} }
                }),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(
        reset["result"]["structuredContent"]["resources"],
        json!({ "customers": 2, "orders": 2 })
    );

    let mut rejected = json_request(
        Method::POST,
        &uri,
        &json!({ "jsonrpc": "2.0", "id": 6, "method": "ping" }),
    );
    rejected
        .headers_mut()
        .insert("origin", "https://evil.example".parse().expect("header"));
    let rejected = send(&app.app, rejected).await;
    assert_eq!(rejected.status(), 403);

    let missing = send(
        &app.app,
        json_request(
            Method::POST,
            "/api/mcp/projmissing1",
            &json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" }),
        ),
    )
    .await;
    assert_eq!(missing.status(), 404);
}

// ---------------------------------------------------------------------------
// Presets, 3 input modes, and prompt revisions
// ---------------------------------------------------------------------------

fn cookie_pair(cookie_header: &str) -> String {
    let pair = cookie_header.split(';').next().expect("cookie pair");
    pair.trim().to_owned()
}

#[sqlx::test]
async fn presets_list_and_create_projects_with_owner_cookie(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;

    let response = send(&app.app, plain_request(Method::GET, "/api/presets")).await;
    assert_eq!(response.status(), 200);
    let body = json_of(response).await;
    let presets = body["presets"].as_array().expect("presets");
    assert_eq!(presets.len(), 3);
    assert_eq!(presets[0]["slug"], json!("ecommerce"));
    assert_eq!(presets[1]["slug"], json!("pos"));
    assert_eq!(presets[2]["slug"], json!("booking"));
    assert!(presets[0]["resources"].as_u64().unwrap_or(0) >= 4);

    let missing = send(
        &app.app,
        attach_ip(
            plain_request(Method::POST, "/api/projects/preset/unknown"),
            "203.0.113.11",
        ),
    )
    .await;
    assert_eq!(missing.status(), 404);

    let response = send(
        &app.app,
        attach_ip(
            plain_request(Method::POST, "/api/projects/preset/ecommerce"),
            "203.0.113.12",
        ),
    )
    .await;
    assert_eq!(response.status(), 201);
    let set_cookie = header(&response, "set-cookie").expect("set-cookie");
    assert!(set_cookie.contains("ms_owner_"), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict"));
    let body = json_of(response).await;
    let project_id = body["project"]["id"]
        .as_str()
        .expect("project id")
        .to_owned();
    assert_eq!(project_id.len(), 12);
    assert_eq!(body["project"]["name"], json!("E-Commerce Storefront"));
    assert_eq!(body["project"]["current_version"], json!(1));
    assert_eq!(body["import_report"]["kind"], json!("preset"));
    assert_eq!(body["import_report"]["inferred_items"], json!(0));
    assert!(
        body["import_report"]["verified_items"]
            .as_u64()
            .unwrap_or(0)
            > 50
    );
    assert_eq!(
        body["urls"]["base_url"],
        json!(format!("http://localhost:8080/api/m/{project_id}"))
    );

    let owner_cookie = cookie_pair(&set_cookie);
    let response = send(
        &app.app,
        owner_request(
            Method::GET,
            &format!("/api/projects/{project_id}"),
            &owner_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        json_of(response).await["blueprint"]["name"],
        json!("E-Commerce Storefront")
    );

    let response = send(
        &app.app,
        attach_ip(
            plain_request(Method::GET, &format!("/api/m/{project_id}/products")),
            "203.0.113.13",
        ),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("12"));

    // Alias slug resolves to the same preset.
    let alias = send(
        &app.app,
        attach_ip(
            plain_request(Method::POST, "/api/projects/preset/ecommerce-storefront"),
            "203.0.113.14",
        ),
    )
    .await;
    assert_eq!(alias.status(), 201);
    assert_eq!(
        json_of(alias).await["project"]["name"],
        json!("E-Commerce Storefront")
    );

    // The POS preset enables mock auth on writes.
    let pos = send(
        &app.app,
        attach_ip(
            plain_request(Method::POST, "/api/projects/preset/pos"),
            "203.0.113.15",
        ),
    )
    .await;
    assert_eq!(pos.status(), 201);
    let pos_cookie = cookie_pair(&header(&pos, "set-cookie").expect("cookie"));
    let pos_id = json_of(pos).await["project"]["id"]
        .as_str()
        .expect("pos id")
        .to_owned();
    let sale = json!({
        "employee_id": 1,
        "payment_method": "cash",
        "total": 5.0,
        "status": "completed"
    });
    let response = send(
        &app.app,
        attach_ip(
            json_request(Method::POST, &format!("/api/m/{pos_id}/sales"), &sale),
            "203.0.113.16",
        ),
    )
    .await;
    assert_eq!(response.status(), 401);

    let register = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                &format!("/api/m/{pos_id}/auth/register"),
                &json!({ "email": "cashier@example.com", "password": "register-pass" }),
            ),
            "203.0.113.17",
        ),
    )
    .await;
    assert_eq!(register.status(), 201);
    let response = send(
        &app.app,
        owner_request(
            Method::POST,
            &format!("/api/projects/{pos_id}/test-token"),
            &pos_cookie,
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), 200);
    let token = json_of(response).await["token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut request = json_request(Method::POST, &format!("/api/m/{pos_id}/sales"), &sale);
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {token}").parse().expect("header"),
    );
    let response = send(&app.app, attach_ip(request, "203.0.113.18")).await;
    assert_eq!(response.status(), 201);

    let booking = send(
        &app.app,
        attach_ip(
            plain_request(Method::POST, "/api/projects/preset/court-booking"),
            "203.0.113.19",
        ),
    )
    .await;
    assert_eq!(booking.status(), 201);
    assert_eq!(
        json_of(booking).await["project"]["name"],
        json!("Sports Court Booking System")
    );
}

#[sqlx::test]
async fn create_project_from_specs_and_validate_inputs(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let sql = "CREATE TABLE items (id SERIAL PRIMARY KEY, name VARCHAR(80) NOT NULL, price NUMERIC(10, 2) NOT NULL);";

    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "sql", "text": sql } }),
            ),
            "203.0.113.20",
        ),
    )
    .await;
    assert_eq!(response.status(), 201);
    let body = json_of(response).await;
    assert_eq!(body["import_report"]["kind"], json!("sql"));
    assert!(
        body["import_report"]["verified_items"]
            .as_u64()
            .unwrap_or(0)
            > 5
    );
    assert_eq!(body["import_report"]["ai_model"], Value::Null);
    let project_id = body["project"]["id"].as_str().expect("id").to_owned();

    let response = send(
        &app.app,
        attach_ip(
            plain_request(Method::GET, &format!("/api/m/{project_id}/items")),
            "203.0.113.21",
        ),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(json_of(response).await["meta"]["total"], json!(0));

    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                &format!("/api/m/{project_id}/items"),
                &json!({ "name": "Stoneware Mug", "price": 9.5 }),
            ),
            "203.0.113.22",
        ),
    )
    .await;
    assert_eq!(response.status(), 201);
    assert_eq!(json_of(response).await["id"], json!(1));

    let prisma =
        "model Note {\n  id Int @id @default(autoincrement())\n  title String\n  body String?\n}\n";
    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "prisma", "text": prisma } }),
            ),
            "203.0.113.23",
        ),
    )
    .await;
    assert_eq!(response.status(), 201);
    assert_eq!(
        json_of(response).await["import_report"]["kind"],
        json!("prisma")
    );

    let openapi = json!({
        "openapi": "3.1.0",
        "info": { "title": "Widgets" },
        "components": { "schemas": { "Widget": { "type": "object", "required": ["name"], "properties": { "name": { "type": "string" }, "price": { "type": "number" } } } } },
        "paths": { "/widgets": { "get": { "summary": "List widgets" }, "post": { "summary": "Create widget" } } }
    })
    .to_string();
    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "openapi", "text": openapi } }),
            ),
            "203.0.113.24",
        ),
    )
    .await;
    assert_eq!(response.status(), 201);
    assert_eq!(
        json_of(response).await["import_report"]["kind"],
        json!("openapi")
    );

    // Notes require AI.
    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "notes", "text": "A task tracker API" } }),
            ),
            "203.0.113.25",
        ),
    )
    .await;
    assert_eq!(response.status(), 503);
    assert_eq!(json_of(response).await["code"], json!("ai_disabled"));

    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "sql", "text": sql, "ai_enrich": true } }),
            ),
            "203.0.113.26",
        ),
    )
    .await;
    assert_eq!(response.status(), 503);
    assert_eq!(json_of(response).await["code"], json!("ai_disabled"));

    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "sql", "text": "CREATE TABLE broken (" } }),
            ),
            "203.0.113.27",
        ),
    )
    .await;
    assert_eq!(response.status(), 422);
    assert_eq!(json_of(response).await["code"], json!("validation_failed"));

    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "github_repo", "url": "https://gitlab.com/acme/shop" } }),
            ),
            "203.0.113.28",
        ),
    )
    .await;
    assert_eq!(response.status(), 422);

    // Image upload with invalid magic bytes is rejected before any AI call.
    let boundary = "----mocksmithboundary";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\nimage\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"shot.png\"\r\nContent-Type: image/png\r\n\r\nnot-an-image\r\n--{boundary}--\r\n"
    );
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/projects")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .expect("request");
    let response = send(&app.app, attach_ip(request, "203.0.113.29")).await;
    assert_eq!(response.status(), 415);
    assert_eq!(
        json_of(response).await["code"],
        json!("unsupported_media_type")
    );

    // A real PNG header without an AI key reports ai_disabled.
    let mut png_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\nimage\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"shot.png\"\r\nContent-Type: image/png\r\n\r\n"
    )
    .into_bytes();
    png_body.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0]);
    png_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/projects")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(png_body))
        .expect("request");
    let response = send(&app.app, attach_ip(request, "203.0.113.30")).await;
    assert_eq!(response.status(), 503);
    assert_eq!(json_of(response).await["code"], json!("ai_disabled"));

    let response = send(
        &app.app,
        attach_ip(
            json_request(Method::POST, "/api/projects", &json!({})),
            "203.0.113.31",
        ),
    )
    .await;
    assert_eq!(response.status(), 422);
}

#[sqlx::test]
async fn create_project_rate_limit_ten_per_hour(pool: PgPool) {
    let app = setup(&pool, blueprint()).await;
    let ip = "203.0.113.150";
    let mut limited = false;
    for index in 0..32 {
        let response = send(
            &app.app,
            attach_ip(
                plain_request(Method::POST, "/api/projects/preset/booking"),
                ip,
            ),
        )
        .await;
        if response.status() == 429 {
            assert!(index >= 30, "limited too early at {index}");
            assert_eq!(json_of(response).await["code"], json!("rate_limited"));
            limited = true;
            break;
        }
        assert_eq!(response.status(), 201);
    }
    assert!(limited, "expected a 429 within 32 creations");
    let other_ip = send(
        &app.app,
        attach_ip(
            plain_request(Method::POST, "/api/projects/preset/booking"),
            "203.0.113.151",
        ),
    )
    .await;
    assert_eq!(other_ip.status(), 201);
}

async fn ai_mock_handler(
    axum::extract::State(queue): axum::extract::State<
        std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<Value>>>,
    >,
    axum::Json(_body): axum::Json<Value>,
) -> axum::Json<Value> {
    let reply = queue
        .lock()
        .expect("lock")
        .pop_front()
        .unwrap_or_else(|| json!({ "error": "no reply" }));
    axum::Json(json!({
        "choices": [{ "message": { "role": "assistant", "content": reply.to_string() } }]
    }))
}

async fn spawn_ai_mock(replies: Vec<Value>) -> String {
    let queue = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from(
        replies,
    )));
    let app = axum::Router::new()
        .route("/chat/completions", axum::routing::post(ai_mock_handler))
        .with_state(queue);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ai mock");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn ai_config(base_url: &str) -> api_server::Config {
    let mut config = api_server::Config::for_tests(PUBLIC_ORIGIN);
    config.fireworks_api_key = "test-key".to_owned();
    config.fireworks_base_url = base_url.to_owned();
    config.fireworks_model_text = "accounts/fireworks/models/test-text".to_owned();
    config.fireworks_model_vision = "accounts/fireworks/models/test-vision".to_owned();
    config
}

fn revised_blueprint_json() -> Value {
    let mut value = common::blueprint_json();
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

#[sqlx::test]
async fn revise_project_creates_version_preserves_records_and_supports_rollback(pool: PgPool) {
    let ai_base = spawn_ai_mock(vec![revised_blueprint_json()]).await;
    let app = setup_with_config(&pool, blueprint(), ai_config(&ai_base)).await;

    // Existing records must survive the revision untouched.
    let response = app
        .mock(
            Method::POST,
            "/orders",
            Some(&json!({ "customer_id": 1, "status": "paid", "total": 5 })),
            None,
        )
        .await;
    assert_eq!(response.status(), 201);

    // Owner cookie and Origin are both required.
    let response = send(
        &app.app,
        json_request(
            Method::POST,
            &format!("/api/projects/{}/revise", app.project_id),
            &json!({ "prompt": "Add loyalty points" }),
        ),
    )
    .await;
    assert_eq!(response.status(), 403);
    let mut no_origin = json_request(
        Method::POST,
        &format!("/api/projects/{}/revise", app.project_id),
        &json!({ "prompt": "Add loyalty points" }),
    );
    no_origin
        .headers_mut()
        .insert("cookie", app.cookie.parse().expect("cookie"));
    let response = send(&app.app, no_origin).await;
    assert_eq!(response.status(), 403);
    let mut no_cookie = json_request(
        Method::POST,
        &format!("/api/projects/{}/revise", app.project_id),
        &json!({ "prompt": "Add loyalty points" }),
    );
    no_cookie
        .headers_mut()
        .insert("origin", PUBLIC_ORIGIN.parse().expect("origin"));
    let response = send(&app.app, no_cookie).await;
    assert_eq!(response.status(), 401);

    let response = app
        .owner(
            Method::POST,
            "/revise",
            Some(&json!({ "prompt": "Add loyalty points to customers and a loyalty screen" })),
        )
        .await;
    assert_eq!(response.status(), 201);
    let body = json_of(response).await;
    assert_eq!(body["version"], json!(2));
    assert!(
        body["summary"]
            .as_str()
            .is_some_and(|summary| summary.contains("loyalty_points"))
    );
    assert!(
        body["diff"]["added"]
            .as_array()
            .is_some_and(|added| added.contains(&json!("field customers.loyalty_points")))
    );
    assert!(
        body["diff"]["changed"]
            .as_array()
            .is_some_and(|changed| changed.contains(&json!("endpoint customers.list")))
    );
    assert_eq!(
        body["ai_model"],
        json!("accounts/fireworks/models/test-text")
    );
    assert!(body["ai_latency_ms"].is_u64());

    let view = json_of(app.owner(Method::GET, "", None).await).await;
    assert_eq!(view["project"]["current_version"], json!(2));
    let customers = view["blueprint"]["resources"][0]
        .as_object()
        .expect("customers");
    let fields = customers["fields"].as_array().expect("fields");
    let points = fields
        .iter()
        .find(|field| field["name"] == "loyalty_points")
        .expect("loyalty_points field");
    assert_eq!(points["provenance"], json!("ai_inferred"));
    let id_field = fields
        .iter()
        .find(|field| field["name"] == "id")
        .expect("id field");
    assert_eq!(id_field["provenance"], json!("schema_verified"));

    // Records are preserved and readable through the revised schema.
    let response = app.mock(Method::GET, "/orders/3", None, None).await;
    assert_eq!(response.status(), 200);
    let response = app.mock(Method::GET, "/orders", None, None).await;
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("3"));
    let response = app.mock(Method::GET, "/customers/1", None, None).await;
    assert_eq!(response.status(), 200);
    let customer = json_of(response).await;
    assert_eq!(customer["loyalty_points"], json!(0));
    assert_eq!(customer["name"], json!("Ava Mercer"));

    let versions = json_of(app.owner(Method::GET, "/versions", None).await).await;
    assert_eq!(versions["versions"][0]["version"], json!(2));
    assert_eq!(versions["versions"][0]["created_by"], json!("ai_revision"));

    // One-click rollback to version 1 hides the new field again.
    let response = app
        .owner(Method::POST, "/rollback", Some(&json!({ "to_version": 1 })))
        .await;
    assert_eq!(response.status(), 201);
    assert_eq!(json_of(response).await["version"], json!(3));
    let response = app.mock(Method::GET, "/customers/1", None, None).await;
    assert_eq!(response.status(), 200);
    let customer = json_of(response).await;
    assert!(customer.get("loyalty_points").is_none());
    assert_eq!(customer["name"], json!("Ava Mercer"));
}

#[sqlx::test]
async fn revise_project_reports_ai_disabled_and_validation_failures(pool: PgPool) {
    // Without an API key the endpoint reports ai_disabled.
    let app = setup(&pool, blueprint()).await;
    let response = app
        .owner(
            Method::POST,
            "/revise",
            Some(&json!({ "prompt": "Add a field" })),
        )
        .await;
    assert_eq!(response.status(), 503);
    assert_eq!(json_of(response).await["code"], json!("ai_disabled"));

    // The model gets one corrective retry, then the request fails visibly.
    let mut invalid = revised_blueprint_json();
    invalid["endpoints"][0]["path"] = json!("/wrong");
    let ai_base = spawn_ai_mock(vec![invalid.clone(), invalid]).await;
    let app = app.rebuild_with_config(ai_config(&ai_base));
    let response = app
        .owner(
            Method::POST,
            "/revise",
            Some(&json!({ "prompt": "Break the blueprint" })),
        )
        .await;
    assert_eq!(response.status(), 422);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("validation_failed"));
    assert!(
        body["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
    );

    let response = app
        .owner(Method::POST, "/revise", Some(&json!({ "prompt": "  " })))
        .await;
    assert_eq!(response.status(), 422);
}

#[sqlx::test]
async fn ai_input_modes_through_api_with_mock_provider(pool: PgPool) {
    // Notes mode: everything is AI-inferred.
    let ai_base = spawn_ai_mock(vec![common::blueprint_json(), common::blueprint_json()]).await;
    let app = setup_with_config(&pool, blueprint(), ai_config(&ai_base)).await;
    let response = send(
        &app.app,
        attach_ip(
            json_request(
                Method::POST,
                "/api/projects",
                &json!({ "source": { "kind": "notes", "text": "A shop API for customers and orders." } }),
            ),
            "203.0.113.60",
        ),
    )
    .await;
    let status = response.status();
    let body = json_of(response).await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["import_report"]["kind"], json!("notes"));
    assert_eq!(body["import_report"]["verified_items"], json!(0));
    assert!(
        body["import_report"]["inferred_items"]
            .as_u64()
            .unwrap_or(0)
            > 10
    );
    assert_eq!(
        body["import_report"]["ai_model"],
        json!("accounts/fireworks/models/test-text")
    );

    // Image mode: multipart upload goes to the vision model.
    let boundary = "----mocksmithimage";
    let mut png_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\nimage\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"screen.png\"\r\nContent-Type: image/png\r\n\r\n"
    )
    .into_bytes();
    png_body.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0]);
    png_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/projects")
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(png_body))
        .expect("request");
    let response = send(&app.app, attach_ip(request, "203.0.113.61")).await;
    assert_eq!(response.status(), 201);
    let body = json_of(response).await;
    assert_eq!(body["import_report"]["kind"], json!("image"));
    assert_eq!(
        body["import_report"]["ai_model"],
        json!("accounts/fireworks/models/test-vision")
    );
    let project_id = body["project"]["id"].as_str().expect("id").to_owned();
    let response = send(
        &app.app,
        attach_ip(
            plain_request(Method::GET, &format!("/api/m/{project_id}/customers")),
            "203.0.113.62",
        ),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-total-count").as_deref(), Some("2"));
}
