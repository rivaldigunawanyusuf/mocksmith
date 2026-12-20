//! Shared domain errors and the RFC 9457 problem+json body.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One validation failure located by its JSON path, for example `resources[2].fields[4].references`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub path: String,
    pub code: String,
    pub message: String,
}

impl ValidationIssue {
    pub fn new(
        path: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Non-empty list of blueprint validation issues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(transparent)]
#[error("blueprint validation failed with {} issue(s)", .0.len())]
pub struct ValidationErrors(pub Vec<ValidationIssue>);

impl ValidationErrors {
    pub fn issues(&self) -> &[ValidationIssue] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn into_issues(self) -> Vec<ValidationIssue> {
        self.0
    }
}

impl From<Vec<ValidationIssue>> for ValidationErrors {
    fn from(issues: Vec<ValidationIssue>) -> Self {
        Self(issues)
    }
}

/// Stable machine-readable error codes returned by every Mocksmith endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ValidationFailed,
    Unauthorized,
    InvalidCredentials,
    Forbidden,
    ProjectNotFound,
    RouteNotFound,
    RecordNotFound,
    MethodNotAllowed,
    UniqueViolation,
    ReferenceNotFound,
    ReferencedBy,
    RecordLimitReached,
    RateLimited,
    PayloadTooLarge,
    UnsupportedMediaType,
    InputUnparseable,
    UpstreamFailed,
    UpstreamTimeout,
    AiDisabled,
    ChaosForcedError,
    ChaosForcedValidation,
    InternalError,
    UriTooLong,
    AuthDisabled,
}

impl ErrorCode {
    pub fn all() -> &'static [ErrorCode] {
        &[
            Self::ValidationFailed,
            Self::Unauthorized,
            Self::InvalidCredentials,
            Self::Forbidden,
            Self::ProjectNotFound,
            Self::RouteNotFound,
            Self::RecordNotFound,
            Self::MethodNotAllowed,
            Self::UniqueViolation,
            Self::ReferenceNotFound,
            Self::ReferencedBy,
            Self::RecordLimitReached,
            Self::RateLimited,
            Self::PayloadTooLarge,
            Self::UnsupportedMediaType,
            Self::InputUnparseable,
            Self::UpstreamFailed,
            Self::UpstreamTimeout,
            Self::AiDisabled,
            Self::ChaosForcedError,
            Self::ChaosForcedValidation,
            Self::InternalError,
            Self::UriTooLong,
            Self::AuthDisabled,
        ]
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ValidationFailed => "validation_failed",
            Self::Unauthorized => "unauthorized",
            Self::InvalidCredentials => "invalid_credentials",
            Self::Forbidden => "forbidden",
            Self::ProjectNotFound => "project_not_found",
            Self::RouteNotFound => "route_not_found",
            Self::RecordNotFound => "record_not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::UniqueViolation => "unique_violation",
            Self::ReferenceNotFound => "reference_not_found",
            Self::ReferencedBy => "referenced_by",
            Self::RecordLimitReached => "record_limit_reached",
            Self::RateLimited => "rate_limited",
            Self::PayloadTooLarge => "payload_too_large",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::InputUnparseable => "input_unparseable",
            Self::UpstreamFailed => "upstream_failed",
            Self::UpstreamTimeout => "upstream_timeout",
            Self::AiDisabled => "ai_disabled",
            Self::ChaosForcedError => "chaos_forced_error",
            Self::ChaosForcedValidation => "chaos_forced_validation",
            Self::InternalError => "internal_error",
            Self::UriTooLong => "uri_too_long",
            Self::AuthDisabled => "auth_disabled",
        }
    }

    pub const fn status(self) -> u16 {
        match self {
            Self::ValidationFailed | Self::ReferenceNotFound | Self::ChaosForcedValidation => 422,
            Self::Unauthorized | Self::InvalidCredentials => 401,
            Self::Forbidden => 403,
            Self::ProjectNotFound | Self::RouteNotFound | Self::RecordNotFound => 404,
            Self::MethodNotAllowed => 405,
            Self::UniqueViolation | Self::ReferencedBy | Self::RecordLimitReached => 409,
            Self::RateLimited => 429,
            Self::PayloadTooLarge => 413,
            Self::UnsupportedMediaType => 415,
            Self::InputUnparseable => 400,
            Self::UpstreamFailed => 502,
            Self::UpstreamTimeout => 504,
            Self::AiDisabled => 503,
            Self::ChaosForcedError | Self::InternalError => 500,
            Self::UriTooLong => 414,
            Self::AuthDisabled => 400,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::ValidationFailed => "Validation failed",
            Self::Unauthorized => "Unauthorized",
            Self::InvalidCredentials => "Invalid credentials",
            Self::Forbidden => "Forbidden",
            Self::ProjectNotFound => "Project not found",
            Self::RouteNotFound => "Route not found",
            Self::RecordNotFound => "Record not found",
            Self::MethodNotAllowed => "Method not allowed",
            Self::UniqueViolation => "Unique constraint violation",
            Self::ReferenceNotFound => "Referenced record not found",
            Self::ReferencedBy => "Record is referenced",
            Self::RecordLimitReached => "Record limit reached",
            Self::RateLimited => "Too many requests",
            Self::PayloadTooLarge => "Payload too large",
            Self::UnsupportedMediaType => "Unsupported media type",
            Self::InputUnparseable => "Input could not be parsed",
            Self::UpstreamFailed => "Upstream request failed",
            Self::UpstreamTimeout => "Upstream request timed out",
            Self::AiDisabled => "AI features are disabled",
            Self::ChaosForcedError => "Forced server error",
            Self::ChaosForcedValidation => "Forced validation error",
            Self::InternalError => "Internal server error",
            Self::UriTooLong => "URI too long",
            Self::AuthDisabled => "Mock auth is disabled",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Per-field error item inside a problem body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldError {
    pub field: String,
    pub code: String,
    pub message: String,
}

impl FieldError {
    pub fn new(
        field: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            field: field.into(),
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<ValidationIssue> for FieldError {
    fn from(issue: ValidationIssue) -> Self {
        Self {
            field: issue.path,
            code: issue.code,
            message: issue.message,
        }
    }
}

/// RFC 9457 problem details plus Mocksmith extensions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemDetails {
    #[serde(rename = "type")]
    pub type_uri: String,
    pub title: String,
    pub status: u16,
    pub code: ErrorCode,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chaos: Option<bool>,
}

impl ProblemDetails {
    pub const CONTENT_TYPE: &'static str = "application/problem+json";
    pub const TYPE_BLANK: &'static str = "about:blank";
}

/// Domain error carrying everything needed to build a problem+json response.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{code}: {detail}")]
pub struct ApiError {
    pub code: ErrorCode,
    pub detail: String,
    pub errors: Vec<FieldError>,
    pub hint: Option<String>,
    pub chaos: bool,
}

impl ApiError {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            errors: Vec::new(),
            hint: None,
            chaos: false,
        }
    }

    pub fn validation(errors: Vec<FieldError>) -> Self {
        let detail = match errors.len() {
            1 => "1 field is invalid".to_owned(),
            count => format!("{count} fields are invalid"),
        };
        Self {
            code: ErrorCode::ValidationFailed,
            detail,
            errors,
            hint: None,
            chaos: false,
        }
    }

    pub fn from_validation_issues(issues: impl IntoIterator<Item = ValidationIssue>) -> Self {
        Self::validation(issues.into_iter().map(FieldError::from).collect())
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Chaos-forced failure; the body marks `chaos: true` so clients can tell it apart.
    pub fn forced_chaos(code: ErrorCode) -> Self {
        let detail = match code {
            ErrorCode::ChaosForcedValidation => "Chaos mode forced a validation error",
            _ => "Chaos mode forced a server error",
        };
        Self {
            code,
            detail: detail.to_owned(),
            errors: Vec::new(),
            hint: None,
            chaos: true,
        }
    }

    pub fn status(&self) -> u16 {
        self.code.status()
    }

    pub fn title(&self) -> &'static str {
        self.code.title()
    }

    pub fn to_problem(&self) -> ProblemDetails {
        ProblemDetails {
            type_uri: ProblemDetails::TYPE_BLANK.to_owned(),
            title: self.title().to_owned(),
            status: self.status(),
            code: self.code,
            detail: self.detail.clone(),
            errors: self.errors.clone(),
            hint: self.hint.clone(),
            chaos: self.chaos.then_some(true),
        }
    }
}

impl From<ApiError> for ProblemDetails {
    fn from(error: ApiError) -> Self {
        error.to_problem()
    }
}

impl From<ValidationErrors> for ApiError {
    fn from(errors: ValidationErrors) -> Self {
        Self::from_validation_issues(errors.0)
    }
}
