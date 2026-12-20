//! Built-in mock auth endpoints: `/auth/register`, `/auth/login`, `/auth/me`.

use axum::http::{HeaderMap, StatusCode};
use core_types::{ApiError, ErrorCode, FieldError};
use serde_json::{Map, Value, json};
use storage::StorageError;
use time::OffsetDateTime;

use crate::auth::{self, USERS_RESOURCE};
use crate::rate_limit::wait_for_not_until;
use crate::respond::Outcome;
use crate::runtime::ProjectRuntime;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthRoute {
    Register,
    Login,
    Me,
}

/// Matches the reserved `/auth/*` routes when mock auth is enabled.
pub fn match_auth_route(method: &str, path: &str) -> Option<AuthRoute> {
    match (method, path) {
        ("POST", "/auth/register") => Some(AuthRoute::Register),
        ("POST", "/auth/login") => Some(AuthRoute::Login),
        ("GET", "/auth/me") => Some(AuthRoute::Me),
        _ => None,
    }
}

/// Endpoint IDs recorded for auth traffic.
pub fn endpoint_id(route: AuthRoute) -> &'static str {
    match route {
        AuthRoute::Register => "auth.register",
        AuthRoute::Login => "auth.login",
        AuthRoute::Me => "auth.me",
    }
}

pub async fn handle(
    state: &AppState,
    runtime: &ProjectRuntime,
    route: AuthRoute,
    json_body: Option<&Value>,
    headers: &HeaderMap,
    ip_hash: &str,
) -> Outcome {
    if !state.config.rate_limit_disabled
        && let Err(not_until) = state
            .limiters
            .auth
            .check_key(&(runtime.project_id.clone(), ip_hash.to_owned()))
    {
        let wait = crate::rate_limit::retry_after_secs(wait_for_not_until(&not_until));
        return Outcome::problem(&ApiError::new(
            ErrorCode::RateLimited,
            "too many authentication attempts, try again shortly",
        ))
        .with_header("retry-after", wait.to_string());
    }

    let result = match route {
        AuthRoute::Register => register(state, runtime, json_body).await,
        AuthRoute::Login => login(state, runtime, json_body).await,
        AuthRoute::Me => me(state, runtime, headers).await,
    };
    match result {
        Ok(outcome) => outcome,
        Err(error) => {
            let outcome = Outcome::problem(&error);
            if error.code == ErrorCode::Unauthorized {
                outcome.with_header("www-authenticate", "Bearer")
            } else {
                outcome
            }
        }
    }
}

async fn register(
    state: &AppState,
    runtime: &ProjectRuntime,
    json_body: Option<&Value>,
) -> Result<Outcome, ApiError> {
    let payload = json_body.ok_or_else(|| {
        ApiError::validation(vec![FieldError::new(
            "",
            "required",
            "request body is required",
        )])
    })?;
    let object = payload.as_object().ok_or_else(|| {
        ApiError::validation(vec![FieldError::new(
            "",
            "type",
            "request body must be a JSON object",
        )])
    })?;

    let mut errors = Vec::new();
    let email = match object.get("email").and_then(Value::as_str).map(str::trim) {
        Some(email) if is_valid_email(email) => Some(email.to_ascii_lowercase()),
        Some(_) => {
            errors.push(FieldError::new(
                "email",
                "format",
                "must be a valid email address",
            ));
            None
        }
        None => {
            errors.push(FieldError::new("email", "required", "is required"));
            None
        }
    };
    let password = match object.get("password").and_then(Value::as_str) {
        Some(password) if password.chars().count() >= 8 => Some(password.to_owned()),
        Some(_) => {
            errors.push(FieldError::new(
                "password",
                "min_length",
                "must be at least 8 characters",
            ));
            None
        }
        None => {
            errors.push(FieldError::new("password", "required", "is required"));
            None
        }
    };
    let name = match object.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) if name.trim().is_empty() => None,
        Some(Value::String(name)) => Some(name.trim().to_owned()),
        Some(_) => {
            errors.push(FieldError::new("name", "type", "expected string"));
            None
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }
    let (Some(email), Some(password)) = (email, password) else {
        return Err(ApiError::validation(vec![FieldError::new(
            "",
            "required",
            "invalid registration input",
        )]));
    };

    let existing = storage::records::list_records(&state.pool, &runtime.project_id, USERS_RESOURCE)
        .await
        .map_err(storage_failure)?;
    if existing.iter().any(|record| {
        record
            .data
            .get("email")
            .and_then(Value::as_str)
            .is_some_and(|stored| stored.eq_ignore_ascii_case(&email))
    }) {
        return Err(ApiError {
            code: ErrorCode::UniqueViolation,
            detail: "an account with this email already exists".to_owned(),
            errors: vec![FieldError::new(
                "email",
                "unique_violation",
                "email is already registered",
            )],
            hint: None,
            chaos: false,
        });
    }

    let password_for_hash = password.clone();
    let password_hash =
        tokio::task::spawn_blocking(move || auth::hash_password(&password_for_hash))
            .await
            .map_err(|_| internal_error())?
            .map_err(|_| internal_error())?;

    let key =
        storage::records::allocate_increment_key(&state.pool, &runtime.project_id, USERS_RESOURCE)
            .await
            .map_err(storage_failure)?
            .to_string();
    let mut data = Map::new();
    data.insert("id".to_owned(), json!(key.parse::<i64>().unwrap_or(0)));
    data.insert("email".to_owned(), Value::String(email.clone()));
    data.insert("password_hash".to_owned(), Value::String(password_hash));
    if let Some(name) = &name {
        data.insert("name".to_owned(), Value::String(name.clone()));
    }
    data.insert("created_at".to_owned(), Value::String(now_rfc3339()));

    storage::records::create_record(&state.pool, &runtime.project_id, USERS_RESOURCE, &key, data)
        .await
        .map_err(storage_failure)?;

    let token = auth::issue_token(
        &runtime.jwt_secret,
        &runtime.project_id,
        &key,
        runtime.blueprint.auth.token_ttl_secs,
    )?;
    let user = user_view(key.parse::<i64>().ok(), &email, name.as_deref());
    Ok(Outcome::json(
        StatusCode::CREATED,
        json!({ "user": user, "token": token.token }),
    ))
}

async fn login(
    state: &AppState,
    runtime: &ProjectRuntime,
    json_body: Option<&Value>,
) -> Result<Outcome, ApiError> {
    let payload = json_body.ok_or_else(|| {
        ApiError::validation(vec![FieldError::new(
            "",
            "required",
            "request body is required",
        )])
    })?;
    let object = payload.as_object().ok_or_else(|| {
        ApiError::validation(vec![FieldError::new(
            "",
            "type",
            "request body must be a JSON object",
        )])
    })?;
    let mut errors = Vec::new();
    let email = object.get("email").and_then(Value::as_str).map(str::trim);
    if email.is_none() {
        errors.push(FieldError::new("email", "required", "is required"));
    }
    let password = object.get("password").and_then(Value::as_str);
    if password.is_none() {
        errors.push(FieldError::new("password", "required", "is required"));
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }
    let (Some(email), Some(password)) = (email, password) else {
        return Err(invalid_credentials());
    };

    let users = storage::records::list_records(&state.pool, &runtime.project_id, USERS_RESOURCE)
        .await
        .map_err(storage_failure)?;
    let Some(record) = users.into_iter().find(|record| {
        record
            .data
            .get("email")
            .and_then(Value::as_str)
            .is_some_and(|stored| stored.eq_ignore_ascii_case(email))
    }) else {
        return Err(invalid_credentials());
    };
    let Some(stored_hash) = record.data.get("password_hash").and_then(Value::as_str) else {
        return Err(invalid_credentials());
    };
    let password_owned = password.to_owned();
    let hash_owned = stored_hash.to_owned();
    let verified =
        tokio::task::spawn_blocking(move || auth::verify_password(&password_owned, &hash_owned))
            .await
            .map_err(|_| internal_error())?;
    if !verified {
        return Err(invalid_credentials());
    }

    let token = auth::issue_token(
        &runtime.jwt_secret,
        &runtime.project_id,
        &record.key,
        runtime.blueprint.auth.token_ttl_secs,
    )?;
    let user = user_from_record(&record.data);
    Ok(Outcome::json(
        StatusCode::OK,
        json!({ "user": user, "token": token.token }),
    ))
}

async fn me(
    state: &AppState,
    runtime: &ProjectRuntime,
    headers: &HeaderMap,
) -> Result<Outcome, ApiError> {
    let token = auth::bearer_token(headers).ok_or_else(auth::unauthorized)?;
    let claims = auth::verify_token(&runtime.jwt_secret, &runtime.project_id, token)?;
    let record = storage::records::get_record(
        &state.pool,
        &runtime.project_id,
        USERS_RESOURCE,
        &claims.sub,
    )
    .await
    .map_err(storage_failure)?
    .ok_or_else(auth::unauthorized)?;
    Ok(Outcome::json(
        StatusCode::OK,
        Value::Object(user_from_record(&record.data)),
    ))
}

/// Public user shape returned by auth routes: id, email, and optional name. Never the hash.
pub fn user_from_record(data: &Map<String, Value>) -> Map<String, Value> {
    let mut user = Map::new();
    if let Some(id) = data.get("id") {
        user.insert("id".to_owned(), id.clone());
    }
    if let Some(email) = data.get("email") {
        user.insert("email".to_owned(), email.clone());
    }
    if let Some(name) = data.get("name")
        && !name.is_null()
    {
        user.insert("name".to_owned(), name.clone());
    }
    user
}

fn user_view(id: Option<i64>, email: &str, name: Option<&str>) -> Map<String, Value> {
    let mut user = Map::new();
    if let Some(id) = id {
        user.insert("id".to_owned(), json!(id));
    }
    user.insert("email".to_owned(), Value::String(email.to_owned()));
    if let Some(name) = name {
        user.insert("name".to_owned(), Value::String(name.to_owned()));
    }
    user
}

fn is_valid_email(text: &str) -> bool {
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !text.chars().any(char::is_whitespace)
}

fn invalid_credentials() -> ApiError {
    ApiError::new(
        ErrorCode::InvalidCredentials,
        "email or password is incorrect",
    )
}

fn internal_error() -> ApiError {
    ApiError::new(ErrorCode::InternalError, "authentication service error")
}

fn storage_failure(error: StorageError) -> ApiError {
    tracing::error!(%error, "storage failure during auth");
    ApiError::new(
        ErrorCode::InternalError,
        "the request could not be completed",
    )
}

fn now_rfc3339() -> String {
    let now = OffsetDateTime::now_utc();
    now.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}
