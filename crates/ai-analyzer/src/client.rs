//! OpenAI-compatible Fireworks inference client with strict JSON parsing and bounded retries.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::AiError;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_TOTAL_TIMEOUT: Duration = Duration::from_secs(90);
const RETRY_DELAY: Duration = Duration::from_millis(300);
const MAX_ATTEMPTS: usize = 2;

#[derive(Debug, Clone)]
pub struct FireworksConfig {
    pub api_key: String,
    pub base_url: String,
    pub model_text: String,
    pub model_vision: String,
}

impl FireworksConfig {
    pub fn is_configured(&self) -> bool {
        !self.api_key.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: Value,
}

impl ChatMessage {
    pub fn text(role: &str, text: impl Into<String>) -> Self {
        Self {
            role: role.to_owned(),
            content: Value::String(text.into()),
        }
    }

    pub fn user_content(parts: Value) -> Self {
        Self {
            role: "user".to_owned(),
            content: parts,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChatJson {
    pub value: Value,
    pub content: String,
    pub model: String,
    pub latency_ms: u64,
}

pub struct FireworksClient {
    http: reqwest::Client,
    config: FireworksConfig,
}

impl FireworksClient {
    pub fn new(config: FireworksConfig) -> Result<Self, AiError> {
        Self::with_timeouts(config, DEFAULT_CONNECT_TIMEOUT, DEFAULT_TOTAL_TIMEOUT)
    }

    pub fn with_timeouts(
        config: FireworksConfig,
        connect_timeout: Duration,
        total_timeout: Duration,
    ) -> Result<Self, AiError> {
        let http = reqwest::Client::builder()
            .connect_timeout(connect_timeout)
            .timeout(total_timeout)
            .user_agent("mocksmith/0.1")
            .build()
            .map_err(|error| AiError::Upstream(error.to_string()))?;
        Ok(Self { http, config })
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_configured()
    }

    pub fn model_text(&self) -> &str {
        &self.config.model_text
    }

    pub fn model_vision(&self) -> &str {
        &self.config.model_vision
    }

    /// Calls `/chat/completions` with a JSON schema response format and parses the JSON content.
    ///
    /// Transient failures (network, timeout, 429, 5xx) are retried once; auth failures and
    /// other 4xx responses fail immediately with a structured error.
    pub async fn chat_json(
        &self,
        model: &str,
        messages: &[ChatMessage],
        schema_name: &str,
        schema: &Value,
    ) -> Result<ChatJson, AiError> {
        if !self.is_configured() {
            return Err(AiError::Disabled);
        }
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let body = json!({
            "model": model,
            "messages": messages,
            "response_format": {
                "type": "json_schema",
                "json_schema": { "name": schema_name, "schema": schema }
            },
            "temperature": 0.2,
            "max_tokens": 8192
        });

        let mut last_error = AiError::Upstream("request was not attempted".to_owned());
        for attempt in 0..MAX_ATTEMPTS {
            let started = Instant::now();
            let response = self
                .http
                .post(&url)
                .bearer_auth(&self.config.api_key)
                .json(&body)
                .send()
                .await;
            let response = match response {
                Ok(response) => response,
                Err(error) if error.is_timeout() => {
                    last_error = AiError::Timeout;
                    if attempt + 1 < MAX_ATTEMPTS {
                        tokio::time::sleep(RETRY_DELAY).await;
                        continue;
                    }
                    return Err(last_error);
                }
                Err(error) => {
                    last_error = AiError::Upstream(classify_transport_error(&error));
                    if attempt + 1 < MAX_ATTEMPTS {
                        tokio::time::sleep(RETRY_DELAY).await;
                        continue;
                    }
                    return Err(last_error);
                }
            };
            let status = response.status();
            if status.is_success() {
                let latency_ms = started.elapsed().as_millis() as u64;
                let payload: Value = response.json().await.map_err(|_| {
                    AiError::InvalidResponse("response body is not JSON".to_owned())
                })?;
                let content = extract_content(&payload).ok_or_else(|| {
                    AiError::InvalidResponse("response has no message content".to_owned())
                })?;
                let value = parse_json_content(&content)?;
                return Ok(ChatJson {
                    value,
                    content,
                    model: model.to_owned(),
                    latency_ms,
                });
            }
            let retryable = status.as_u16() == 429 || status.is_server_error();
            let detail = response
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect::<String>();
            // Provider bodies can carry account or billing text, so they stay in server logs only.
            tracing::warn!(status = status.as_u16(), detail = %detail.trim(), "AI provider request failed");
            last_error = match status.as_u16() {
                401 | 403 => {
                    return Err(AiError::Upstream(
                        "the AI provider rejected the configured credentials".to_owned(),
                    ));
                }
                429 => AiError::Upstream(
                    "the AI service is at capacity right now, please try again in a few minutes"
                        .to_owned(),
                ),
                code if code >= 500 => AiError::Upstream(
                    "the AI service is temporarily unavailable, please try again shortly"
                        .to_owned(),
                ),
                code => AiError::Upstream(format!("the AI service returned status {code}")),
            };
            if retryable && attempt + 1 < MAX_ATTEMPTS {
                tokio::time::sleep(RETRY_DELAY).await;
                continue;
            }
            return Err(last_error);
        }
        Err(last_error)
    }
}

fn classify_transport_error(error: &reqwest::Error) -> String {
    if error.is_connect() {
        "could not connect to the AI provider".to_owned()
    } else if error.is_timeout() {
        "the AI provider timed out".to_owned()
    } else {
        "network error while calling the AI provider".to_owned()
    }
}

fn extract_content(payload: &Value) -> Option<String> {
    let message = payload.pointer("/choices/0/message")?;
    match message.get("content") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(parts)) => {
            let joined: String = parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
            if joined.is_empty() {
                None
            } else {
                Some(joined)
            }
        }
        _ => None,
    }
}

/// Parses model JSON, tolerating markdown code fences around the payload.
pub fn parse_json_content(content: &str) -> Result<Value, AiError> {
    let trimmed = content.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(value);
    }
    let without_fence = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```JSON"))
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .map(str::trim);
    if let Some(inner) = without_fence
        && let Ok(value) = serde_json::from_str::<Value>(inner)
    {
        return Ok(value);
    }
    for (open, close) in [('{', '}'), ('[', ']')] {
        if let (Some(start), Some(end)) = (trimmed.find(open), trimmed.rfind(close))
            && start < end
            && let Ok(value) = serde_json::from_str::<Value>(&trimmed[start..=end])
        {
            return Ok(value);
        }
    }
    Err(AiError::InvalidResponse(
        "model output is not valid JSON".to_owned(),
    ))
}
