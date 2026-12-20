//! Owner-scoped management API: project view, versions and rollback, chaos, seed reset,
//! workspace data CRUD, request logs, and the mock test-token helper.

use std::sync::Arc;
use std::time::Instant;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use ai_analyzer::{AiError, AnalysisOutcome, ImportReport};
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, FromRequest, Multipart, Path, Request, State};
use axum::http::header::{CONTENT_TYPE, COOKIE, ORIGIN};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use core_types::{
    ApiError, BlueprintVersionEvent, ChaosChangedEvent, ChaosConfig, EndpointChaos, ErrorCode,
    ExportFormat, FieldError, Origin, ProblemDetails, RecordOp, RecordsChangedEvent,
    SeedResetEvent, SseEvent, TrafficEvent, VerifyProgressEvent, VersionAuthor,
};
use mock_router::auth;
use mock_router::rules;
use mock_router::validate::{self, WriteMode};
use mock_router::{ProjectRuntime, query, redact};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use storage::projects::{self, NewProject, Project};
use storage::{StorageError, logs, records, versions};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;

use crate::ServerState;

/// Owner cookie prefix: `ms_owner_<project_id>`.
pub fn owner_cookie_name(project_id: &str) -> String {
    format!("ms_owner_{project_id}")
}

/// Generates a 32-byte owner token rendered as lowercase hex.
pub fn generate_owner_token() -> String {
    to_hex(&random_bytes(32))
}

/// Generates a 32-byte per-project JWT secret.
pub fn generate_jwt_secret() -> Vec<u8> {
    random_bytes(32)
}

/// SHA-256 hex of an owner token; only this hash is stored.
pub fn hash_owner_token(token: &str) -> String {
    sha256_hex(token)
}

pub fn new_project(
    id: &str,
    name: &str,
    blueprint: core_types::ProjectBlueprint,
    owner_token: &str,
    ttl_hours: i64,
) -> NewProject {
    NewProject {
        id: id.to_owned(),
        name: name.to_owned(),
        owner_token_hash: hash_owner_token(owner_token),
        jwt_secret: generate_jwt_secret(),
        blueprint,
        ttl: time::Duration::hours(ttl_hours),
    }
}

pub fn management_router(state: ServerState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route(
            "/api/projects/{project_id}",
            get(get_project).patch(patch_project),
        )
        .route("/api/projects/{project_id}/versions", get(list_versions))
        .route(
            "/api/projects/{project_id}/versions/{version}",
            get(get_version),
        )
        .route("/api/projects/{project_id}/rollback", post(rollback))
        .route(
            "/api/projects/{project_id}/versions/{version}/rollback",
            post(rollback_to_version_path),
        )
        .route(
            "/api/projects/{project_id}/chaos/{endpoint_id}",
            put(put_chaos),
        )
        .route(
            "/api/projects/{project_id}/chaos",
            axum::routing::delete(delete_chaos),
        )
        .route("/api/projects/{project_id}/reset", post(reset_seed))
        .route("/api/projects/{project_id}/reset-seed", post(reset_seed))
        .route(
            "/api/projects/{project_id}/data/{resource}",
            get(list_data).post(create_data),
        )
        .route(
            "/api/projects/{project_id}/data/{resource}/{key}",
            axum::routing::patch(update_data).delete(delete_data),
        )
        .route("/api/projects/{project_id}/logs", get(list_logs))
        .route("/api/projects/{project_id}/logs/{log_id}", get(get_log))
        .route("/api/presets", get(list_presets))
        .route("/api/projects/preset/{slug}", post(create_preset_project))
        .route("/api/projects", post(create_project))
        .route("/api/projects/{project_id}/revise", post(revise_project))
        .route("/api/projects/{project_id}/test-token", post(test_token))
        .route("/api/projects/{project_id}/events", get(crate::sse::events))
        .route(
            "/api/projects/{project_id}/export/{format}",
            get(export_project),
        )
        .route("/api/projects/{project_id}/verify", post(verify_backend))
        .route(
            "/api/projects/{project_id}/verify-backend",
            post(verify_backend),
        )
        .route(
            "/api/projects/{project_id}/agent-readiness",
            get(agent_readiness),
        )
        .route("/api/mcp/{project_id}", get(mcp_get).post(mcp_post))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

type ApiResult = Result<Response, ApiError>;

pub(crate) fn finish(result: ApiResult) -> Response {
    match result {
        Ok(response) => response,
        Err(error) => error_response(&error),
    }
}

pub(crate) fn error_response(error: &ApiError) -> Response {
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_string(&error.to_problem()).unwrap_or_default();
    (status, [(CONTENT_TYPE, ProblemDetails::CONTENT_TYPE)], body).into_response()
}

fn json_ok(status: StatusCode, value: Value) -> Response {
    (
        status,
        [(CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "management request failed");
    ApiError::new(
        ErrorCode::InternalError,
        "the request could not be completed",
    )
}

fn project_not_found() -> ApiError {
    ApiError::new(
        ErrorCode::ProjectNotFound,
        "project was not found or has expired",
    )
}

fn unknown_resource(name: &str) -> ApiError {
    ApiError::new(
        ErrorCode::RouteNotFound,
        format!("resource '{name}' does not exist in the current blueprint"),
    )
}

fn body_required() -> ApiError {
    ApiError::validation(vec![FieldError::new(
        "",
        "required",
        "request body is required",
    )])
}

fn rfc3339(value: OffsetDateTime) -> String {
    value
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn sha256_hex(input: &str) -> String {
    to_hex(&Sha256::digest(input.as_bytes()))
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn random_bytes(len: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; len];
    if getrandom::fill(&mut bytes).is_ok() {
        return bytes;
    }
    // UUID v4 chunks are also CSPRNG-backed.
    for chunk in bytes.chunks_mut(16) {
        let id = uuid::Uuid::new_v4();
        let raw = id.as_bytes();
        let count = chunk.len().min(raw.len());
        chunk.copy_from_slice(&raw[..count]);
    }
    bytes
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let header = headers.get(COOKIE)?.to_str().ok()?;
    for part in header.split(';') {
        let part = part.trim();
        if let Some((key, value)) = part.split_once('=')
            && key.trim() == name
        {
            return Some(value.trim().to_owned());
        }
    }
    None
}

/// Verifies the owner cookie and, for state-changing requests, the `Origin` header.
pub(crate) async fn authorize_owner(
    state: &ServerState,
    headers: &HeaderMap,
    project_id: &str,
    method: &Method,
) -> Result<Project, ApiError> {
    if !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        let origin = headers.get(ORIGIN).and_then(|value| value.to_str().ok());
        if origin != Some(state.config.public_origin.as_str()) {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "origin is not allowed for this request",
            ));
        }
    }
    let Some(token) = cookie_value(headers, &owner_cookie_name(project_id)) else {
        return Err(ApiError::new(
            ErrorCode::Unauthorized,
            "owner cookie is missing",
        ));
    };
    let Some(secrets) = projects::get_project_secrets(&state.pool, project_id)
        .await
        .map_err(internal)?
    else {
        return Err(project_not_found());
    };
    let candidate = sha256_hex(&token);
    if !bool::from(
        candidate
            .as_bytes()
            .ct_eq(secrets.owner_token_hash.as_bytes()),
    ) {
        return Err(ApiError::new(
            ErrorCode::Unauthorized,
            "owner cookie is not valid",
        ));
    }
    let project = projects::get_project(&state.pool, project_id)
        .await
        .map_err(internal)?
        .ok_or_else(project_not_found)?;
    if project.expires_at <= OffsetDateTime::now_utc() {
        return Err(project_not_found());
    }
    Ok(project)
}

async fn read_json_body(
    headers: &HeaderMap,
    body: Body,
    required: bool,
) -> Result<Option<Value>, ApiError> {
    let bytes = axum::body::to_bytes(body, 1024 * 1024)
        .await
        .map_err(|_| ApiError::new(ErrorCode::PayloadTooLarge, "request body is too large"))?;
    if bytes.is_empty() {
        return if required {
            Err(body_required())
        } else {
            Ok(None)
        };
    }
    let is_json = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
    if !is_json {
        return Err(ApiError::new(
            ErrorCode::UnsupportedMediaType,
            "content-type must be application/json",
        ));
    }
    serde_json::from_slice(&bytes).map(Some).map_err(|_| {
        ApiError::new(
            ErrorCode::InputUnparseable,
            "request body is not valid JSON",
        )
    })
}

async fn load_runtime(
    state: &ServerState,
    project_id: &str,
) -> Result<Arc<ProjectRuntime>, ApiError> {
    let runtime = state
        .router
        .runtimes
        .get_or_load(&state.pool, project_id)
        .await
        .map_err(internal)?
        .ok_or_else(project_not_found)?;
    if runtime.is_expired(OffsetDateTime::now_utc()) {
        state.router.runtimes.invalidate(project_id);
        return Err(project_not_found());
    }
    Ok(runtime)
}

fn project_json(project: &Project) -> Value {
    json!({
        "id": project.id,
        "name": project.name,
        "current_version": project.current_version,
        "created_at": rfc3339(project.created_at),
        "expires_at": rfc3339(project.expires_at),
    })
}

fn version_summary_json(summary: &versions::VersionSummary) -> Value {
    json!({
        "version": summary.version,
        "parent_version": summary.parent_version,
        "created_by": summary.created_by.as_str(),
        "change_summary": summary.change_summary,
        "created_at": rfc3339(summary.created_at),
    })
}

// ---------------------------------------------------------------------------
// Health and project
// ---------------------------------------------------------------------------

pub async fn healthz(State(state): State<ServerState>) -> Response {
    let version = env!("CARGO_PKG_VERSION");
    match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
    {
        Ok(_) => json_ok(
            StatusCode::OK,
            json!({ "status": "ok", "db": "ok", "version": version }),
        ),
        Err(error) => {
            tracing::error!(%error, "health check failed");
            json_ok(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "status": "degraded", "db": "error", "version": version }),
            )
        }
    }
}

async fn get_project(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let current = versions::get_current_blueprint(&state.pool, &project_id)
                .await
                .map_err(internal)?
                .ok_or_else(|| internal("project has no current blueprint"))?;
            Ok(json_ok(
                StatusCode::OK,
                json!({
                    "project": project_json(&project),
                    "urls": {
                        "base_url": format!("{}/api/m/{}", state.config.public_origin, project.id),
                        "mcp_url": format!("{}/api/mcp/{}", state.config.public_origin, project.id),
                    },
                    "blueprint": current.blueprint,
                    "chaos": project.chaos,
                }),
            ))
        }
        .await,
    )
}

async fn patch_project(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
    body: Body,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let payload = read_json_body(&headers, body, true)
                .await?
                .ok_or_else(body_required)?;
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| {
                    ApiError::validation(vec![FieldError::new(
                        "name",
                        "required",
                        "must be a non-empty string",
                    )])
                })?;
            let updated = projects::rename_project(&state.pool, &project_id, name)
                .await
                .map_err(|error| match error {
                    StorageError::InvalidInput(message) => {
                        ApiError::new(ErrorCode::ValidationFailed, message)
                    }
                    other => internal(other),
                })?
                .ok_or_else(project_not_found)?;
            Ok(json_ok(
                StatusCode::OK,
                json!({ "project": project_json(&updated) }),
            ))
        }
        .await,
    )
}

// ---------------------------------------------------------------------------
// Versions and rollback
// ---------------------------------------------------------------------------

async fn list_versions(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let history = versions::list_versions(&state.pool, &project_id)
                .await
                .map_err(internal)?;
            let items: Vec<Value> = history.iter().map(version_summary_json).collect();
            Ok(json_ok(StatusCode::OK, json!({ "versions": items })))
        }
        .await,
    )
}

async fn get_version(
    State(state): State<ServerState>,
    Path((project_id, version)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let version = parse_version(&version)?;
            let stored = versions::get_version(&state.pool, &project_id, version)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::RecordNotFound,
                        format!("blueprint version {version} does not exist"),
                    )
                })?;
            Ok(json_ok(
                StatusCode::OK,
                json!({ "version": stored.version, "blueprint": stored.blueprint }),
            ))
        }
        .await,
    )
}

async fn rollback(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
    body: Body,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let payload = read_json_body(&headers, body, true)
                .await?
                .ok_or_else(body_required)?;
            let to_version = payload
                .get("to_version")
                .and_then(Value::as_i64)
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(|| {
                    ApiError::validation(vec![FieldError::new(
                        "to_version",
                        "required",
                        "must be an integer version number",
                    )])
                })?;
            let summary = payload
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_owned);
            perform_rollback(&state, &project_id, to_version, summary.as_deref()).await
        }
        .await,
    )
}

async fn rollback_to_version_path(
    State(state): State<ServerState>,
    Path((project_id, version)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let to_version = parse_version(&version)?;
            perform_rollback(&state, &project_id, to_version, None).await
        }
        .await,
    )
}

async fn perform_rollback(
    state: &ServerState,
    project_id: &str,
    to_version: i32,
    summary: Option<&str>,
) -> ApiResult {
    let rolled = versions::rollback_to_version(&state.pool, project_id, to_version, summary)
        .await
        .map_err(|error| match error {
            StorageError::ProjectNotFound(_) => project_not_found(),
            StorageError::VersionNotFound { .. } => ApiError::new(
                ErrorCode::RecordNotFound,
                format!("blueprint version {to_version} does not exist"),
            ),
            StorageError::Validation(errors) => ApiError::from(errors),
            other => internal(other),
        })?;
    state.router.runtimes.invalidate(project_id);
    state.router.events.publish(
        project_id,
        SseEvent::BlueprintVersion(BlueprintVersionEvent {
            version: rolled.version,
            created_by: VersionAuthor::Rollback,
            change_summary: rolled.change_summary.clone(),
        }),
    );
    Ok(json_ok(
        StatusCode::CREATED,
        json!({ "version": rolled.version }),
    ))
}

fn parse_version(raw: &str) -> Result<i32, ApiError> {
    raw.parse::<i32>()
        .ok()
        .filter(|version| *version >= 1)
        .ok_or_else(|| {
            ApiError::validation(vec![FieldError::new(
                "version",
                "invalid_value",
                "must be a positive integer",
            )])
        })
}

// ---------------------------------------------------------------------------
// Chaos
// ---------------------------------------------------------------------------

async fn put_chaos(
    State(state): State<ServerState>,
    Path((project_id, endpoint_id)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
    body: Body,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let payload = read_json_body(&headers, body, true)
                .await?
                .ok_or_else(body_required)?;
            let chaos: EndpointChaos = serde_json::from_value(payload).map_err(|_| {
                ApiError::validation(vec![FieldError::new(
                    "",
                    "invalid",
                    "body must contain require_auth, delay_ms, and force_status",
                )])
            })?;
            let current = versions::get_current_blueprint(&state.pool, &project_id)
                .await
                .map_err(internal)?
                .ok_or_else(project_not_found)?;
            let mut candidate = ChaosConfig::new();
            candidate.insert(endpoint_id.clone(), chaos);
            candidate.validate_against(&current.blueprint)?;

            let updated =
                projects::set_endpoint_chaos(&state.pool, &project_id, &endpoint_id, chaos)
                    .await
                    .map_err(|error| match error {
                        StorageError::InvalidInput(message) => {
                            ApiError::new(ErrorCode::ValidationFailed, message)
                        }
                        other => internal(other),
                    })?
                    .ok_or_else(project_not_found)?;
            state.router.runtimes.invalidate(&project_id);
            let stored = updated.chaos.get(&endpoint_id).copied();
            state.router.events.publish(
                &project_id,
                SseEvent::ChaosChanged(ChaosChangedEvent {
                    endpoint_id: endpoint_id.clone(),
                    chaos: stored,
                }),
            );
            Ok(json_ok(
                StatusCode::OK,
                json!({ "endpoint_id": endpoint_id, "chaos": stored }),
            ))
        }
        .await,
    )
}

async fn delete_chaos(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let previous = project.chaos.clone();
            let existed = projects::clear_chaos(&state.pool, &project_id)
                .await
                .map_err(internal)?;
            if !existed {
                return Err(project_not_found());
            }
            state.router.runtimes.invalidate(&project_id);
            for (endpoint_id, _) in previous.iter() {
                state.router.events.publish(
                    &project_id,
                    SseEvent::ChaosChanged(ChaosChangedEvent {
                        endpoint_id: endpoint_id.to_owned(),
                        chaos: None,
                    }),
                );
            }
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

// ---------------------------------------------------------------------------
// Seed reset
// ---------------------------------------------------------------------------

async fn reset_seed(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let counts = projects::seed_reset(&state.pool, &project_id)
                .await
                .map_err(|error| match error {
                    StorageError::ProjectNotFound(_) => project_not_found(),
                    StorageError::Validation(errors) => ApiError::from(errors),
                    other => internal(other),
                })?;
            state.router.runtimes.invalidate(&project_id);
            state.router.events.publish(
                &project_id,
                SseEvent::SeedReset(SeedResetEvent {
                    resources: counts.clone(),
                }),
            );
            Ok(json_ok(StatusCode::OK, json!({ "resources": counts })))
        }
        .await,
    )
}

// ---------------------------------------------------------------------------
// Workspace data CRUD
// ---------------------------------------------------------------------------

async fn list_data(
    State(state): State<ServerState>,
    Path((project_id, resource_name)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let runtime = load_runtime(&state, &project_id).await?;
            let resource = runtime
                .blueprint
                .resource(&resource_name)
                .ok_or_else(|| unknown_resource(&resource_name))?;
            let params =
                query::parse_list_query(resource, uri.query()).map_err(ApiError::validation)?;
            let stored = records::list_records(&state.pool, &project_id, &resource.name)
                .await
                .map_err(internal)?;
            let projected: Vec<Map<String, Value>> = stored
                .iter()
                .map(|record| validate::project_record(resource, &record.data))
                .collect();
            let result = query::apply_list(projected, &params);
            let body = json!({
                "data": result.data,
                "meta": {
                    "page": result.page,
                    "limit": result.limit,
                    "total": result.total,
                    "total_pages": result.total_pages,
                }
            });
            let mut response = json_ok(StatusCode::OK, body);
            if let Ok(value) = axum::http::HeaderValue::from_str(&result.total.to_string()) {
                response.headers_mut().insert("x-total-count", value);
            }
            Ok(response)
        }
        .await,
    )
}

async fn create_data(
    State(state): State<ServerState>,
    Path((project_id, resource_name)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
    body: Body,
) -> Response {
    finish(
        async {
            let started = Instant::now();
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let runtime = load_runtime(&state, &project_id).await?;
            let resource = runtime
                .blueprint
                .resource(&resource_name)
                .cloned()
                .ok_or_else(|| unknown_resource(&resource_name))?;
            let payload = read_json_body(&headers, body, true)
                .await?
                .ok_or_else(body_required)?;
            let values = validate::validate_payload(&resource, WriteMode::Create, &payload)
                .map_err(ApiError::validation)?;
            rules::check_references(&state.router, &runtime, &resource, &values).await?;
            rules::check_unique(&state.router, &runtime, &resource, &values, None).await?;
            rules::check_limits(&state.router, &runtime, &resource).await?;

            let key = match resource.id_strategy {
                core_types::IdStrategy::Increment => {
                    records::allocate_increment_key(&state.pool, &project_id, &resource.name)
                        .await
                        .map_err(internal)?
                        .to_string()
                }
                core_types::IdStrategy::Uuid => uuid::Uuid::now_v7().to_string(),
            };
            let mut data = values;
            data.insert(
                resource.primary_key.clone(),
                validate::key_value_for(&resource, &key),
            );
            validate::apply_create_timestamps(&resource, &mut data, &rules::now_rfc3339());
            let record =
                records::create_record(&state.pool, &project_id, &resource.name, &key, data)
                    .await
                    .map_err(|error| match error {
                        StorageError::DuplicateKey { .. } => {
                            ApiError::new(ErrorCode::UniqueViolation, "record key already exists")
                        }
                        other => internal(other),
                    })?;
            let response_body = Value::Object(validate::project_record(&resource, &record.data));
            let key_value = validate::key_value_for(&resource, &key);
            let path = format!("/api/projects/{project_id}/data/{resource_name}");
            let endpoint_id = format!("{}.create", resource.name);
            log_workspace_write(
                &state,
                &runtime,
                &project_id,
                &method,
                &headers,
                &path,
                &endpoint_id,
                StatusCode::CREATED,
                started.elapsed().as_millis() as u64,
                Some(&payload),
                Some(&response_body),
            )
            .await;
            state.router.events.publish(
                &project_id,
                SseEvent::RecordsChanged(RecordsChangedEvent {
                    resource: resource.name.clone(),
                    op: RecordOp::Create,
                    key: key_value,
                    origin: Origin::Workspace,
                }),
            );
            Ok(json_ok(StatusCode::CREATED, response_body))
        }
        .await,
    )
}

async fn update_data(
    State(state): State<ServerState>,
    Path((project_id, resource_name, key)): Path<(String, String, String)>,
    headers: HeaderMap,
    method: Method,
    body: Body,
) -> Response {
    finish(
        async {
            let started = Instant::now();
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let runtime = load_runtime(&state, &project_id).await?;
            let resource = runtime
                .blueprint
                .resource(&resource_name)
                .cloned()
                .ok_or_else(|| unknown_resource(&resource_name))?;
            let existing = records::get_record(&state.pool, &project_id, &resource.name, &key)
                .await
                .map_err(internal)?
                .ok_or_else(|| rules::record_not_found(&resource, &key))?;
            let payload = read_json_body(&headers, body, false).await?;
            let values = match &payload {
                Some(payload) => validate::validate_payload(&resource, WriteMode::Update, payload)
                    .map_err(ApiError::validation)?,
                None => Map::new(),
            };
            rules::check_references(&state.router, &runtime, &resource, &values).await?;
            rules::check_unique(&state.router, &runtime, &resource, &values, Some(&key)).await?;

            let mut data = validate::project_record(&resource, &existing.data);
            for (field, value) in values {
                data.insert(field, value);
            }
            data.insert(
                resource.primary_key.clone(),
                validate::key_value_for(&resource, &key),
            );
            validate::apply_update_timestamp(&resource, &mut data, &rules::now_rfc3339());
            let record =
                records::update_record(&state.pool, &project_id, &resource.name, &key, data)
                    .await
                    .map_err(internal)?
                    .ok_or_else(|| rules::record_not_found(&resource, &key))?;
            let response_body = Value::Object(validate::project_record(&resource, &record.data));
            let path = format!("/api/projects/{project_id}/data/{resource_name}/{key}");
            let endpoint_id = format!("{}.update", resource.name);
            log_workspace_write(
                &state,
                &runtime,
                &project_id,
                &method,
                &headers,
                &path,
                &endpoint_id,
                StatusCode::OK,
                started.elapsed().as_millis() as u64,
                payload.as_ref(),
                Some(&response_body),
            )
            .await;
            state.router.events.publish(
                &project_id,
                SseEvent::RecordsChanged(RecordsChangedEvent {
                    resource: resource.name.clone(),
                    op: RecordOp::Update,
                    key: validate::key_value_for(&resource, &key),
                    origin: Origin::Workspace,
                }),
            );
            Ok(json_ok(StatusCode::OK, response_body))
        }
        .await,
    )
}

async fn delete_data(
    State(state): State<ServerState>,
    Path((project_id, resource_name, key)): Path<(String, String, String)>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let started = Instant::now();
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let runtime = load_runtime(&state, &project_id).await?;
            let resource = runtime
                .blueprint
                .resource(&resource_name)
                .cloned()
                .ok_or_else(|| unknown_resource(&resource_name))?;
            let _existing = records::get_record(&state.pool, &project_id, &resource.name, &key)
                .await
                .map_err(internal)?
                .ok_or_else(|| rules::record_not_found(&resource, &key))?;
            rules::check_referenced_by(&state.router, &runtime, &resource, &key).await?;
            let deleted = records::delete_record(&state.pool, &project_id, &resource.name, &key)
                .await
                .map_err(internal)?;
            if !deleted {
                return Err(rules::record_not_found(&resource, &key));
            }
            let path = format!("/api/projects/{project_id}/data/{resource_name}/{key}");
            let endpoint_id = format!("{}.delete", resource.name);
            log_workspace_write(
                &state,
                &runtime,
                &project_id,
                &method,
                &headers,
                &path,
                &endpoint_id,
                StatusCode::NO_CONTENT,
                started.elapsed().as_millis() as u64,
                None,
                None,
            )
            .await;
            state.router.events.publish(
                &project_id,
                SseEvent::RecordsChanged(RecordsChangedEvent {
                    resource: resource.name.clone(),
                    op: RecordOp::Delete,
                    key: validate::key_value_for(&resource, &key),
                    origin: Origin::Workspace,
                }),
            );
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

#[allow(clippy::too_many_arguments)]
async fn log_workspace_write(
    state: &ServerState,
    runtime: &ProjectRuntime,
    project_id: &str,
    method: &Method,
    headers: &HeaderMap,
    path: &str,
    endpoint_id: &str,
    status: StatusCode,
    duration_ms: u64,
    request_body: Option<&Value>,
    response_body: Option<&Value>,
) {
    let http_method = match method.as_str() {
        "POST" => core_types::HttpMethod::Post,
        "PUT" => core_types::HttpMethod::Put,
        "PATCH" => core_types::HttpMethod::Patch,
        "DELETE" => core_types::HttpMethod::Delete,
        _ => core_types::HttpMethod::Get,
    };
    let limit = state.router.config.log_body_limit;
    let preview_limit = state.router.config.preview_limit;
    let redacted_headers = redact::redact_headers(headers);
    let request_text =
        request_body.and_then(|value| serde_json::to_string(&redact::redact_json(value)).ok());
    let response_text =
        response_body.and_then(|value| serde_json::to_string(&redact::redact_json(value)).ok());
    let response_size_bytes = response_text.as_ref().map_or(0, |text| text.len() as u64);

    let log = storage::NewRequestLog {
        project_id: project_id.to_owned(),
        method: http_method,
        path: path.to_owned(),
        query: None,
        endpoint_id: Some(endpoint_id.to_owned()),
        status: status.as_u16(),
        duration_ms,
        simulated_delay_ms: 0,
        chaos: Vec::new(),
        origin: Origin::Workspace,
        client_ip_hash: None,
        request_headers: redacted_headers.clone(),
        request_body: request_text
            .as_deref()
            .map(|text| redact::truncate_bytes(text, limit)),
        response_body: response_text
            .as_deref()
            .map(|text| redact::truncate_bytes(text, limit)),
        response_size_bytes,
    };
    let log_id = match logs::insert_request_log(&state.pool, &log).await {
        Ok(id) => id,
        Err(error) => {
            tracing::error!(%error, "failed to persist workspace request log");
            0
        }
    };
    state.router.events.publish(
        project_id,
        SseEvent::Request(TrafficEvent {
            log_id,
            received_at: OffsetDateTime::now_utc(),
            method: http_method,
            path: path.to_owned(),
            endpoint_id: endpoint_id.to_owned(),
            status: status.as_u16(),
            duration_ms,
            simulated_delay_ms: 0,
            chaos: Vec::new(),
            origin: Origin::Workspace,
            resource: runtime
                .blueprint
                .endpoints
                .iter()
                .find(|endpoint| endpoint.id == endpoint_id)
                .and_then(|endpoint| endpoint.resource.clone()),
            screen_ids: runtime.screen_ids_for(endpoint_id),
            request_headers: redacted_headers,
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

// ---------------------------------------------------------------------------
// Request logs
// ---------------------------------------------------------------------------

fn summary_json(entry: &logs::RequestLogSummary) -> Value {
    json!({
        "id": entry.id,
        "received_at": rfc3339(entry.received_at),
        "method": entry.method.as_str(),
        "path": entry.path,
        "endpoint_id": entry.endpoint_id,
        "status": entry.status,
        "duration_ms": entry.duration_ms,
        "simulated_delay_ms": entry.simulated_delay_ms,
        "chaos": entry.chaos,
        "origin": entry.origin.as_str(),
    })
}

fn detail_json(entry: &logs::RequestLog) -> Value {
    json!({
        "id": entry.id,
        "received_at": rfc3339(entry.received_at),
        "method": entry.method.as_str(),
        "path": entry.path,
        "query": entry.query,
        "endpoint_id": entry.endpoint_id,
        "status": entry.status,
        "duration_ms": entry.duration_ms,
        "simulated_delay_ms": entry.simulated_delay_ms,
        "chaos": entry.chaos,
        "origin": entry.origin.as_str(),
        "client_ip_hash": entry.client_ip_hash,
        "request_headers": entry.request_headers,
        "request_body": entry.request_body,
        "response_body": entry.response_body,
        "response_size_bytes": entry.response_size_bytes,
    })
}

async fn list_logs(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let mut limit: Option<i64> = None;
            let mut before_id: Option<i64> = None;
            if let Some(query) = uri.query() {
                for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
                    match key.as_ref() {
                        "limit" => limit = value.parse().ok(),
                        "before_id" => before_id = value.parse().ok(),
                        _ => {}
                    }
                }
            }
            let entries = logs::list_request_logs(&state.pool, &project_id, limit, before_id)
                .await
                .map_err(internal)?;
            let items: Vec<Value> = entries.iter().map(summary_json).collect();
            Ok(json_ok(StatusCode::OK, json!({ "logs": items })))
        }
        .await,
    )
}

async fn get_log(
    State(state): State<ServerState>,
    Path((project_id, log_id)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let log_id = log_id.parse::<i64>().map_err(|_| {
                ApiError::validation(vec![FieldError::new(
                    "log_id",
                    "invalid_value",
                    "must be an integer",
                )])
            })?;
            let entry = logs::get_request_log(&state.pool, &project_id, log_id)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::RecordNotFound,
                        format!("request log {log_id} does not exist"),
                    )
                })?;
            Ok(json_ok(StatusCode::OK, detail_json(&entry)))
        }
        .await,
    )
}

// ---------------------------------------------------------------------------
// Test token helper
// ---------------------------------------------------------------------------

async fn test_token(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let runtime = load_runtime(&state, &project_id).await?;
            if !runtime.blueprint.auth.enabled {
                return Err(ApiError::new(
                    ErrorCode::AuthDisabled,
                    "mock auth is disabled for this project",
                ));
            }
            let users = records::list_records(&state.pool, &project_id, auth::USERS_RESOURCE)
                .await
                .map_err(internal)?;
            let Some(user) = users.first() else {
                return Err(ApiError::new(
                    ErrorCode::RecordNotFound,
                    "no demo user exists in _users; register one first",
                ));
            };
            let issued = auth::issue_token(
                &runtime.jwt_secret,
                &project_id,
                &user.key,
                runtime.blueprint.auth.token_ttl_secs,
            )?;
            let user_json = mock_router::auth_routes::user_from_record(&user.data);
            Ok(json_ok(
                StatusCode::OK,
                json!({
                    "token": issued.token,
                    "expires_at": rfc3339(issued.expires_at),
                    "user": user_json,
                }),
            ))
        }
        .await,
    )
}

// ---------------------------------------------------------------------------
// Exporters, drift verification, Agent-Readiness Audit, and MCP endpoint
// ---------------------------------------------------------------------------

async fn export_project(
    State(state): State<ServerState>,
    Path((project_id, format_slug)): Path<(String, String)>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let format = ExportFormat::from_slug(&format_slug).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::RouteNotFound,
                    format!("unknown export format '{format_slug}'"),
                )
            })?;
            let runtime = load_runtime(&state, &project_id).await?;
            let content = format.render(&runtime.blueprint);
            let mut response = Response::new(Body::from(content));
            *response.status_mut() = StatusCode::OK;
            response.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static(format.content_type()),
            );
            let disposition = format!("attachment; filename=\"{}\"", format.filename());
            if let Ok(value) = HeaderValue::from_str(&disposition) {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static("content-disposition"), value);
            }
            Ok(response)
        }
        .await,
    )
}

async fn verify_backend(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
    body: Body,
) -> Response {
    finish(verify_backend_inner(&state, &project_id, &headers, &method, body).await)
}

async fn verify_backend_inner(
    state: &ServerState,
    project_id: &str,
    headers: &HeaderMap,
    method: &Method,
    body: Body,
) -> ApiResult {
    let _project = authorize_owner(state, headers, project_id, method).await?;
    let payload = read_json_body(headers, body, true)
        .await?
        .ok_or_else(body_required)?;
    let object = payload.as_object().ok_or_else(|| {
        ApiError::validation(vec![FieldError::new(
            "",
            "type",
            "request body must be a JSON object",
        )])
    })?;
    let target = object
        .get("target_base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::validation(vec![FieldError::new(
                "target_base_url",
                "required",
                "must be a non-empty URL",
            )])
        })?;
    // Shape checks and literal blocked IPs are rejected before consuming a run.
    let parsed = drift_verifier::validate_target_url(target, state.config.allow_private_targets)
        .map_err(|error| {
            ApiError::validation(vec![FieldError::new(
                "target_base_url",
                "invalid_target",
                error.to_string(),
            )])
        })?;
    if !state.config.allow_private_targets
        && let Some(host) = parsed.host_str()
        && let Ok(ip) = host.parse::<std::net::IpAddr>()
        && drift_verifier::is_blocked_ip(ip)
    {
        return Err(ApiError::validation(vec![FieldError::new(
            "target_base_url",
            "invalid_target",
            format!("target resolves to a blocked address: {ip}"),
        )]));
    }
    if let Err(not_until) = state.verify_limiter.check_key(&project_id.to_owned()) {
        let wait = mock_router::rate_limit::retry_after_secs(
            mock_router::rate_limit::wait_for_not_until(&not_until),
        );
        return Err(ApiError::new(
            ErrorCode::RateLimited,
            "verify runs are limited to 3 per project per hour",
        )
        .with_hint(format!("retry in {wait} seconds")));
    }
    let include_writes = object
        .get("include_writes")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let auth_header = object
        .get("auth_header")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|value| !value.trim().is_empty());
    let runtime = load_runtime(state, project_id).await?;

    let events = state.router.events.clone();
    let progress_project = project_id.to_owned();
    let progress: drift_verifier::ProgressCallback = Arc::new(move |done, total, endpoint_id| {
        events.publish(
            &progress_project,
            SseEvent::VerifyProgress(VerifyProgressEvent {
                done,
                total,
                current_endpoint_id: endpoint_id.to_owned(),
            }),
        );
    });
    let options = drift_verifier::VerifyOptions {
        target_base_url: target.to_owned(),
        blueprint_version: runtime.version,
        include_writes,
        auth_header,
        allow_private_targets: state.config.allow_private_targets,
        progress: Some(progress),
    };
    let report = drift_verifier::verify_blueprint(&runtime.blueprint, &options)
        .await
        .map_err(|error| match error {
            drift_verifier::VerifyError::Target(target_error) => {
                ApiError::validation(vec![FieldError::new(
                    "target_base_url",
                    "invalid_target",
                    target_error.to_string(),
                )])
            }
            drift_verifier::VerifyError::Timeout => ApiError::new(
                ErrorCode::UpstreamTimeout,
                "verification timed out after 120 seconds",
            ),
        })?;
    Ok(json_ok(
        StatusCode::OK,
        serde_json::to_value(&report).unwrap_or(Value::Null),
    ))
}

async fn agent_readiness(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let runtime = load_runtime(&state, &project_id).await?;
            let report = mcp_server::audit_blueprint(&runtime.blueprint);
            Ok(json_ok(
                StatusCode::OK,
                serde_json::to_value(&report).unwrap_or(Value::Null),
            ))
        }
        .await,
    )
}

async fn mcp_get() -> Response {
    let mut response = error_response(&ApiError::new(
        ErrorCode::MethodNotAllowed,
        "use POST for the MCP endpoint",
    ));
    response
        .headers_mut()
        .insert("allow", HeaderValue::from_static("POST"));
    response
}

async fn mcp_post(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let bytes = match axum::body::to_bytes(body, 1024 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_response(&ApiError::new(
                ErrorCode::PayloadTooLarge,
                "request body is too large",
            ));
        }
    };
    let result = mcp_server::handle_post(
        &state.router,
        &state.config.public_origin,
        &project_id,
        &headers,
        &bytes,
    )
    .await;
    let mut response = match result.body {
        Some(body) => (
            result.status,
            [(CONTENT_TYPE, "application/json")],
            body.to_string(),
        )
            .into_response(),
        None => result.status.into_response(),
    };
    for (name, value) in result.headers {
        response.headers_mut().insert(name, value);
    }
    response
}

// ---------------------------------------------------------------------------
// Presets, project creation from every input mode, and prompt revisions
// ---------------------------------------------------------------------------

const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

async fn list_presets() -> Response {
    json_ok(
        StatusCode::OK,
        json!({ "presets": core_types::list_presets() }),
    )
}

fn generate_project_id() -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    random_bytes(12)
        .iter()
        .map(|byte| ALPHABET[usize::from(*byte) % 36] as char)
        .collect()
}

fn owner_cookie_header(project_id: &str, token: &str, max_age_secs: i64, secure: bool) -> String {
    format!(
        "ms_owner_{project_id}={token}; HttpOnly; SameSite=Strict; Path=/api/projects/{project_id}; Max-Age={}{}",
        max_age_secs.max(0),
        if secure { "; Secure" } else { "" }
    )
}

fn json_with_cookie(status: StatusCode, body: Value, cookie: &str) -> Response {
    let mut response = json_ok(status, body);
    if let Ok(value) = HeaderValue::from_str(cookie) {
        response.headers_mut().insert("set-cookie", value);
    }
    response
}

fn client_ip(request: &Request) -> IpAddr {
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |info| info.0.ip())
}

fn check_create_limit(state: &ServerState, ip_hash: &str) -> Result<(), ApiError> {
    if let Err(not_until) = state.create_limiter.check_key(&ip_hash.to_owned()) {
        let wait = mock_router::rate_limit::retry_after_secs(
            mock_router::rate_limit::wait_for_not_until(&not_until),
        );
        return Err(ApiError::new(
            ErrorCode::RateLimited,
            "project creation is limited to 10 per hour",
        )
        .with_hint(format!("retry in {wait} seconds")));
    }
    Ok(())
}

async fn create_project_from_outcome(
    state: &ServerState,
    outcome: AnalysisOutcome,
) -> Result<(Value, String), ApiError> {
    let project_id = generate_project_id();
    let owner_token = generate_owner_token();
    let blueprint = outcome.blueprint;
    let name: String = blueprint.name.chars().take(80).collect();
    let ttl = state.config.project_ttl();
    let new_project = projects::NewProject {
        id: project_id.clone(),
        name,
        owner_token_hash: hash_owner_token(&owner_token),
        jwt_secret: generate_jwt_secret(),
        blueprint,
        ttl,
    };
    let project = projects::create_project(&state.pool, new_project)
        .await
        .map_err(|error| match error {
            StorageError::Validation(errors) => ApiError::from(errors),
            other => internal(other),
        })?;
    let cookie = owner_cookie_header(
        &project_id,
        &owner_token,
        ttl.whole_seconds(),
        state.config.public_origin.starts_with("https://"),
    );
    let body = json!({
        "project": project_json(&project),
        "urls": {
            "base_url": format!("{}/api/m/{}", state.config.public_origin, project.id),
            "mcp_url": format!("{}/api/mcp/{}", state.config.public_origin, project.id),
        },
        "import_report": outcome.report,
    });
    Ok((body, cookie))
}

fn preset_outcome(blueprint: core_types::ProjectBlueprint) -> AnalysisOutcome {
    let verified = blueprint.resources.len()
        + blueprint
            .resources
            .iter()
            .map(|resource| resource.fields.len())
            .sum::<usize>()
        + blueprint.endpoints.len()
        + blueprint.screens.len();
    AnalysisOutcome {
        blueprint,
        report: ImportReport {
            kind: "preset".to_owned(),
            verified_items: verified as u32,
            inferred_items: 0,
            unresolved: Vec::new(),
            warnings: Vec::new(),
            ai_model: None,
            ai_latency_ms: None,
        },
    }
}

async fn create_preset_project(
    State(state): State<ServerState>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let ip_hash = state.router.hash_ip(client_ip(&request));
    finish(create_preset_project_inner(&state, &slug, &ip_hash).await)
}

async fn create_preset_project_inner(state: &ServerState, slug: &str, ip_hash: &str) -> ApiResult {
    check_create_limit(state, ip_hash)?;
    let blueprint = core_types::load_preset(slug).ok_or_else(|| {
        ApiError::new(
            ErrorCode::RouteNotFound,
            format!("preset '{slug}' does not exist"),
        )
    })?;
    let outcome = preset_outcome(blueprint);
    let (body, cookie) = create_project_from_outcome(state, outcome).await?;
    Ok(json_with_cookie(StatusCode::CREATED, body, &cookie))
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

async fn create_project(
    State(state): State<ServerState>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let ip_hash = state.router.hash_ip(client_ip(&request));
    finish(create_project_inner(&state, &headers, &ip_hash, request).await)
}

async fn create_project_inner(
    state: &ServerState,
    headers: &HeaderMap,
    ip_hash: &str,
    request: Request,
) -> ApiResult {
    check_create_limit(state, ip_hash)?;
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.starts_with("multipart/form-data") {
        let mut multipart = Multipart::from_request(request, state).await.map_err(|_| {
            ApiError::new(
                ErrorCode::InputUnparseable,
                "multipart body could not be parsed",
            )
        })?;
        let mut kind: Option<String> = None;
        let mut file: Option<Vec<u8>> = None;
        while let Some(field) = multipart.next_field().await.map_err(|_| {
            ApiError::new(
                ErrorCode::InputUnparseable,
                "multipart body could not be parsed",
            )
        })? {
            let name = field.name().unwrap_or_default().to_owned();
            match name.as_str() {
                "kind" => {
                    kind = field.text().await.ok();
                }
                "file" => {
                    let bytes = field.bytes().await.map_err(|_| {
                        ApiError::new(
                            ErrorCode::InputUnparseable,
                            "image upload could not be read",
                        )
                    })?;
                    if bytes.len() > MAX_IMAGE_BYTES {
                        return Err(ApiError::new(
                            ErrorCode::PayloadTooLarge,
                            "image uploads are limited to 5 MB",
                        ));
                    }
                    file = Some(bytes.to_vec());
                }
                _ => {}
            }
        }
        if kind.as_deref() != Some("image") {
            return Err(ApiError::validation(vec![FieldError::new(
                "kind",
                "invalid_value",
                "expected kind=image",
            )]));
        }
        let Some(bytes) = file else {
            return Err(ApiError::validation(vec![FieldError::new(
                "file",
                "required",
                "an image file is required",
            )]));
        };
        let Some(mime) = detect_image_mime(&bytes) else {
            return Err(ApiError::new(
                ErrorCode::UnsupportedMediaType,
                "file must be a PNG, JPEG, or WebP image",
            ));
        };
        let client = state
            .ai_client
            .as_deref()
            .filter(|client| client.is_configured())
            .ok_or_else(|| ApiError::from(AiError::Disabled))?;
        let outcome = ai_analyzer::analyze_image(client, &bytes, mime).await?;
        let (body, cookie) = create_project_from_outcome(state, outcome).await?;
        return Ok(json_with_cookie(StatusCode::CREATED, body, &cookie));
    }

    let bytes = axum::body::to_bytes(request.into_body(), 1024 * 1024)
        .await
        .map_err(|_| ApiError::new(ErrorCode::PayloadTooLarge, "request body is too large"))?;
    let payload: Value = serde_json::from_slice(&bytes).map_err(|_| {
        ApiError::new(
            ErrorCode::InputUnparseable,
            "request body is not valid JSON",
        )
    })?;
    let source = payload
        .get("source")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            ApiError::validation(vec![FieldError::new(
                "source",
                "required",
                "source object is required",
            )])
        })?;
    let kind = source.get("kind").and_then(Value::as_str).ok_or_else(|| {
        ApiError::validation(vec![FieldError::new(
            "source.kind",
            "required",
            "source kind is required",
        )])
    })?;
    let ai_enrich = source
        .get("ai_enrich")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let outcome = match kind {
        "preset" => {
            let slug = source.get("slug").and_then(Value::as_str).ok_or_else(|| {
                ApiError::validation(vec![FieldError::new(
                    "source.slug",
                    "required",
                    "preset slug is required",
                )])
            })?;
            let blueprint = core_types::load_preset(slug).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::RouteNotFound,
                    format!("preset '{slug}' does not exist"),
                )
            })?;
            preset_outcome(blueprint)
        }
        "sql" | "prisma" | "openapi" | "notes" => {
            let text = source.get("text").and_then(Value::as_str).ok_or_else(|| {
                ApiError::validation(vec![FieldError::new(
                    "source.text",
                    "required",
                    "schema or spec text is required",
                )])
            })?;
            let client = state.ai_client.as_deref();
            match kind {
                "sql" => ai_analyzer::import_sql_spec(client, text, ai_enrich).await?,
                "prisma" => ai_analyzer::import_prisma_spec(client, text, ai_enrich).await?,
                "openapi" => ai_analyzer::import_openapi_spec(client, text, ai_enrich).await?,
                _ => {
                    let client = client
                        .filter(|client| client.is_configured())
                        .ok_or_else(|| ApiError::from(AiError::Disabled))?;
                    ai_analyzer::analyze_notes(client, text).await?
                }
            }
        }
        "github_repo" => {
            let url = source.get("url").and_then(Value::as_str).ok_or_else(|| {
                ApiError::validation(vec![FieldError::new(
                    "source.url",
                    "required",
                    "repository URL is required",
                )])
            })?;
            let token = state.config.github_token.trim();
            let token = (!token.is_empty()).then_some(token);
            ai_analyzer::analyze_github(state.ai_client.as_deref(), url, ai_enrich, token).await?
        }
        "image" => {
            return Err(ApiError::new(
                ErrorCode::UnsupportedMediaType,
                "image uploads must use multipart/form-data with kind=image",
            ));
        }
        other => {
            return Err(ApiError::validation(vec![FieldError::new(
                "source.kind",
                "invalid_value",
                format!("unsupported source kind '{other}'"),
            )]));
        }
    };
    let (body, cookie) = create_project_from_outcome(state, outcome).await?;
    Ok(json_with_cookie(StatusCode::CREATED, body, &cookie))
}

async fn revise_project(
    State(state): State<ServerState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    method: Method,
    body: Body,
) -> Response {
    finish(
        async {
            let _project = authorize_owner(&state, &headers, &project_id, &method).await?;
            let payload = read_json_body(&headers, body, true)
                .await?
                .ok_or_else(body_required)?;
            let prompt = payload
                .get("prompt")
                .or_else(|| payload.get("instruction"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| {
                    ApiError::validation(vec![FieldError::new(
                        "prompt",
                        "required",
                        "instruction text is required",
                    )])
                })?;
            let client = state
                .ai_client
                .as_deref()
                .filter(|client| client.is_configured())
                .ok_or_else(|| ApiError::from(AiError::Disabled))?;
            let runtime = load_runtime(&state, &project_id).await?;
            let outcome = ai_analyzer::revise_blueprint(client, &runtime.blueprint, prompt).await?;
            let version = versions::create_version(
                &state.pool,
                &project_id,
                Some(runtime.version),
                outcome.blueprint.clone(),
                VersionAuthor::AiRevision,
                &outcome.summary,
            )
            .await
            .map_err(|error| match error {
                StorageError::VersionConflict { expected, actual } => {
                    ApiError::new(
                        ErrorCode::ValidationFailed,
                        format!(
                            "the blueprint changed while revising; expected version {expected}, current is {actual}"
                        ),
                    )
                }
                StorageError::ProjectNotFound(_) => project_not_found(),
                StorageError::Validation(errors) => ApiError::from(errors),
                other => internal(other),
            })?;
            state.router.runtimes.invalidate(&project_id);
            state.router.events.publish(
                &project_id,
                SseEvent::BlueprintVersion(BlueprintVersionEvent {
                    version: version.version,
                    created_by: VersionAuthor::AiRevision,
                    change_summary: version.change_summary.clone(),
                }),
            );
            Ok(json_ok(
                StatusCode::CREATED,
                json!({
                    "version": version.version,
                    "summary": outcome.summary,
                    "diff": outcome.diff,
                    "ai_model": outcome.model,
                    "ai_latency_ms": outcome.latency_ms,
                }),
            ))
        }
        .await,
    )
}
