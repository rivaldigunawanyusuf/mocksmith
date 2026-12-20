//! Tunables for the mock router. Defaults match the published limits.

use std::num::NonZeroU32;

use governor::Quota;

pub const DEFAULT_MAX_BODY_BYTES: usize = 256 * 1024;
pub const DEFAULT_MAX_PATH_LEN: usize = 512;
pub const DEFAULT_MAX_QUERY_LEN: usize = 2 * 1024;
pub const DEFAULT_MAX_RECORDS_PER_RESOURCE: i64 = 1_000;
pub const DEFAULT_MAX_RECORDS_PER_PROJECT: i64 = 5_000;
pub const DEFAULT_LOG_BODY_LIMIT: usize = 16 * 1024;
pub const DEFAULT_PREVIEW_LIMIT: usize = 512;

#[derive(Debug, Clone)]
pub struct RouterConfig {
    /// Salt for hashing client IPs before they are stored or used as limiter keys.
    pub ip_hash_salt: String,
    /// Benchmark profile only; disables mock and auth rate limiting.
    pub rate_limit_disabled: bool,
    pub public_origin: String,
    pub max_body_bytes: usize,
    pub max_path_len: usize,
    pub max_query_len: usize,
    /// Per client IP hash and project: 30 req/s sustained, burst 60.
    pub per_ip_quota: Quota,
    /// Per project across all clients: 300 req/s, burst 300.
    pub per_project_quota: Quota,
    /// Register and login: 10 requests per minute per IP hash per project.
    pub auth_quota: Quota,
    pub max_records_per_resource: i64,
    pub max_records_per_project: i64,
    pub log_body_limit: usize,
    pub preview_limit: usize,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            ip_hash_salt: String::new(),
            rate_limit_disabled: false,
            public_origin: "http://127.0.0.1:8080".to_owned(),
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            max_path_len: DEFAULT_MAX_PATH_LEN,
            max_query_len: DEFAULT_MAX_QUERY_LEN,
            per_ip_quota: Quota::per_second(nz(30)).allow_burst(nz(60)),
            per_project_quota: Quota::per_second(nz(300)).allow_burst(nz(300)),
            auth_quota: Quota::per_minute(nz(10)).allow_burst(nz(10)),
            max_records_per_resource: DEFAULT_MAX_RECORDS_PER_RESOURCE,
            max_records_per_project: DEFAULT_MAX_RECORDS_PER_PROJECT,
            log_body_limit: DEFAULT_LOG_BODY_LIMIT,
            preview_limit: DEFAULT_PREVIEW_LIMIT,
        }
    }
}

fn nz(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap_or(NonZeroU32::MIN)
}
