//! Contract replay against a real backend with per-field drift reporting.
//!
//! Every request is pinned to vetted DNS addresses, redirects are disabled, and writes run
//! only when explicitly enabled. The verifier never logs or stores the target auth header.

pub mod report;
pub mod ssrf;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use core_types::{
    Action, Endpoint, Field, FieldType, HttpMethod, ProjectBlueprint, Resource, ResponseShape,
};
use futures_util::stream::{self, StreamExt};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub use report::{
    CheckOutcome, CheckResult, DriftReport, DriftSummary, EndpointReport, EndpointResult,
};
pub use ssrf::{TargetError, is_blocked_ip, validate_target_url};

use crate::ssrf::{pinned_client, resolve_target};

pub const MAX_REQUESTS_PER_RUN: usize = 200;
pub const MAX_CONCURRENCY: usize = 4;
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
pub const RUN_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("target error: {0}")]
    Target(#[from] TargetError),
    #[error("verification timed out after 120 seconds")]
    Timeout,
}

pub type ProgressCallback = Arc<dyn Fn(u32, u32, &str) + Send + Sync>;

#[derive(Clone)]
pub struct VerifyOptions {
    pub target_base_url: String,
    pub blueprint_version: i32,
    pub include_writes: bool,
    pub auth_header: Option<String>,
    pub allow_private_targets: bool,
    pub progress: Option<ProgressCallback>,
}

/// Replays every endpoint of the blueprint against the target and returns a drift report.
pub async fn verify_blueprint(
    blueprint: &ProjectBlueprint,
    options: &VerifyOptions,
) -> Result<DriftReport, VerifyError> {
    let started = Instant::now();
    let started_at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default();
    let url = validate_target_url(&options.target_base_url, options.allow_private_targets)?;
    let addrs = resolve_target(&url, options.allow_private_targets).await?;
    let client = pinned_client(&url, &addrs)?;
    let base = options
        .target_base_url
        .trim()
        .trim_end_matches('/')
        .to_owned();

    let budget = Arc::new(AtomicUsize::new(MAX_REQUESTS_PER_RUN));
    let total = blueprint.endpoints.len() as u32;
    let completed = Arc::new(AtomicUsize::new(0));

    let endpoint_list: Vec<Endpoint> = blueprint.endpoints.clone();
    let run = stream::iter(endpoint_list.into_iter().enumerate())
        .map(|(index, endpoint)| {
            let client = client.clone();
            let base = base.clone();
            let budget = budget.clone();
            let completed = completed.clone();
            let progress = options.progress.clone();
            async move {
                let report =
                    verify_endpoint(blueprint, options, &client, &base, &endpoint, &budget).await;
                let done = completed.fetch_add(1, Ordering::Relaxed) as u32 + 1;
                if let Some(callback) = progress {
                    callback(done, total, &endpoint.id);
                }
                (index, report)
            }
        })
        .buffer_unordered(MAX_CONCURRENCY)
        .collect::<Vec<_>>();

    let mut results = match tokio::time::timeout(RUN_TIMEOUT, run).await {
        Ok(results) => results,
        Err(_) => return Err(VerifyError::Timeout),
    };
    results.sort_by_key(|(index, _)| *index);
    let endpoints: Vec<EndpointReport> = results.into_iter().map(|(_, report)| report).collect();

    let mut summary = DriftSummary::default();
    for endpoint in &endpoints {
        match endpoint.result {
            EndpointResult::Pass => summary.pass += 1,
            EndpointResult::Drift => summary.drift += 1,
            EndpointResult::Skip => summary.skip += 1,
            EndpointResult::Error => summary.error += 1,
        }
    }

    Ok(DriftReport {
        target_base_url: options.target_base_url.trim().to_owned(),
        blueprint_version: options.blueprint_version,
        started_at,
        duration_ms: started.elapsed().as_millis() as u64,
        summary,
        endpoints,
    })
}

enum RequestOutcome {
    Response(reqwest::Response),
    Failed(String),
    BudgetExhausted,
}

async fn verify_endpoint(
    blueprint: &ProjectBlueprint,
    options: &VerifyOptions,
    client: &reqwest::Client,
    base: &str,
    endpoint: &Endpoint,
    budget: &AtomicUsize,
) -> EndpointReport {
    let mut report = EndpointReport {
        endpoint_id: endpoint.id.clone(),
        method: endpoint.method.as_str().to_owned(),
        path: endpoint.path.clone(),
        result: EndpointResult::Pass,
        checks: Vec::new(),
    };

    let is_write = matches!(
        endpoint.action,
        Action::Create | Action::Replace | Action::Update | Action::Delete
    );
    if is_write && !options.include_writes {
        report.checks.push(
            CheckResult::new("status_class", CheckOutcome::Skip)
                .expected("2xx")
                .actual("skipped")
                .note("writes are disabled for this run"),
        );
        report.result = EndpointResult::Skip;
        return report;
    }

    let resource = endpoint
        .resource
        .as_deref()
        .and_then(|name| blueprint.resource(name));
    let Some(path) = resolve_path(endpoint, resource) else {
        report.checks.push(
            CheckResult::new("status_class", CheckOutcome::Skip)
                .expected("2xx")
                .actual("skipped")
                .note("no record available for the path parameter"),
        );
        report.result = EndpointResult::Skip;
        return report;
    };
    let url = format!("{base}{path}");

    if endpoint.auth_required {
        match send(client, endpoint.method, &url, None, None, budget).await {
            RequestOutcome::BudgetExhausted => {
                return skip_budget(&mut report);
            }
            RequestOutcome::Failed(message) => {
                report.checks.push(
                    CheckResult::new("auth_enforced", CheckOutcome::Error)
                        .expected("401")
                        .actual(message),
                );
                report.result = EndpointResult::Error;
                return report;
            }
            RequestOutcome::Response(response) => {
                let status = response.status().as_u16();
                let outcome = if status == 401 {
                    CheckOutcome::Pass
                } else {
                    CheckOutcome::Drift
                };
                report.checks.push(
                    CheckResult::new("auth_enforced", outcome)
                        .expected("401")
                        .actual(status.to_string()),
                );
            }
        }
        if options.auth_header.is_none() {
            finalize(&mut report);
            return report;
        }
    }

    let auth = options.auth_header.as_deref();
    let primary_body = match (endpoint.action, resource) {
        (Action::Create | Action::Replace | Action::Update, Some(resource)) => {
            Some(sample_body(resource, blueprint))
        }
        _ => None,
    };
    let primary = send(
        client,
        endpoint.method,
        &url,
        auth,
        primary_body.as_ref(),
        budget,
    )
    .await;
    let primary_value = match primary {
        RequestOutcome::BudgetExhausted => return skip_budget(&mut report),
        RequestOutcome::Failed(message) => {
            report.checks.push(
                CheckResult::new("status_class", CheckOutcome::Error)
                    .expected(expected_status_class(endpoint.action))
                    .actual(message),
            );
            report.result = EndpointResult::Error;
            return report;
        }
        RequestOutcome::Response(response) => {
            let status = response.status().as_u16();
            let ok = (200..300).contains(&status);
            report.checks.push(
                CheckResult::new(
                    "status_class",
                    if ok {
                        CheckOutcome::Pass
                    } else {
                        CheckOutcome::Drift
                    },
                )
                .expected(expected_status_class(endpoint.action))
                .actual(status.to_string()),
            );
            let (bytes, truncated) = read_capped(response, MAX_RESPONSE_BYTES).await;
            if !ok {
                finalize(&mut report);
                return report;
            }
            let parsed: Option<Value> = serde_json::from_slice(&bytes).ok();
            match parsed {
                Some(value) => {
                    shape_checks(&mut report, endpoint, resource, &value);
                    Some(value)
                }
                None => {
                    if endpoint.action != Action::Delete {
                        report.checks.push(
                            CheckResult::new("envelope_shape", CheckOutcome::Drift)
                                .expected("JSON body")
                                .actual(if truncated {
                                    "body exceeded 1 MB"
                                } else {
                                    "non-JSON body"
                                }),
                        );
                    }
                    None
                }
            }
        }
    };

    if matches!(
        endpoint.action,
        Action::Create | Action::Replace | Action::Update
    ) {
        let invalid = json!({ "__mocksmith_invalid__": true });
        match send(client, endpoint.method, &url, auth, Some(&invalid), budget).await {
            RequestOutcome::BudgetExhausted => {
                report.checks.push(
                    CheckResult::new("validation_enforced", CheckOutcome::Skip)
                        .expected("422")
                        .actual("skipped")
                        .note("request budget reached"),
                );
            }
            RequestOutcome::Failed(message) => {
                report.checks.push(
                    CheckResult::new("validation_enforced", CheckOutcome::Error)
                        .expected("422")
                        .actual(message),
                );
            }
            RequestOutcome::Response(response) => {
                let status = response.status().as_u16();
                let check = match status {
                    422 => CheckResult::new("validation_enforced", CheckOutcome::Pass)
                        .expected("422")
                        .actual("422"),
                    400 => CheckResult::new("validation_enforced", CheckOutcome::Drift)
                        .expected("422")
                        .actual("400")
                        .note("server returned 400 instead of 422"),
                    other => CheckResult::new("validation_enforced", CheckOutcome::Drift)
                        .expected("422")
                        .actual(other.to_string()),
                };
                report.checks.push(check);
            }
        }
    }

    // Writes are cleaned up: delete only the record this run created.
    if endpoint.action == Action::Create
        && options.include_writes
        && let (Some(resource), Some(value)) = (resource, primary_value.as_ref())
    {
        let created_key = value.get(&resource.primary_key).and_then(key_to_string);
        let delete_endpoint = blueprint.endpoints.iter().find(|candidate| {
            candidate.action == Action::Delete
                && candidate.resource.as_deref() == Some(resource.name.as_str())
        });
        if let (Some(created_key), Some(delete_endpoint)) = (created_key, delete_endpoint) {
            let delete_url = format!(
                "{base}{}",
                delete_endpoint
                    .path
                    .replace(&format!("{{{}}}", resource.primary_key), &created_key)
            );
            match send(client, HttpMethod::Delete, &delete_url, auth, None, budget).await {
                RequestOutcome::BudgetExhausted => {
                    report.checks.push(
                        CheckResult::new("cleanup", CheckOutcome::Skip)
                            .expected("2xx")
                            .actual("skipped")
                            .note("request budget reached; delete the test record manually"),
                    );
                }
                RequestOutcome::Failed(message) => {
                    report.checks.push(
                        CheckResult::new("cleanup", CheckOutcome::Info)
                            .expected("2xx")
                            .actual(message)
                            .note("record created by the verifier may still exist"),
                    );
                }
                RequestOutcome::Response(response) => {
                    let status = response.status().as_u16();
                    report.checks.push(
                        CheckResult::new(
                            "cleanup",
                            if (200..300).contains(&status) {
                                CheckOutcome::Pass
                            } else {
                                CheckOutcome::Info
                            },
                        )
                        .expected("2xx")
                        .actual(status.to_string())
                        .note("deleted the record created by the verifier"),
                    );
                }
            }
        }
    }

    finalize(&mut report);
    report
}

fn skip_budget(report: &mut EndpointReport) -> EndpointReport {
    report.checks.push(
        CheckResult::new("status_class", CheckOutcome::Skip)
            .expected("2xx")
            .actual("skipped")
            .note("request budget reached"),
    );
    report.result = EndpointResult::Skip;
    report.clone()
}

fn finalize(report: &mut EndpointReport) {
    if report
        .checks
        .iter()
        .any(|check| check.result == CheckOutcome::Drift)
    {
        report.result = EndpointResult::Drift;
    } else if report
        .checks
        .iter()
        .any(|check| check.result == CheckOutcome::Error)
    {
        report.result = EndpointResult::Error;
    } else {
        report.result = EndpointResult::Pass;
    }
}

fn resolve_path(endpoint: &Endpoint, resource: Option<&Resource>) -> Option<String> {
    if !endpoint.path.contains('{') {
        return Some(endpoint.path.clone());
    }
    let resource = resource?;
    let key = resource
        .seed
        .first()
        .and_then(|row| row.get(&resource.primary_key))
        .and_then(key_to_string)?;
    Some(
        endpoint
            .path
            .replace(&format!("{{{}}}", resource.primary_key), &key),
    )
}

fn key_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn expected_status_class(action: Action) -> &'static str {
    match action {
        Action::Create => "2xx",
        Action::Delete => "2xx",
        _ => "2xx",
    }
}

fn shape_checks(
    report: &mut EndpointReport,
    endpoint: &Endpoint,
    resource: Option<&Resource>,
    value: &Value,
) {
    if endpoint.action == Action::Custom {
        return;
    }
    let Some(resource) = resource else {
        return;
    };
    if endpoint.action == Action::List {
        match endpoint.response_shape {
            ResponseShape::BareArray => {
                if let Some(items) = value.as_array() {
                    report.checks.push(
                        CheckResult::new("envelope_shape", CheckOutcome::Pass)
                            .expected("array")
                            .actual("array"),
                    );
                    if let Some(first) = items.first() {
                        object_checks(report, resource, first);
                    }
                } else {
                    report.checks.push(
                        CheckResult::new("envelope_shape", CheckOutcome::Drift)
                            .expected("array")
                            .actual(json_type_name(value)),
                    );
                }
            }
            ResponseShape::Envelope | ResponseShape::Object => {
                let valid = value.as_object().is_some_and(|object| {
                    object.get("data").is_some_and(Value::is_array)
                        && object.get("meta").is_some_and(Value::is_object)
                });
                if valid {
                    report.checks.push(
                        CheckResult::new("envelope_shape", CheckOutcome::Pass)
                            .expected("envelope {data, meta}")
                            .actual("envelope {data, meta}"),
                    );
                    if let Some(first) = value["data"].as_array().and_then(|items| items.first()) {
                        object_checks(report, resource, first);
                    }
                } else {
                    report.checks.push(
                        CheckResult::new("envelope_shape", CheckOutcome::Drift)
                            .expected("envelope {data, meta}")
                            .actual(json_type_name(value)),
                    );
                }
            }
        }
        return;
    }
    if endpoint.action == Action::Delete {
        return;
    }
    if value.is_object() {
        object_checks(report, resource, value);
    } else {
        report.checks.push(
            CheckResult::new("envelope_shape", CheckOutcome::Drift)
                .expected("object")
                .actual(json_type_name(value)),
        );
    }
}

fn object_checks(report: &mut EndpointReport, resource: &Resource, value: &Value) {
    let Some(object) = value.as_object() else {
        report.checks.push(
            CheckResult::new("envelope_shape", CheckOutcome::Drift)
                .expected("object")
                .actual(json_type_name(value)),
        );
        return;
    };
    for field in &resource.fields {
        let expected_type = type_category(field.ty);
        let actual = object.get(&field.name);
        match actual {
            None | Some(Value::Null) if field.required && !field.nullable => {
                report.checks.push(
                    CheckResult::new("field_presence", CheckOutcome::Drift)
                        .field(field.name.clone())
                        .expected("present")
                        .actual("missing"),
                );
            }
            None | Some(Value::Null) => {
                if field.required {
                    report.checks.push(
                        CheckResult::new("field_presence", CheckOutcome::Pass)
                            .field(field.name.clone())
                            .expected("present")
                            .actual("present"),
                    );
                }
                if let Some(Value::Null) = actual
                    && !field.nullable
                {
                    report.checks.push(
                        CheckResult::new("field_type", CheckOutcome::Drift)
                            .field(field.name.clone())
                            .expected(expected_type)
                            .actual("null"),
                    );
                }
            }
            Some(actual_value) => {
                if field.required {
                    report.checks.push(
                        CheckResult::new("field_presence", CheckOutcome::Pass)
                            .field(field.name.clone())
                            .expected("present")
                            .actual("present"),
                    );
                }
                let matches = type_matches(field.ty, actual_value);
                report.checks.push(
                    CheckResult::new(
                        "field_type",
                        if matches {
                            CheckOutcome::Pass
                        } else {
                            CheckOutcome::Drift
                        },
                    )
                    .field(field.name.clone())
                    .expected(expected_type)
                    .actual(json_type_name(actual_value)),
                );
            }
        }
    }
    for key in object.keys() {
        if resource.field(key).is_none() {
            report.checks.push(
                CheckResult::new("extra_field", CheckOutcome::Info)
                    .field(key.clone())
                    .expected("absent")
                    .actual("present"),
            );
        }
    }
}

fn type_category(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Integer => "integer",
        FieldType::Number => "number",
        FieldType::Boolean => "boolean",
        FieldType::Json => "any",
        FieldType::String
        | FieldType::Text
        | FieldType::Email
        | FieldType::Url
        | FieldType::Uuid
        | FieldType::Date
        | FieldType::Datetime
        | FieldType::Enum => "string",
    }
}

fn type_matches(ty: FieldType, value: &Value) -> bool {
    match ty {
        FieldType::Integer => value.is_i64() || value.is_u64(),
        FieldType::Number => value.is_number(),
        FieldType::Boolean => value.is_boolean(),
        FieldType::Json => true,
        _ => value.is_string(),
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn sample_body(resource: &Resource, blueprint: &ProjectBlueprint) -> Value {
    let mut map = Map::new();
    for field in &resource.fields {
        if field.read_only {
            continue;
        }
        if field.required || field.references.is_some() {
            map.insert(field.name.clone(), sample_value(field, blueprint));
        }
    }
    Value::Object(map)
}

fn sample_value(field: &Field, blueprint: &ProjectBlueprint) -> Value {
    if let Some(reference) = &field.references
        && let Some(target) = blueprint.resource(&reference.resource)
        && let Some(row) = target.seed.first()
        && let Some(value) = row.get(&reference.field)
    {
        return value.clone();
    }
    if let Some(default) = &field.default {
        return default.clone();
    }
    match field.ty {
        FieldType::Integer => json!(1),
        FieldType::Number => json!(1.5),
        FieldType::Boolean => json!(true),
        FieldType::Enum => field
            .enum_values
            .first()
            .map_or_else(|| json!("sample"), |value| json!(value)),
        FieldType::Email => json!("sample@example.com"),
        FieldType::Url => json!("https://example.com"),
        FieldType::Uuid => json!("00000000-0000-7000-8000-000000000001"),
        FieldType::Date => json!("2026-01-01"),
        FieldType::Datetime => json!("2026-01-01T00:00:00Z"),
        FieldType::Json => json!({}),
        FieldType::String | FieldType::Text => json!("sample"),
    }
}

async fn send(
    client: &reqwest::Client,
    method: HttpMethod,
    url: &str,
    auth: Option<&str>,
    body: Option<&Value>,
    budget: &AtomicUsize,
) -> RequestOutcome {
    let mut remaining = budget.load(Ordering::Relaxed);
    loop {
        if remaining == 0 {
            return RequestOutcome::BudgetExhausted;
        }
        match budget.compare_exchange_weak(
            remaining,
            remaining - 1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(observed) => remaining = observed,
        }
    }
    let mut builder = match method {
        HttpMethod::Get => client.get(url),
        HttpMethod::Post => client.post(url),
        HttpMethod::Put => client.put(url),
        HttpMethod::Patch => client.patch(url),
        HttpMethod::Delete => client.delete(url),
    };
    if let Some(auth) = auth {
        builder = builder.header("authorization", auth);
    }
    if let Some(body) = body {
        builder = builder
            .header("content-type", "application/json")
            .body(body.to_string());
    }
    match builder.send().await {
        Ok(response) => RequestOutcome::Response(response),
        Err(error) if error.is_timeout() => RequestOutcome::Failed("timeout".to_owned()),
        Err(_) => RequestOutcome::Failed("network error".to_owned()),
    }
}

async fn read_capped(mut response: reqwest::Response, max: usize) -> (Vec<u8>, bool) {
    let mut bytes = Vec::new();
    let mut truncated = false;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > max {
                    let remaining = max.saturating_sub(bytes.len());
                    bytes.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => {
                truncated = true;
                break;
            }
        }
    }
    (bytes, truncated)
}
