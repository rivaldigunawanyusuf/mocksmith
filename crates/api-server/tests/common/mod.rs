#![allow(dead_code)]

use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use api_server::{Config, build_app};
use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::request::Builder;
use axum::http::{Method, Request, Response};
use core_types::ProjectBlueprint;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use storage::PgPool;
use tower::ServiceExt;

pub const OWNER_TOKEN: &str = "owner-secret-token-for-tests";
pub const PUBLIC_ORIGIN: &str = "http://localhost:8080";

fn crud_endpoints(resource: &str, primary_key: &str) -> Vec<Value> {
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

/// Blueprint with mock auth enabled and `customers.list` protected.
pub fn auth_blueprint() -> ProjectBlueprint {
    let mut value = blueprint_json();
    value["auth"]["enabled"] = json!(true);
    value["endpoints"][0]["auth_required"] = json!(true);
    let blueprint: ProjectBlueprint =
        serde_json::from_value(value).expect("auth blueprint deserializes");
    blueprint.validate().expect("auth blueprint is valid");
    blueprint
}

/// Blueprint whose customer list returns a bare array.
pub fn bare_array_blueprint() -> ProjectBlueprint {
    let mut value = blueprint_json();
    value["endpoints"][0]["response_shape"] = json!("bare_array");
    let blueprint: ProjectBlueprint =
        serde_json::from_value(value).expect("bare array blueprint deserializes");
    blueprint.validate().expect("bare array blueprint is valid");
    blueprint
}

/// Second revision: drops the custom health endpoint.
pub fn blueprint_v2() -> ProjectBlueprint {
    let mut blueprint = blueprint();
    blueprint.name = "Shop API v2".to_owned();
    blueprint
        .endpoints
        .retain(|endpoint| endpoint.id != "custom.health");
    blueprint.validate().expect("v2 blueprint is valid");
    blueprint
}

pub fn owner_cookie(project_id: &str) -> String {
    format!("ms_owner_{project_id}={OWNER_TOKEN}")
}

pub struct TestApp {
    pub app: Router,
    pub pool: PgPool,
    pub project_id: String,
    pub cookie: String,
    counter: Arc<AtomicU32>,
}

pub async fn setup(pool: &PgPool, blueprint: ProjectBlueprint) -> TestApp {
    setup_with_config(pool, blueprint, Config::for_tests(PUBLIC_ORIGIN)).await
}

pub async fn setup_with_config(
    pool: &PgPool,
    blueprint: ProjectBlueprint,
    config: Config,
) -> TestApp {
    storage::migrate(pool).await.expect("migrations run");
    let app = build_app(config, pool.clone());
    let project_id = "proj00000001".to_owned();
    let new_project =
        api_server::management::new_project(&project_id, "Shop API", blueprint, OWNER_TOKEN, 72);
    storage::projects::create_project(pool, new_project)
        .await
        .expect("project created");
    TestApp {
        app,
        pool: pool.clone(),
        cookie: owner_cookie(&project_id),
        project_id,
        counter: Arc::new(AtomicU32::new(0)),
    }
}

pub fn attach_ip(mut request: Request<Body>, ip: &str) -> Request<Body> {
    let addr = SocketAddr::from_str(&format!("{ip}:40000")).expect("socket address");
    request.extensions_mut().insert(ConnectInfo(addr));
    request
}

pub fn json_request(method: Method, uri: &str, body: &Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

pub fn plain_request(method: Method, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request")
}

pub fn owner_request(
    method: Method,
    uri: &str,
    cookie: &str,
    body: Option<&Value>,
) -> Request<Body> {
    let mut builder: Builder = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header("cookie", cookie);
    if method != Method::GET {
        builder = builder.header("origin", PUBLIC_ORIGIN);
    }
    match body {
        Some(value) => builder
            .header("content-type", "application/json")
            .body(Body::from(value.to_string()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

pub async fn send(app: &Router, request: Request<Body>) -> Response<Body> {
    app.clone().oneshot(request).await.expect("router response")
}

pub async fn json_of(response: Response<Body>) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
}

pub async fn body_text(response: Response<Body>) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn header(response: &Response<Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

impl TestApp {
    /// Rebuilds the router with a different config while keeping the same project.
    pub fn rebuild_with_config(&self, config: Config) -> TestApp {
        TestApp {
            app: build_app(config, self.pool.clone()),
            pool: self.pool.clone(),
            project_id: self.project_id.clone(),
            cookie: self.cookie.clone(),
            counter: self.counter.clone(),
        }
    }

    pub fn mock_uri(&self, path: &str) -> String {
        format!("/api/m/{}{}", self.project_id, path)
    }

    pub async fn mock_from(
        &self,
        ip: &str,
        method: Method,
        path: &str,
        body: Option<&Value>,
        bearer: Option<&str>,
    ) -> Response<Body> {
        let uri = self.mock_uri(path);
        let mut request = match body {
            Some(value) => json_request(method.clone(), &uri, value),
            None => plain_request(method, &uri),
        };
        if let Some(token) = bearer {
            request.headers_mut().insert(
                "authorization",
                format!("Bearer {token}").parse().expect("header"),
            );
        }
        send(&self.app, attach_ip(request, ip)).await
    }

    /// Sends a mock request from a rotating client IP so tests stay under the rate limit.
    pub async fn mock(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        bearer: Option<&str>,
    ) -> Response<Body> {
        let index = self.counter.fetch_add(1, Ordering::Relaxed);
        let ip = format!("198.51.100.{}", (index % 200) + 1);
        self.mock_from(&ip, method, path, body, bearer).await
    }

    pub async fn owner(&self, method: Method, path: &str, body: Option<&Value>) -> Response<Body> {
        let uri = format!("/api/projects/{}{}", self.project_id, path);
        send(&self.app, owner_request(method, &uri, &self.cookie, body)).await
    }

    pub async fn log_count(&self) -> i64 {
        storage::logs::count_request_logs(&self.pool, &self.project_id)
            .await
            .expect("log count")
    }
}

pub struct SseReader {
    body: Body,
    buffer: String,
}

impl SseReader {
    pub fn new(body: Body) -> Self {
        Self {
            body,
            buffer: String::new(),
        }
    }

    pub async fn next_event(&mut self) -> Option<(String, Value)> {
        loop {
            if let Some(index) = self.buffer.find("\n\n") {
                let block = self.buffer[..index].to_owned();
                self.buffer.drain(..index + 2);
                if let Some(parsed) = parse_sse_block(&block) {
                    return Some(parsed);
                }
                continue;
            }
            let frame = tokio::time::timeout(Duration::from_secs(5), self.body.frame())
                .await
                .ok()??
                .ok()?;
            if let Ok(data) = frame.into_data() {
                self.buffer.push_str(&String::from_utf8_lossy(&data));
            }
        }
    }
}

fn parse_sse_block(block: &str) -> Option<(String, Value)> {
    let mut event = None;
    let mut data = String::new();
    for line in block.lines() {
        if let Some(rest) = line.strip_prefix("event:") {
            event = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.trim_start());
        }
    }
    let event = event?;
    let value = serde_json::from_str(&data).unwrap_or(Value::Null);
    Some((event, value))
}
