//! Universal mock router for `/api/m/{project_id}/{*path}`.
//!
//! Owns route matching, chaos, mock JWT auth, payload validation, stateful JSONB CRUD,
//! rate limiting, and the SSE broadcast registry. It knows nothing about AI or external hosts.

pub mod auth;
pub mod auth_routes;
pub mod config;
pub mod events;
pub mod matching;
pub mod mock_handler;
pub mod query;
pub mod rate_limit;
pub mod redact;
pub mod respond;
pub mod rules;
pub mod runtime;
pub mod state;
pub mod validate;

pub use config::RouterConfig;
pub use events::EventHub;
pub use runtime::{ProjectRuntime, RuntimeCache};
pub use state::AppState;

use axum::Router;
use axum::routing::any;

/// Builds the mock router with the wildcard catch-all and the bare project route.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/m/{project_id}", any(mock_handler::mock_entry))
        .route("/api/m/{project_id}/{*path}", any(mock_handler::mock_entry))
        .with_state(state)
}
