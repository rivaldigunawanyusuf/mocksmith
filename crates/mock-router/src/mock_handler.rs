//! The universal mock request pipeline: resolve, limit, match, chaos, auth, validate, execute.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use core_types::{
    Action, ApiError, ChaosEffect, Endpoint, ErrorCode, FieldError, HttpMethod, IdStrategy, Origin,
    RecordOp, RecordsChangedEvent, Resource, ResponseShape, SseEvent, TrafficEvent,
};
use serde_json::{Map, Value, json};
use storage::{NewRequestLog, StorageError};
use time::OffsetDateTime;

use crate::auth;
use crate::auth_routes;
use crate::matching::RouteMatch;
use crate::query;
use crate::rate_limit;
use crate::redact;
use crate::respond::{
    self, HDR_ENDPOINT, HDR_SERVER_TIMING, HDR_SIMULATED_DELAY, HDR_VERSION, Outcome,
};
use crate::rules::{
    check_limits, check_referenced_by, check_references, check_unique, internal_error, now_rfc3339,
    record_not_found, storage_failure,
};
use crate::runtime::ProjectRuntime;
use crate::state::AppState;
use crate::validate::{self, WriteMode};

#[derive(Debug, Default)]
struct Meta {
    endpoint_id: String,
    resource: Option<String>,
    screen_ids: Vec<String>,
    chaos: Vec<ChaosEffect>,
    simulated_delay_ms: u64,
    origin: Option<Origin>,
    request_body_text: Option<String>,
    record_change: Option<(RecordOp, Value)>,
}

impl Meta {
    fn origin(&self) -> Origin {
        self.origin.unwrap_or(Origin::External)
    }
}

/// Entry point for `/api/m/{project_id}` and `/api/m/{project_id}/{*path}`.
pub async fn mock_entry(
    State(state): State<AppState>,
    Path(route_params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let started = Instant::now();
    let method_raw = req.method().clone();
    if method_raw == Method::OPTIONS {
        return respond::preflight_response();
    }

    let full_path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let headers = req.headers().clone();
    let client_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |info| info.0.ip());
    let ip_hash = state.hash_ip(client_ip);

    let project_id = route_params.get("project_id").cloned().unwrap_or_default();
    let raw_rest = route_params.get("path").cloned().unwrap_or_default();
    let mock_path = crate::matching::normalize_path(&raw_rest);
    let http_method = parse_http_method(&method_raw);

    let runtime = match state.runtimes.get_or_load(&state.pool, &project_id).await {
        Ok(Some(runtime)) => runtime,
        Ok(None) => {
            return problem_response(&ApiError::new(
                ErrorCode::ProjectNotFound,
                format!("project '{project_id}' was not found or has expired"),
            ));
        }
        Err(error) => {
            tracing::error!(%error, "failed to load project runtime");
            return problem_response(&internal_error());
        }
    };
    if runtime.is_expired(OffsetDateTime::now_utc()) {
        state.runtimes.invalidate(&project_id);
        return problem_response(&ApiError::new(
            ErrorCode::ProjectNotFound,
            format!("project '{project_id}' has expired"),
        ));
    }

    let body = req.into_body();
    let (mut outcome, meta) = run_pipeline(
        &state,
        &runtime,
        &project_id,
        &method_raw,
        http_method,
        &full_path,
        &mock_path,
        query.as_deref(),
        &headers,
        &ip_hash,
        body,
    )
    .await;

    let duration_ms =
        (started.elapsed().as_millis() as u64).saturating_sub(meta.simulated_delay_ms);
    outcome = outcome
        .header(HDR_SERVER_TIMING, respond::server_timing(duration_ms))
        .header(
            HDR_VERSION,
            HeaderValueExt::text(runtime.version.to_string()),
        );
    if !meta.endpoint_id.is_empty() {
        outcome = outcome.header(HDR_ENDPOINT, HeaderValueExt::text(meta.endpoint_id.clone()));
    }
    if meta.simulated_delay_ms > 0 {
        outcome = outcome.header(
            HDR_SIMULATED_DELAY,
            HeaderValueExt::text(meta.simulated_delay_ms.to_string()),
        );
    }

    let status = outcome.status.as_u16();
    let (response, response_body_text) = respond::finalize(outcome);
    let origin = meta.origin();

    let redacted_request_headers = redact::redact_headers(&headers);
    let request_body_log = meta
        .request_body_text
        .as_deref()
        .map(|text| redact::redact_body_text(text, state.config.log_body_limit));
    let response_body_log = response_body_text
        .as_deref()
        .map(|text| redact::redact_body_text(text, state.config.log_body_limit));
    let response_size_bytes = response_body_text
        .as_ref()
        .map_or(0, |text| text.len() as u64);

    let log = NewRequestLog {
        project_id: project_id.clone(),
        method: http_method.unwrap_or(HttpMethod::Get),
        path: full_path.clone(),
        query: query.clone(),
        endpoint_id: (!meta.endpoint_id.is_empty()).then(|| meta.endpoint_id.clone()),
        status,
        duration_ms,
        simulated_delay_ms: meta.simulated_delay_ms,
        chaos: meta.chaos.clone(),
        origin,
        client_ip_hash: Some(ip_hash.clone()),
        request_headers: redacted_request_headers.clone(),
        request_body: request_body_log,
        response_body: response_body_log,
        response_size_bytes,
    };

    let log_id = match storage::logs::insert_request_log(&state.pool, &log).await {
        Ok(id) => id,
        Err(error) => {
            tracing::error!(%error, project_id = %project_id, "failed to persist request log");
            0
        }
    };

    let event = SseEvent::Request(TrafficEvent {
        log_id,
        received_at: OffsetDateTime::now_utc(),
        method: log.method,
        path: full_path,
        endpoint_id: meta.endpoint_id.clone(),
        status,
        duration_ms,
        simulated_delay_ms: meta.simulated_delay_ms,
        chaos: meta.chaos.clone(),
        origin,
        resource: meta.resource.clone(),
        screen_ids: meta.screen_ids.clone(),
        request_headers: redacted_request_headers,
        request_body_preview: meta
            .request_body_text
            .as_deref()
            .map(|text| redact::redact_body_text(text, state.config.preview_limit)),
        response_body_preview: response_body_text
            .as_deref()
            .map(|text| redact::redact_body_text(text, state.config.preview_limit)),
        response_size_bytes,
    });
    state.events.publish(&project_id, event);

    if let Some((op, key)) = meta.record_change
        && let Some(resource) = meta.resource.clone()
    {
        state.events.publish(
            &project_id,
            SseEvent::RecordsChanged(RecordsChangedEvent {
                resource,
                op,
                key,
                origin,
            }),
        );
    }

    response
}

#[allow(clippy::too_many_arguments)]
async fn run_pipeline(
    state: &AppState,
    runtime: &ProjectRuntime,
    project_id: &str,
    method_raw: &Method,
    http_method: Option<HttpMethod>,
    full_path: &str,
    mock_path: &str,
    query: Option<&str>,
    headers: &HeaderMap,
    ip_hash: &str,
    body: Body,
) -> (Outcome, Meta) {
    let mut meta = Meta::default();

    if !state.config.rate_limit_disabled {
        if let Err(not_until) = state
            .limiters
            .mock_ip
            .check_key(&(project_id.to_owned(), ip_hash.to_owned()))
        {
            return (rate_limited_outcome(&not_until), meta);
        }
        if let Err(not_until) = state
            .limiters
            .mock_project
            .check_key(&project_id.to_owned())
        {
            return (rate_limited_outcome(&not_until), meta);
        }
    }

    let query_len = query.map_or(0, str::len);
    if full_path.len() > state.config.max_path_len || query_len > state.config.max_query_len {
        return (
            Outcome::problem(&ApiError::new(
                ErrorCode::UriTooLong,
                "request path or query is too long",
            )),
            meta,
        );
    }

    let declared_length = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok());
    if declared_length.is_some_and(|length| length > state.config.max_body_bytes) {
        return (payload_too_large(), meta);
    }
    let body_bytes = match axum::body::to_bytes(body, state.config.max_body_bytes).await {
        Ok(bytes) => bytes,
        Err(_) => return (payload_too_large(), meta),
    };
    let raw_body = if body_bytes.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(&body_bytes).into_owned())
    };
    meta.request_body_text = raw_body.clone();

    if raw_body.is_some() {
        let is_json = headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
        if !is_json {
            return (
                Outcome::problem(&ApiError::new(
                    ErrorCode::UnsupportedMediaType,
                    "content-type must be application/json",
                )),
                meta,
            );
        }
    }
    let json_body: Option<Value> = match &raw_body {
        Some(text) => match serde_json::from_str(text) {
            Ok(value) => Some(value),
            Err(_) => {
                return (
                    Outcome::problem(&ApiError::new(
                        ErrorCode::InputUnparseable,
                        "request body is not valid JSON",
                    )),
                    meta,
                );
            }
        },
        None => None,
    };

    if runtime.blueprint.auth.enabled
        && let Some(route) = auth_routes::match_auth_route(method_raw.as_str(), mock_path)
    {
        meta.endpoint_id = auth_routes::endpoint_id(route).to_owned();
        meta.resource = Some(auth::USERS_RESOURCE.to_owned());
        let outcome =
            auth_routes::handle(state, runtime, route, json_body.as_ref(), headers, ip_hash).await;
        return (outcome, meta);
    }

    let Some(http_method) = http_method else {
        return (
            Outcome::problem(&ApiError::new(
                ErrorCode::RouteNotFound,
                format!("method {method_raw} is not supported"),
            )),
            meta,
        );
    };

    let (endpoint, params) = match runtime.routes.match_route(http_method, mock_path) {
        RouteMatch::Matched { endpoint, params } => (endpoint.clone(), params),
        RouteMatch::MethodNotAllowed { allowed } => {
            let allow = allowed
                .iter()
                .map(|method| method.as_str())
                .chain(std::iter::once("OPTIONS"))
                .collect::<Vec<_>>()
                .join(", ");
            return (
                Outcome::problem(&ApiError::new(
                    ErrorCode::MethodNotAllowed,
                    format!("{http_method} is not allowed on {mock_path}"),
                ))
                .with_header("allow", allow),
                meta,
            );
        }
        RouteMatch::NotFound { hint } => {
            let mut error = ApiError::new(
                ErrorCode::RouteNotFound,
                format!("no endpoint matches {http_method} {mock_path}"),
            );
            if let Some(hint) = hint {
                error = error.with_hint(hint);
            }
            return (Outcome::problem(&error), meta);
        }
    };

    meta.endpoint_id = endpoint.id.clone();
    meta.resource = endpoint.resource.clone();
    meta.screen_ids = runtime.screen_ids_for(&endpoint.id);

    let chaos = runtime
        .chaos
        .get(&endpoint.id)
        .copied()
        .filter(|chaos| chaos.is_active())
        .unwrap_or_default();
    meta.chaos = chaos.effects();
    let claims = auth::bearer_token(headers)
        .and_then(|token| auth::verify_token(&runtime.jwt_secret, project_id, token).ok());

    if chaos.require_auth && claims.is_none() {
        return (
            Outcome::problem(&auth::unauthorized()).with_header("www-authenticate", "Bearer"),
            meta,
        );
    }
    if chaos.delay_ms > 0 {
        meta.simulated_delay_ms = u64::from(chaos.delay_ms);
        tokio::time::sleep(Duration::from_millis(u64::from(chaos.delay_ms))).await;
    }
    if let Some(status) = chaos.force_status {
        let code = if status == 422 {
            ErrorCode::ChaosForcedValidation
        } else {
            ErrorCode::ChaosForcedError
        };
        return (Outcome::problem(&ApiError::forced_chaos(code)), meta);
    }

    if endpoint.auth_required && claims.is_none() {
        return (
            Outcome::problem(&auth::unauthorized()).with_header("www-authenticate", "Bearer"),
            meta,
        );
    }

    if endpoint.action == Action::Custom {
        let body = endpoint
            .custom_response
            .clone()
            .unwrap_or_else(|| json!({ "ok": true }));
        return (Outcome::json(StatusCode::OK, body), meta);
    }

    let Some(resource) = endpoint
        .resource
        .as_deref()
        .and_then(|name| runtime.blueprint.resource(name))
    else {
        tracing::error!(endpoint_id = %endpoint.id, "endpoint references a missing resource");
        return (Outcome::problem(&internal_error()), meta);
    };

    match execute_action(
        state,
        runtime,
        resource,
        &endpoint,
        &params,
        json_body.as_ref(),
        query,
        full_path,
    )
    .await
    {
        Ok((outcome, change)) => {
            meta.record_change = change;
            (outcome, meta)
        }
        Err(error) => (Outcome::problem(&error), meta),
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_action(
    state: &AppState,
    runtime: &ProjectRuntime,
    resource: &Resource,
    endpoint: &Endpoint,
    params: &HashMap<String, String>,
    json_body: Option<&Value>,
    query: Option<&str>,
    full_path: &str,
) -> Result<(Outcome, Option<(RecordOp, Value)>), ApiError> {
    match endpoint.action {
        Action::List => {
            let list_params =
                query::parse_list_query(resource, query).map_err(ApiError::validation)?;
            let stored =
                storage::records::list_records(&state.pool, &runtime.project_id, &resource.name)
                    .await
                    .map_err(storage_failure)?;
            let records: Vec<Map<String, Value>> = stored
                .iter()
                .map(|record| validate::project_record(resource, &record.data))
                .collect();
            let result = query::apply_list(records, &list_params);
            let rows: Vec<Value> = result.data.into_iter().map(Value::Object).collect();
            let body = match endpoint.response_shape {
                ResponseShape::BareArray => Value::Array(rows),
                ResponseShape::Envelope | ResponseShape::Object => json!({
                    "data": rows,
                    "meta": {
                        "page": result.page,
                        "limit": result.limit,
                        "total": result.total,
                        "total_pages": result.total_pages,
                    }
                }),
            };
            Ok((
                Outcome::json(StatusCode::OK, body)
                    .with_header("x-total-count", result.total.to_string()),
                None,
            ))
        }
        Action::Get => {
            let key = path_key(resource, params)?;
            let record =
                storage::records::get_record(&state.pool, &runtime.project_id, &resource.name, key)
                    .await
                    .map_err(storage_failure)?
                    .ok_or_else(|| record_not_found(resource, key))?;
            Ok((
                Outcome::json(
                    StatusCode::OK,
                    Value::Object(validate::project_record(resource, &record.data)),
                ),
                None,
            ))
        }
        Action::Create => {
            let payload = json_body.ok_or_else(body_required)?;
            let values = validate::validate_payload(resource, WriteMode::Create, payload)
                .map_err(ApiError::validation)?;
            check_references(state, runtime, resource, &values).await?;
            check_unique(state, runtime, resource, &values, None).await?;
            check_limits(state, runtime, resource).await?;

            let key = match resource.id_strategy {
                IdStrategy::Increment => storage::records::allocate_increment_key(
                    &state.pool,
                    &runtime.project_id,
                    &resource.name,
                )
                .await
                .map_err(storage_failure)?
                .to_string(),
                IdStrategy::Uuid => uuid::Uuid::now_v7().to_string(),
            };
            let mut data = values;
            data.insert(
                resource.primary_key.clone(),
                validate::key_value_for(resource, &key),
            );
            validate::apply_create_timestamps(resource, &mut data, &now_rfc3339());

            let record = storage::records::create_record(
                &state.pool,
                &runtime.project_id,
                &resource.name,
                &key,
                data,
            )
            .await
            .map_err(|error| match error {
                StorageError::DuplicateKey { .. } => {
                    ApiError::new(ErrorCode::UniqueViolation, "record key already exists")
                }
                other => storage_failure(other),
            })?;
            let projected = validate::project_record(resource, &record.data);
            let location = format!("{full_path}/{key}");
            Ok((
                Outcome::json(StatusCode::CREATED, Value::Object(projected))
                    .with_header("location", location),
                Some((RecordOp::Create, validate::key_value_for(resource, &key))),
            ))
        }
        Action::Replace => {
            let key = path_key(resource, params)?;
            let existing =
                storage::records::get_record(&state.pool, &runtime.project_id, &resource.name, key)
                    .await
                    .map_err(storage_failure)?
                    .ok_or_else(|| record_not_found(resource, key))?;
            let payload = json_body.ok_or_else(body_required)?;
            let values = validate::validate_payload(resource, WriteMode::Replace, payload)
                .map_err(ApiError::validation)?;
            check_references(state, runtime, resource, &values).await?;
            check_unique(state, runtime, resource, &values, Some(key)).await?;

            let now = now_rfc3339();
            let mut data = values;
            data.insert(
                resource.primary_key.clone(),
                validate::key_value_for(resource, key),
            );
            if resource
                .field("created_at")
                .is_some_and(|field| field.read_only)
            {
                let created = existing
                    .data
                    .get("created_at")
                    .cloned()
                    .unwrap_or_else(|| Value::String(now.clone()));
                data.insert("created_at".to_owned(), created);
            }
            validate::apply_update_timestamp(resource, &mut data, &now);

            let record = storage::records::update_record(
                &state.pool,
                &runtime.project_id,
                &resource.name,
                key,
                data,
            )
            .await
            .map_err(storage_failure)?
            .ok_or_else(|| record_not_found(resource, key))?;
            Ok((
                Outcome::json(
                    StatusCode::OK,
                    Value::Object(validate::project_record(resource, &record.data)),
                ),
                Some((RecordOp::Update, validate::key_value_for(resource, key))),
            ))
        }
        Action::Update => {
            let key = path_key(resource, params)?;
            let existing =
                storage::records::get_record(&state.pool, &runtime.project_id, &resource.name, key)
                    .await
                    .map_err(storage_failure)?
                    .ok_or_else(|| record_not_found(resource, key))?;
            let values = match json_body {
                Some(payload) => validate::validate_payload(resource, WriteMode::Update, payload)
                    .map_err(ApiError::validation)?,
                None => Map::new(),
            };
            check_references(state, runtime, resource, &values).await?;
            check_unique(state, runtime, resource, &values, Some(key)).await?;

            let mut data = validate::project_record(resource, &existing.data);
            for (field, value) in values {
                data.insert(field, value);
            }
            data.insert(
                resource.primary_key.clone(),
                validate::key_value_for(resource, key),
            );
            validate::apply_update_timestamp(resource, &mut data, &now_rfc3339());

            let record = storage::records::update_record(
                &state.pool,
                &runtime.project_id,
                &resource.name,
                key,
                data,
            )
            .await
            .map_err(storage_failure)?
            .ok_or_else(|| record_not_found(resource, key))?;
            Ok((
                Outcome::json(
                    StatusCode::OK,
                    Value::Object(validate::project_record(resource, &record.data)),
                ),
                Some((RecordOp::Update, validate::key_value_for(resource, key))),
            ))
        }
        Action::Delete => {
            let key = path_key(resource, params)?;
            let _existing =
                storage::records::get_record(&state.pool, &runtime.project_id, &resource.name, key)
                    .await
                    .map_err(storage_failure)?
                    .ok_or_else(|| record_not_found(resource, key))?;
            check_referenced_by(state, runtime, resource, key).await?;
            let deleted = storage::records::delete_record(
                &state.pool,
                &runtime.project_id,
                &resource.name,
                key,
            )
            .await
            .map_err(storage_failure)?;
            if !deleted {
                return Err(record_not_found(resource, key));
            }
            Ok((
                Outcome::empty(StatusCode::NO_CONTENT),
                Some((RecordOp::Delete, validate::key_value_for(resource, key))),
            ))
        }
        Action::Custom => Ok((Outcome::json(StatusCode::OK, json!({ "ok": true })), None)),
    }
}

fn path_key<'a>(
    resource: &Resource,
    params: &'a HashMap<String, String>,
) -> Result<&'a str, ApiError> {
    params
        .get(&resource.primary_key)
        .or_else(|| params.values().next())
        .map(String::as_str)
        .ok_or_else(|| ApiError::new(ErrorCode::RouteNotFound, "missing record key in path"))
}

fn parse_http_method(method: &Method) -> Option<HttpMethod> {
    match method.as_str() {
        "GET" => Some(HttpMethod::Get),
        "POST" => Some(HttpMethod::Post),
        "PUT" => Some(HttpMethod::Put),
        "PATCH" => Some(HttpMethod::Patch),
        "DELETE" => Some(HttpMethod::Delete),
        _ => None,
    }
}

fn problem_response(error: &ApiError) -> Response {
    respond::finalize(Outcome::problem(error)).0
}

fn payload_too_large() -> Outcome {
    Outcome::problem(&ApiError::new(
        ErrorCode::PayloadTooLarge,
        "request body exceeds 256 KB",
    ))
}

fn rate_limited_outcome(not_until: &governor::NotUntil<rate_limit::DefaultInstant>) -> Outcome {
    let wait = rate_limit::retry_after_secs(rate_limit::wait_for_not_until(not_until));
    Outcome::problem(&ApiError::new(
        ErrorCode::RateLimited,
        "too many requests, slow down",
    ))
    .with_header("retry-after", wait.to_string())
}

fn body_required() -> ApiError {
    ApiError::validation(vec![FieldError::new(
        "",
        "required",
        "request body is required",
    )])
}

/// Small helper to build `HeaderValue` from dynamic text without panicking.
struct HeaderValueExt;

impl HeaderValueExt {
    fn text(value: impl AsRef<str>) -> axum::http::HeaderValue {
        axum::http::HeaderValue::from_str(value.as_ref())
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("0"))
    }
}
