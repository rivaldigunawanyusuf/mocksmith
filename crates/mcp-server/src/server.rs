//! MCP Streamable HTTP endpoint (protocol 2026-07-28) as a thin JSON-RPC handler.
//!
//! Exposes sandbox CRUD tools over one project's mock dataset. Owner-only operations are
//! never reachable from here.

use std::time::Instant;

use axum::http::header::{HeaderName, HeaderValue};
use axum::http::{HeaderMap, StatusCode};
use core_types::{
    ApiError, ErrorCode, FieldError, IdStrategy, Origin, RecordOp, RecordsChangedEvent,
    SeedResetEvent, SseEvent, TrafficEvent,
};
use mock_router::runtime::ProjectRuntime;
use mock_router::validate::{self, WriteMode};
use mock_router::{AppState, query, redact, rules};
use serde_json::{Map, Value, json};
use storage::{StorageError, records};
use time::OffsetDateTime;

pub const PROTOCOL_VERSION: &str = "2026-07-28";
pub const SERVER_NAME: &str = "mocksmith";
pub const INSTRUCTIONS: &str = "Sandbox data only. Writes change this project's mock dataset. Call reset_sandbox to restore the seed.";

/// Transport-level response returned to the HTTP layer.
#[derive(Debug, Clone)]
pub struct McpResponse {
    pub status: StatusCode,
    pub body: Option<Value>,
    pub headers: Vec<(HeaderName, HeaderValue)>,
}

impl McpResponse {
    fn json(status: StatusCode, body: Value) -> Self {
        Self {
            status,
            body: Some(body),
            headers: Vec::new(),
        }
    }

    fn empty(status: StatusCode) -> Self {
        Self {
            status,
            body: None,
            headers: Vec::new(),
        }
    }

    pub fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value.into()),
        ) {
            self.headers.push((name, value));
        }
        self
    }
}

fn problem_response(error: &ApiError) -> McpResponse {
    let mut response = McpResponse::json(
        StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        serde_json::to_value(error.to_problem()).unwrap_or(Value::Null),
    );
    response.headers.push((
        HeaderName::from_static("content-type"),
        HeaderValue::from_static(core_types::ProblemDetails::CONTENT_TYPE),
    ));
    response
}

fn rpc_result(id: Value, result: Value) -> McpResponse {
    McpResponse::json(
        StatusCode::OK,
        json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn rpc_error(id: Value, code: i32, message: &str) -> McpResponse {
    McpResponse::json(
        StatusCode::OK,
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    )
}

/// Handles one POST to `/api/mcp/{project_id}`.
pub async fn handle_post(
    state: &AppState,
    public_origin: &str,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> McpResponse {
    if let Some(origin) = headers.get("origin").and_then(|value| value.to_str().ok())
        && origin != public_origin
    {
        return problem_response(&ApiError::new(
            ErrorCode::Forbidden,
            "origin is not allowed for this endpoint",
        ));
    }

    let runtime = match state.runtimes.get_or_load(&state.pool, project_id).await {
        Ok(Some(runtime)) => runtime,
        Ok(None) => {
            return problem_response(&ApiError::new(
                ErrorCode::ProjectNotFound,
                format!("project '{project_id}' was not found or has expired"),
            ));
        }
        Err(error) => {
            tracing::error!(%error, "failed to load project runtime for MCP");
            return problem_response(&internal_error());
        }
    };
    if runtime.is_expired(OffsetDateTime::now_utc()) {
        state.runtimes.invalidate(project_id);
        return problem_response(&ApiError::new(
            ErrorCode::ProjectNotFound,
            format!("project '{project_id}' has expired"),
        ));
    }

    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return rpc_error(Value::Null, -32700, "Parse error");
    };
    let Some(object) = message.as_object() else {
        return rpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected a single object",
        );
    };
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return rpc_error(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: missing method",
        );
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);

    // Notifications have no id and expect no response body.
    let Some(id) = id else {
        return McpResponse::empty(StatusCode::ACCEPTED);
    };

    match method {
        "initialize" | "server/discover" => rpc_result(id, discovery_result()),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(
            id,
            json!({ "tools": tools_for_blueprint(&runtime.blueprint) }),
        ),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return rpc_error(id, -32602, "Invalid params: missing tool name");
            };
            let arguments = match params.get("arguments") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(map)) => map.clone(),
                Some(_) => {
                    return rpc_error(id, -32602, "Invalid params: arguments must be an object");
                }
            };
            match call_tool(state, &runtime, project_id, name, &arguments).await {
                Ok(result) => rpc_result(id, result),
                Err(ToolError::UnknownTool) => {
                    rpc_error(id, -32602, &format!("Unknown tool: {name}"))
                }
            }
        }
        other => rpc_error(id, -32601, &format!("Method not found: {other}")),
    }
}

fn discovery_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS
    })
}

/// The fixed tool catalog, with resource enums filled from the active blueprint.
pub fn tools_for_blueprint(blueprint: &core_types::ProjectBlueprint) -> Vec<Value> {
    let resource_names: Vec<String> = blueprint
        .resources
        .iter()
        .map(|resource| resource.name.clone())
        .collect();
    let resource_schema = json!({ "type": "string", "enum": resource_names });
    let id_schema = json!({ "type": ["integer", "string"], "description": "Record primary key" });
    let data_schema = json!({
        "type": "object",
        "description": "Field values validated against the resource schema"
    });

    vec![
        json!({
            "name": "describe_api",
            "description": "Describe this mock API: resources, fields, endpoints, auth, and row counts. Call this first.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        }),
        json!({
            "name": "list_records",
            "description": format!(
                "List records for one resource ({}). Supports page, limit, search, sort (comma separated, prefix with - for descending), and typed field filters.",
                resource_names.join(", ")
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "resource": resource_schema,
                    "page": { "type": "integer", "minimum": 1 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "search": { "type": "string" },
                    "sort": { "type": "string" },
                    "filters": { "type": "object", "additionalProperties": { "type": ["string", "number", "boolean"] } }
                },
                "required": ["resource"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        }),
        json!({
            "name": "get_record",
            "description": "Fetch one record by primary key.",
            "inputSchema": {
                "type": "object",
                "properties": { "resource": resource_schema, "id": id_schema },
                "required": ["resource", "id"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        }),
        json!({
            "name": "create_record",
            "description": "Create a record. The server assigns the primary key and timestamps. Changes sandbox data only.",
            "inputSchema": {
                "type": "object",
                "properties": { "resource": resource_schema, "data": data_schema },
                "required": ["resource", "data"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false }
        }),
        json!({
            "name": "update_record",
            "description": "Partially update a record. Only the provided fields change. Changes sandbox data only.",
            "inputSchema": {
                "type": "object",
                "properties": { "resource": resource_schema, "id": id_schema, "data": data_schema },
                "required": ["resource", "id", "data"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false }
        }),
        json!({
            "name": "delete_record",
            "description": "Delete a record. Refuses when other records still reference it. Changes sandbox data only.",
            "inputSchema": {
                "type": "object",
                "properties": { "resource": resource_schema, "id": id_schema },
                "required": ["resource", "id"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
        }),
        json!({
            "name": "reset_sandbox",
            "description": "Restore every resource to the blueprint's seed rows. Safe to call repeatedly.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false }
        }),
    ]
}

enum ToolError {
    UnknownTool,
}

async fn call_tool(
    state: &AppState,
    runtime: &ProjectRuntime,
    project_id: &str,
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let known = matches!(
        name,
        "describe_api"
            | "list_records"
            | "get_record"
            | "create_record"
            | "update_record"
            | "delete_record"
            | "reset_sandbox"
    );
    if !known {
        return Err(ToolError::UnknownTool);
    }

    let started = Instant::now();
    let result = execute_tool(state, runtime, project_id, name, arguments).await;
    let duration_ms = started.elapsed().as_millis() as u64;
    let (status, response, resource) = match result {
        Ok((value, resource)) => (200u16, tool_ok_value(value), resource),
        Err(error) => (error.status(), tool_error_value(&error), None),
    };
    log_mcp_call(
        state,
        runtime,
        project_id,
        name,
        arguments,
        status,
        duration_ms,
        &response,
        resource,
    )
    .await;
    Ok(response)
}

async fn execute_tool(
    state: &AppState,
    runtime: &ProjectRuntime,
    project_id: &str,
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<(Value, Option<String>), ApiError> {
    match name {
        "describe_api" => {
            let counts = records::count_records_by_resource(&state.pool, project_id)
                .await
                .map_err(storage_failure)?;
            let resources: Vec<Value> = runtime
                .blueprint
                .resources
                .iter()
                .map(|resource| {
                    json!({
                        "name": resource.name,
                        "label": resource.label,
                        "description": resource.description,
                        "primary_key": resource.primary_key,
                        "id_strategy": resource.id_strategy,
                        "record_count": counts.get(&resource.name).copied().unwrap_or(0),
                        "fields": resource.fields.iter().map(|field| json!({
                            "name": field.name,
                            "type": field.ty,
                            "required": field.required,
                            "nullable": field.nullable,
                            "read_only": field.read_only,
                            "unique": field.unique,
                            "enum_values": field.enum_values,
                            "description": field.description,
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let endpoints: Vec<Value> = runtime
                .blueprint
                .endpoints
                .iter()
                .map(|endpoint| {
                    json!({
                        "id": endpoint.id,
                        "method": endpoint.method,
                        "path": endpoint.path,
                        "resource": endpoint.resource,
                        "action": endpoint.action,
                        "auth_required": endpoint.auth_required,
                        "summary": endpoint.summary,
                        "response_shape": endpoint.response_shape,
                    })
                })
                .collect();
            let screens: Vec<Value> = runtime
                .blueprint
                .screens
                .iter()
                .map(|screen| json!({ "id": screen.id, "name": screen.name, "endpoint_ids": screen.endpoint_ids }))
                .collect();
            Ok((
                json!({
                    "name": runtime.blueprint.name,
                    "description": runtime.blueprint.description,
                    "auth": { "enabled": runtime.blueprint.auth.enabled },
                    "resources": resources,
                    "endpoints": endpoints,
                    "screens": screens,
                    "instructions": INSTRUCTIONS,
                }),
                None,
            ))
        }
        "list_records" => {
            let resource = resource_arg(runtime, arguments)?;
            let mut pairs: Vec<(String, String)> = Vec::new();
            for key in ["page", "limit", "search", "sort"] {
                if let Some(value) = arguments.get(key)
                    && !value.is_null()
                {
                    pairs.push((key.to_owned(), scalar_to_string(value, key)?));
                }
            }
            match arguments.get("filters") {
                None | Some(Value::Null) => {}
                Some(Value::Object(filters)) => {
                    for (key, value) in filters {
                        pairs.push((key.clone(), scalar_to_string(value, key)?));
                    }
                }
                Some(_) => {
                    return Err(ApiError::validation(vec![FieldError::new(
                        "filters",
                        "type",
                        "filters must be an object",
                    )]));
                }
            }
            let query_string = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish();
            let params = query::parse_list_query(resource, Some(&query_string))
                .map_err(ApiError::validation)?;
            let stored = records::list_records(&state.pool, project_id, &resource.name)
                .await
                .map_err(storage_failure)?;
            let projected: Vec<Map<String, Value>> = stored
                .iter()
                .map(|record| validate::project_record(resource, &record.data))
                .collect();
            let result = query::apply_list(projected, &params);
            Ok((
                json!({
                    "data": result.data,
                    "meta": {
                        "page": result.page,
                        "limit": result.limit,
                        "total": result.total,
                        "total_pages": result.total_pages,
                    }
                }),
                Some(resource.name.clone()),
            ))
        }
        "get_record" => {
            let resource = resource_arg(runtime, arguments)?;
            let key = key_arg(arguments)?;
            let record = records::get_record(&state.pool, project_id, &resource.name, &key)
                .await
                .map_err(storage_failure)?
                .ok_or_else(|| rules::record_not_found(resource, &key))?;
            Ok((
                Value::Object(validate::project_record(resource, &record.data)),
                Some(resource.name.clone()),
            ))
        }
        "create_record" => {
            let resource = resource_arg(runtime, arguments)?;
            let payload = arguments.get("data").ok_or_else(|| {
                ApiError::validation(vec![FieldError::new(
                    "data",
                    "required",
                    "data is required",
                )])
            })?;
            let values = validate::validate_payload(resource, WriteMode::Create, payload)
                .map_err(ApiError::validation)?;
            rules::check_references(state, runtime, resource, &values).await?;
            rules::check_unique(state, runtime, resource, &values, None).await?;
            rules::check_limits(state, runtime, resource).await?;
            let key = match resource.id_strategy {
                IdStrategy::Increment => {
                    records::allocate_increment_key(&state.pool, project_id, &resource.name)
                        .await
                        .map_err(storage_failure)?
                        .to_string()
                }
                IdStrategy::Uuid => uuid::Uuid::now_v7().to_string(),
            };
            let mut data = values;
            data.insert(
                resource.primary_key.clone(),
                validate::key_value_for(resource, &key),
            );
            validate::apply_create_timestamps(resource, &mut data, &rules::now_rfc3339());
            let record =
                records::create_record(&state.pool, project_id, &resource.name, &key, data)
                    .await
                    .map_err(|error| match error {
                        StorageError::DuplicateKey { .. } => {
                            ApiError::new(ErrorCode::UniqueViolation, "record key already exists")
                        }
                        other => storage_failure(other),
                    })?;
            publish_record_change(
                state,
                runtime,
                project_id,
                &resource.name,
                RecordOp::Create,
                validate::key_value_for(resource, &key),
            );
            Ok((
                Value::Object(validate::project_record(resource, &record.data)),
                Some(resource.name.clone()),
            ))
        }
        "update_record" => {
            let resource = resource_arg(runtime, arguments)?;
            let key = key_arg(arguments)?;
            let payload = arguments.get("data").ok_or_else(|| {
                ApiError::validation(vec![FieldError::new(
                    "data",
                    "required",
                    "data is required",
                )])
            })?;
            let existing = records::get_record(&state.pool, project_id, &resource.name, &key)
                .await
                .map_err(storage_failure)?
                .ok_or_else(|| rules::record_not_found(resource, &key))?;
            let values = validate::validate_payload(resource, WriteMode::Update, payload)
                .map_err(ApiError::validation)?;
            rules::check_references(state, runtime, resource, &values).await?;
            rules::check_unique(state, runtime, resource, &values, Some(&key)).await?;
            let mut data = validate::project_record(resource, &existing.data);
            for (field, value) in values {
                data.insert(field, value);
            }
            data.insert(
                resource.primary_key.clone(),
                validate::key_value_for(resource, &key),
            );
            validate::apply_update_timestamp(resource, &mut data, &rules::now_rfc3339());
            let record =
                records::update_record(&state.pool, project_id, &resource.name, &key, data)
                    .await
                    .map_err(storage_failure)?
                    .ok_or_else(|| rules::record_not_found(resource, &key))?;
            publish_record_change(
                state,
                runtime,
                project_id,
                &resource.name,
                RecordOp::Update,
                validate::key_value_for(resource, &key),
            );
            Ok((
                Value::Object(validate::project_record(resource, &record.data)),
                Some(resource.name.clone()),
            ))
        }
        "delete_record" => {
            let resource = resource_arg(runtime, arguments)?;
            let key = key_arg(arguments)?;
            let _existing = records::get_record(&state.pool, project_id, &resource.name, &key)
                .await
                .map_err(storage_failure)?
                .ok_or_else(|| rules::record_not_found(resource, &key))?;
            rules::check_referenced_by(state, runtime, resource, &key).await?;
            let deleted = records::delete_record(&state.pool, project_id, &resource.name, &key)
                .await
                .map_err(storage_failure)?;
            if !deleted {
                return Err(rules::record_not_found(resource, &key));
            }
            publish_record_change(
                state,
                runtime,
                project_id,
                &resource.name,
                RecordOp::Delete,
                validate::key_value_for(resource, &key),
            );
            Ok((
                json!({ "deleted": true, "resource": resource.name, "id": validate::key_value_for(resource, &key) }),
                Some(resource.name.clone()),
            ))
        }
        "reset_sandbox" => {
            let counts = storage::projects::seed_reset(&state.pool, project_id)
                .await
                .map_err(|error| match error {
                    StorageError::ProjectNotFound(_) => {
                        ApiError::new(ErrorCode::ProjectNotFound, "project was not found")
                    }
                    other => storage_failure(other),
                })?;
            state.events.publish(
                project_id,
                SseEvent::SeedReset(SeedResetEvent {
                    resources: counts.clone(),
                }),
            );
            Ok((json!({ "resources": counts }), None))
        }
        _ => Err(internal_error()),
    }
}

fn resource_arg<'a>(
    runtime: &'a ProjectRuntime,
    arguments: &Map<String, Value>,
) -> Result<&'a core_types::Resource, ApiError> {
    let name = arguments
        .get("resource")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ApiError::validation(vec![FieldError::new(
                "resource",
                "required",
                "resource name is required",
            )])
        })?;
    runtime.blueprint.resource(name).ok_or_else(|| {
        ApiError::new(
            ErrorCode::RouteNotFound,
            format!("resource '{name}' does not exist"),
        )
    })
}

fn key_arg(arguments: &Map<String, Value>) -> Result<String, ApiError> {
    match arguments.get("id") {
        Some(Value::String(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Number(number)) => Ok(number.to_string()),
        _ => Err(ApiError::validation(vec![FieldError::new(
            "id",
            "required",
            "id must be a string or number",
        )])),
    }
}

fn scalar_to_string(value: &Value, field: &str) -> Result<String, ApiError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        _ => Err(ApiError::validation(vec![FieldError::new(
            field,
            "type",
            "must be a string, number, or boolean",
        )])),
    }
}

fn publish_record_change(
    state: &AppState,
    runtime: &ProjectRuntime,
    project_id: &str,
    resource: &str,
    op: RecordOp,
    key: Value,
) {
    let _ = runtime;
    state.events.publish(
        project_id,
        SseEvent::RecordsChanged(RecordsChangedEvent {
            resource: resource.to_owned(),
            op,
            key,
            origin: Origin::Mcp,
        }),
    );
}

fn screen_ids_for_resource(runtime: &ProjectRuntime, resource: &str) -> Vec<String> {
    let prefix = format!("{resource}.");
    runtime
        .blueprint
        .screens
        .iter()
        .filter(|screen| {
            screen
                .endpoint_ids
                .iter()
                .any(|endpoint_id| endpoint_id.starts_with(&prefix))
        })
        .map(|screen| screen.id.clone())
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn log_mcp_call(
    state: &AppState,
    runtime: &ProjectRuntime,
    project_id: &str,
    tool: &str,
    arguments: &Map<String, Value>,
    status: u16,
    duration_ms: u64,
    response: &Value,
    resource: Option<String>,
) {
    let endpoint_id = format!("mcp.{tool}");
    let path = format!("/api/mcp/{project_id}");
    let limit = state.config.log_body_limit;
    let preview_limit = state.config.preview_limit;
    let request_text =
        serde_json::to_string(&redact::redact_json(&Value::Object(arguments.clone()))).ok();
    let response_text = serde_json::to_string(&redact::redact_json(response)).ok();
    let response_size_bytes = response_text.as_ref().map_or(0, |text| text.len() as u64);

    let log = storage::NewRequestLog {
        project_id: project_id.to_owned(),
        method: core_types::HttpMethod::Post,
        path: path.clone(),
        query: None,
        endpoint_id: Some(endpoint_id.clone()),
        status,
        duration_ms,
        simulated_delay_ms: 0,
        chaos: Vec::new(),
        origin: Origin::Mcp,
        client_ip_hash: None,
        request_headers: Map::new(),
        request_body: request_text
            .as_deref()
            .map(|text| redact::truncate_bytes(text, limit)),
        response_body: response_text
            .as_deref()
            .map(|text| redact::truncate_bytes(text, limit)),
        response_size_bytes,
    };
    let log_id = match storage::logs::insert_request_log(&state.pool, &log).await {
        Ok(id) => id,
        Err(error) => {
            tracing::error!(%error, "failed to persist MCP request log");
            0
        }
    };
    let screen_ids = resource
        .as_deref()
        .map(|name| screen_ids_for_resource(runtime, name))
        .unwrap_or_default();
    state.events.publish(
        project_id,
        SseEvent::Request(TrafficEvent {
            log_id,
            received_at: OffsetDateTime::now_utc(),
            method: core_types::HttpMethod::Post,
            path,
            endpoint_id,
            status,
            duration_ms,
            simulated_delay_ms: 0,
            chaos: Vec::new(),
            origin: Origin::Mcp,
            resource,
            screen_ids,
            request_headers: Map::new(),
            request_body_preview: request_text
                .as_deref()
                .map(|text| redact::truncate_bytes(text, preview_limit)),
            response_body_preview: response_text
                .as_deref()
                .map(|text| redact::truncate_bytes(text, preview_limit)),
            response_size_bytes,
        }),
    );
}

fn tool_ok_value(value: Value) -> Value {
    let text = serde_json::to_string(&value).unwrap_or_default();
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": value,
        "isError": false
    })
}

fn tool_error_value(error: &ApiError) -> Value {
    let problem = error.to_problem();
    let text = serde_json::to_string(&problem).unwrap_or_default();
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": true
    })
}

fn internal_error() -> ApiError {
    ApiError::new(
        ErrorCode::InternalError,
        "the request could not be completed",
    )
}

fn storage_failure(error: StorageError) -> ApiError {
    tracing::error!(%error, "storage failure in MCP server");
    internal_error()
}
