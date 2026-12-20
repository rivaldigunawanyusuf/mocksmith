//! Mock JWT issuing and verification, plus Argon2id password hashing for `_users`.

use argon2::password_hash::phc::PasswordHash;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::http::HeaderMap;
use axum::http::header::AUTHORIZATION;
use core_types::{ApiError, ErrorCode};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

pub const ISSUER: &str = "mocksmith";
pub const USERS_RESOURCE: &str = "_users";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Claims {
    pub sub: String,
    pub iat: i64,
    pub exp: i64,
    pub iss: String,
    pub aud: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedToken {
    pub token: String,
    pub expires_at: OffsetDateTime,
}

/// Issues an HS256 token for one user of a project.
pub fn issue_token(
    secret: &[u8],
    project_id: &str,
    user_key: &str,
    ttl_secs: u32,
) -> Result<IssuedToken, ApiError> {
    let now = OffsetDateTime::now_utc();
    let iat = now.unix_timestamp();
    let exp = iat + i64::from(ttl_secs.max(1));
    let claims = Claims {
        sub: user_key.to_owned(),
        iat,
        exp,
        iss: ISSUER.to_owned(),
        aud: project_id.to_owned(),
    };
    let key = EncodingKey::from_secret(secret).map_err(|_| internal_error())?;
    let token = jsonwebtoken::encode(&Header::new(Algorithm::HS256), &claims, &key)
        .map_err(|_| internal_error())?;
    let expires_at = OffsetDateTime::from_unix_timestamp(exp).unwrap_or(now);
    Ok(IssuedToken { token, expires_at })
}

/// Verifies signature, algorithm (HS256 only), issuer, audience, and expiry with 30 s leeway.
pub fn verify_token(secret: &[u8], project_id: &str, token: &str) -> Result<Claims, ApiError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.leeway = 30;
    validation.validate_exp = true;
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[project_id]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    let key = DecodingKey::from_secret(secret).map_err(|_| unauthorized())?;
    jsonwebtoken::decode::<Claims>(token, &key, &validation)
        .map(|data| data.claims)
        .map_err(|_| unauthorized())
}

/// Extracts the bearer token from an `Authorization` header.
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

/// Hashes a password with Argon2id default parameters. CPU bound: call from `spawn_blocking`.
pub fn hash_password(password: &str) -> Result<String, ApiError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|_| internal_error())
}

/// Verifies a password against a stored PHC string. CPU bound: call from `spawn_blocking`.
pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| {
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
}

pub fn unauthorized() -> ApiError {
    ApiError::new(ErrorCode::Unauthorized, "a valid bearer token is required")
}

fn internal_error() -> ApiError {
    ApiError::new(ErrorCode::InternalError, "authentication service error")
}
