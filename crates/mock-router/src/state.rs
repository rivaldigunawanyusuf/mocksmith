//! Shared router state: database pool, config, runtime cache, event hub, limiters.

use std::fmt::Write as _;
use std::net::IpAddr;
use std::sync::Arc;

use governor::{DefaultKeyedRateLimiter, RateLimiter};
use sha2::{Digest, Sha256};
use storage::PgPool;

use crate::config::RouterConfig;
use crate::events::EventHub;
use crate::runtime::RuntimeCache;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<RouterConfig>,
    pub runtimes: Arc<RuntimeCache>,
    pub events: Arc<EventHub>,
    pub limiters: Arc<Limiters>,
}

impl AppState {
    pub fn new(pool: PgPool, config: RouterConfig) -> Self {
        let config = Arc::new(config);
        let limiters = Arc::new(Limiters::new(&config));
        Self {
            pool,
            config,
            runtimes: Arc::new(RuntimeCache::new()),
            events: Arc::new(EventHub::new()),
            limiters,
        }
    }

    /// Salted SHA-256 of a client IP, truncated to 16 hex characters.
    pub fn hash_ip(&self, ip: IpAddr) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.config.ip_hash_salt.as_bytes());
        hasher.update(b":");
        hasher.update(ip.to_string().as_bytes());
        let digest = hasher.finalize();
        let mut out = String::with_capacity(16);
        for byte in digest.iter().take(8) {
            // Writing to a String cannot fail.
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}

pub struct Limiters {
    /// Keyed by `(project_id, ip_hash)`.
    pub mock_ip: DefaultKeyedRateLimiter<(String, String)>,
    /// Keyed by `project_id`.
    pub mock_project: DefaultKeyedRateLimiter<String>,
    /// Auth routes, keyed by `(project_id, ip_hash)`.
    pub auth: DefaultKeyedRateLimiter<(String, String)>,
}

impl Limiters {
    pub fn new(config: &RouterConfig) -> Self {
        Self {
            mock_ip: RateLimiter::keyed(config.per_ip_quota),
            mock_project: RateLimiter::keyed(config.per_project_quota),
            auth: RateLimiter::keyed(config.auth_quota),
        }
    }
}
