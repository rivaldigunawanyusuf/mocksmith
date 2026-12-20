//! Mocksmith HTTP server library: management API, mock router, SSE stream, and static SPA.

pub mod config;
pub mod management;
pub mod sse;

use std::num::NonZeroU32;
use std::sync::Arc;

use axum::Router;
use axum::http::header::{HeaderValue, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use mock_router::AppState;
use storage::PgPool;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

pub use config::Config;

/// Shared server state: database pool, config, and the mock router runtime state.
#[derive(Clone)]
pub struct ServerState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub router: AppState,
    /// Drift verification runs: 3 per project per hour.
    pub verify_limiter: Arc<DefaultKeyedRateLimiter<String>>,
}

impl ServerState {
    pub fn new(config: Config, pool: PgPool) -> Self {
        let router = AppState::new(pool.clone(), config.router_config());
        let burst = NonZeroU32::new(3).unwrap_or(NonZeroU32::MIN);
        Self {
            pool,
            config: Arc::new(config),
            router,
            verify_limiter: Arc::new(RateLimiter::keyed(Quota::per_hour(burst))),
        }
    }
}

/// Builds the full application router: health, management API, mock router, and SPA fallback.
pub fn build_app(config: Config, pool: PgPool) -> Router {
    let state = ServerState::new(config, pool);
    let web_dir = state.config.web_dir.clone();
    let mut app = Router::new()
        .merge(management::management_router(state.clone()))
        .merge(mock_router::router(state.router.clone()))
        .layer(SetResponseHeaderLayer::if_not_present(
            X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ))
        .layer(TraceLayer::new_for_http());

    app = if web_dir.is_dir() {
        let index = web_dir.join("index.html");
        app.fallback_service(ServeDir::new(web_dir).fallback(ServeFile::new(index)))
    } else {
        app.fallback(|| async {
            (
                axum::http::StatusCode::NOT_FOUND,
                axum::Json(serde_json::json!({
                    "type": "about:blank",
                    "title": "Not found",
                    "status": 404,
                    "code": "route_not_found",
                    "detail": "no route matches this request"
                })),
            )
        })
    };
    app
}
