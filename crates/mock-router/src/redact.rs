//! Redaction and truncation for request logs and SSE previews.

use axum::http::HeaderMap;
use serde_json::{Map, Value};

const SENSITIVE_HEADERS: [&str; 5] = [
    "authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "proxy-authorization",
];

const SENSITIVE_KEY_PARTS: [&str; 9] = [
    "password",
    "secret",
    "token",
    "api_key",
    "apikey",
    "authorization",
    "card",
    "cvv",
    "ssn",
];

pub const REDACTED: &str = "[REDACTED]";

/// Copies headers with sensitive values replaced.
pub fn redact_headers(headers: &HeaderMap) -> Map<String, Value> {
    let mut out = Map::new();
    for (name, value) in headers {
        let key = name.as_str().to_ascii_lowercase();
        let rendered = if SENSITIVE_HEADERS.contains(&key.as_str()) {
            REDACTED.to_owned()
        } else {
            String::from_utf8_lossy(value.as_bytes()).into_owned()
        };
        out.insert(key, Value::String(rendered));
    }
    out
}

/// Recursively replaces values whose key looks sensitive.
pub fn redact_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, inner) in map {
                let lowered = key.to_ascii_lowercase();
                if SENSITIVE_KEY_PARTS
                    .iter()
                    .any(|part| lowered.contains(part))
                {
                    out.insert(key.clone(), Value::String(REDACTED.to_owned()));
                } else {
                    out.insert(key.clone(), redact_json(inner));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_json).collect()),
        other => other.clone(),
    }
}

/// Cuts a string at a UTF-8 boundary and appends a marker when it was too long.
pub fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}[truncated]", &text[..end])
}

/// Compact redacted JSON preview for SSE payloads.
pub fn body_preview(value: &Value, limit: usize) -> Option<String> {
    let redacted = redact_json(value);
    let text = serde_json::to_string(&redacted).ok()?;
    Some(truncate_bytes(&text, limit))
}

/// Redacts a raw request body when it parses as JSON; otherwise truncates the text.
pub fn redact_body_text(text: &str, limit: usize) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(value) => {
            let redacted = redact_json(&value);
            let rendered = serde_json::to_string(&redacted).unwrap_or_else(|_| text.to_owned());
            truncate_bytes(&rendered, limit)
        }
        Err(_) => truncate_bytes(text, limit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
    use serde_json::json;

    #[test]
    fn sensitive_headers_are_redacted() {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret"));
        headers.insert("x-api-key", HeaderValue::from_static("key-123"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let redacted = redact_headers(&headers);
        assert_eq!(redacted["authorization"], json!(REDACTED));
        assert_eq!(redacted["x-api-key"], json!(REDACTED));
        assert_eq!(redacted["content-type"], json!("application/json"));
    }

    #[test]
    fn sensitive_json_keys_are_redacted_recursively() {
        let value = json!({
            "email": "ava@example.com",
            "password": "hunter42",
            "profile": { "api_key": "abc", "accessToken": "xyz", "cvv": 123 },
            "items": [{ "card_number": "4111" }, { "name": "Mug" }]
        });
        let redacted = redact_json(&value);
        assert_eq!(redacted["email"], json!("ava@example.com"));
        assert_eq!(redacted["password"], json!(REDACTED));
        assert_eq!(redacted["profile"]["api_key"], json!(REDACTED));
        assert_eq!(redacted["profile"]["accessToken"], json!(REDACTED));
        assert_eq!(redacted["profile"]["cvv"], json!(REDACTED));
        assert_eq!(redacted["items"][0]["card_number"], json!(REDACTED));
        assert_eq!(redacted["items"][1]["name"], json!("Mug"));
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        assert_eq!(truncate_bytes("hello", 10), "hello");
        assert_eq!(truncate_bytes("hello", 5), "hello");
        assert_eq!(truncate_bytes("hello", 2), "he[truncated]");
        assert_eq!(truncate_bytes("héllo", 2), "h[truncated]");
    }
}
