//! Mock response construction: CORS, cache, timing headers, and problem+json bodies.

use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE, CACHE_CONTROL, CONTENT_TYPE, HeaderName,
    HeaderValue, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use core_types::{ApiError, ProblemDetails};
use serde_json::Value;

pub const CORS_ALLOW_HEADERS_VALUE: &str = "authorization, content-type";
pub const CORS_ALLOW_METHODS_VALUE: &str = "GET, POST, PUT, PATCH, DELETE, OPTIONS";
pub const CORS_EXPOSE_HEADERS_VALUE: &str = "x-total-count, location, server-timing, x-mocksmith-endpoint, x-mocksmith-version, x-mocksmith-simulated-delay-ms";

pub const HDR_ENDPOINT: HeaderName = HeaderName::from_static("x-mocksmith-endpoint");
pub const HDR_VERSION: HeaderName = HeaderName::from_static("x-mocksmith-version");
pub const HDR_SIMULATED_DELAY: HeaderName =
    HeaderName::from_static("x-mocksmith-simulated-delay-ms");
pub const HDR_TOTAL_COUNT: HeaderName = HeaderName::from_static("x-total-count");
pub const HDR_SERVER_TIMING: HeaderName = HeaderName::from_static("server-timing");

const JSON_CONTENT_TYPE: &str = "application/json";

/// Result of one mock request before it becomes an HTTP response.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub status: StatusCode,
    pub body: Option<Value>,
    pub content_type: &'static str,
    pub headers: Vec<(HeaderName, HeaderValue)>,
}

impl Outcome {
    pub fn json(status: StatusCode, body: Value) -> Self {
        Self {
            status,
            body: Some(body),
            content_type: JSON_CONTENT_TYPE,
            headers: Vec::new(),
        }
    }

    pub fn empty(status: StatusCode) -> Self {
        Self {
            status,
            body: None,
            content_type: JSON_CONTENT_TYPE,
            headers: Vec::new(),
        }
    }

    pub fn problem(error: &ApiError) -> Self {
        Self {
            status: StatusCode::from_u16(error.status())
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            body: Some(serde_json::to_value(error.to_problem()).unwrap_or(Value::Null)),
            content_type: ProblemDetails::CONTENT_TYPE,
            headers: Vec::new(),
        }
    }

    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.push((name, value));
        self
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

/// Converts an outcome into a response plus the serialized body used for logging.
pub fn finalize(outcome: Outcome) -> (Response, Option<String>) {
    let body_text = outcome
        .body
        .as_ref()
        .and_then(|value| serde_json::to_string(value).ok());
    let mut headers = HeaderMap::new();
    apply_common_headers(&mut headers);
    for (name, value) in &outcome.headers {
        headers.insert(name.clone(), value.clone());
    }
    if body_text.is_some()
        && let Ok(value) = HeaderValue::from_str(outcome.content_type)
    {
        headers.insert(CONTENT_TYPE, value);
    }
    let body = body_text.clone().unwrap_or_default();
    ((outcome.status, headers, body).into_response(), body_text)
}

/// Adds CORS, no-store, and nosniff headers shared by every mock response.
pub fn apply_common_headers(headers: &mut HeaderMap) {
    headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(
        ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(CORS_EXPOSE_HEADERS_VALUE),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
}

/// Answer to `OPTIONS` preflight: never logged, never subject to chaos.
pub fn preflight_response() -> Response {
    let mut headers = HeaderMap::new();
    apply_common_headers(&mut headers);
    headers.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(CORS_ALLOW_METHODS_VALUE),
    );
    headers.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(CORS_ALLOW_HEADERS_VALUE),
    );
    headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    (StatusCode::NO_CONTENT, headers).into_response()
}

/// `Server-Timing: app;dur=<ms>` header value.
pub fn server_timing(duration_ms: u64) -> HeaderValue {
    HeaderValue::from_str(&format!("app;dur={duration_ms}"))
        .unwrap_or_else(|_| HeaderValue::from_static("app;dur=0"))
}
