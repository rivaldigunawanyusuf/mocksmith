//! Structured AI errors and their mapping to public problem details.

use core_types::{ApiError, ErrorCode, FieldError, ValidationIssue};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AiError {
    #[error("AI features are disabled because FIREWORKS_API_KEY is not configured")]
    Disabled,
    #[error("AI request timed out")]
    Timeout,
    #[error("AI provider request failed: {0}")]
    Upstream(String),
    #[error("AI response could not be parsed: {0}")]
    InvalidResponse(String),
    #[error("AI output failed validation: {count} issue(s)", count = .0.len())]
    Validation(Vec<ValidationIssue>),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("repository import failed: {0}")]
    Fetch(String),
}

impl From<AiError> for ApiError {
    fn from(error: AiError) -> Self {
        match error {
            AiError::Disabled => ApiError::new(
                ErrorCode::AiDisabled,
                "AI features are disabled because FIREWORKS_API_KEY is not configured",
            ),
            AiError::Timeout => ApiError::new(
                ErrorCode::UpstreamTimeout,
                "the AI provider did not respond in time",
            ),
            AiError::Upstream(reason) => ApiError::new(
                ErrorCode::UpstreamFailed,
                format!("the AI provider request failed: {reason}"),
            ),
            AiError::InvalidResponse(reason) => ApiError::new(
                ErrorCode::UpstreamFailed,
                format!("the AI response could not be parsed: {reason}"),
            ),
            AiError::Validation(issues) => {
                let count = issues.len();
                let errors = issues.into_iter().map(FieldError::from).collect();
                ApiError {
                    code: ErrorCode::ValidationFailed,
                    detail: format!("the AI output failed validation with {count} issue(s)"),
                    errors,
                    hint: Some("retry the request or adjust the input".to_owned()),
                    chaos: false,
                }
            }
            AiError::InvalidInput(message) => ApiError::new(ErrorCode::ValidationFailed, message),
            AiError::Fetch(message) => ApiError::new(
                ErrorCode::UpstreamFailed,
                format!("the repository could not be imported: {message}"),
            ),
        }
    }
}
