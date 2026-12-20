//! Runtime configuration loaded from environment variables and `.env`.

use std::env;
use std::path::PathBuf;

use anyhow::{Result, bail};
use mock_router::RouterConfig;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub bind: String,
    pub public_origin: String,
    pub web_dir: PathBuf,
    pub ip_hash_salt: String,
    pub project_ttl_hours: i64,
    pub allow_private_targets: bool,
    pub rate_limit_disabled: bool,
    pub ai_daily_call_cap: u32,
    pub fireworks_api_key: String,
    pub fireworks_base_url: String,
    pub fireworks_model_text: String,
    pub fireworks_model_vision: String,
    pub github_token: String,
    pub rust_log: String,
}

impl Config {
    /// Loads configuration from the process environment. `MOCKSMITH_IP_HASH_SALT` is required.
    pub fn from_env() -> Result<Self> {
        let ip_hash_salt = env::var("MOCKSMITH_IP_HASH_SALT").unwrap_or_default();
        if ip_hash_salt.trim().is_empty() {
            bail!("MOCKSMITH_IP_HASH_SALT must be set to a random value");
        }
        Ok(Self {
            database_url: env_or(
                "DATABASE_URL",
                "postgres://mocksmith:mocksmith@127.0.0.1:5432/mocksmith",
            ),
            bind: env_or("MOCKSMITH_BIND", "127.0.0.1:8080"),
            public_origin: env_or("MOCKSMITH_PUBLIC_ORIGIN", "http://127.0.0.1:8080")
                .trim_end_matches('/')
                .to_owned(),
            web_dir: PathBuf::from(env_or("MOCKSMITH_WEB_DIR", "apps/web/build")),
            ip_hash_salt,
            project_ttl_hours: env_parse("MOCKSMITH_PROJECT_TTL_HOURS", 72)?,
            allow_private_targets: env_bool("MOCKSMITH_ALLOW_PRIVATE_TARGETS", false),
            rate_limit_disabled: env_bool("MOCKSMITH_RATE_LIMIT_DISABLED", false),
            ai_daily_call_cap: env_parse("MOCKSMITH_AI_DAILY_CALL_CAP", 500)?,
            fireworks_api_key: env::var("FIREWORKS_API_KEY").unwrap_or_default(),
            fireworks_base_url: env_or(
                "FIREWORKS_BASE_URL",
                "https://api.fireworks.ai/inference/v1",
            ),
            fireworks_model_text: env_or(
                "FIREWORKS_MODEL_TEXT",
                "accounts/fireworks/models/glm-5p3-flash",
            ),
            fireworks_model_vision: env_or(
                "FIREWORKS_MODEL_VISION",
                "accounts/fireworks/models/kimi-k3",
            ),
            github_token: env::var("GITHUB_TOKEN").unwrap_or_default(),
            rust_log: env_or("RUST_LOG", "info"),
        })
    }

    /// Configuration for integration tests: no static web dir, fixed origin and salt.
    pub fn for_tests(public_origin: &str) -> Self {
        Self {
            database_url: String::new(),
            bind: "127.0.0.1:0".to_owned(),
            public_origin: public_origin.to_owned(),
            web_dir: PathBuf::from("__missing_web_dir__"),
            ip_hash_salt: "test-salt".to_owned(),
            project_ttl_hours: 72,
            allow_private_targets: false,
            rate_limit_disabled: false,
            ai_daily_call_cap: 500,
            fireworks_api_key: String::new(),
            fireworks_base_url: "https://api.fireworks.ai/inference/v1".to_owned(),
            fireworks_model_text: "accounts/fireworks/models/glm-5p3-flash".to_owned(),
            fireworks_model_vision: "accounts/fireworks/models/kimi-k3".to_owned(),
            github_token: String::new(),
            rust_log: "info".to_owned(),
        }
    }

    pub fn router_config(&self) -> RouterConfig {
        RouterConfig {
            ip_hash_salt: self.ip_hash_salt.clone(),
            rate_limit_disabled: self.rate_limit_disabled,
            public_origin: self.public_origin.clone(),
            ..RouterConfig::default()
        }
    }

    pub fn project_ttl(&self) -> time::Duration {
        time::Duration::hours(self.project_ttl_hours.max(1))
    }
}

fn env_or(name: &str, default: &str) -> String {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => value,
        _ => default.to_owned(),
    }
}

fn env_parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match env::var(name) {
        Ok(raw) if !raw.trim().is_empty() => raw
            .trim()
            .parse::<T>()
            .map_err(|_| anyhow::anyhow!("{name} has an invalid value")),
        _ => Ok(default),
    }
}

fn env_bool(name: &str, default: bool) -> bool {
    match env::var(name) {
        Ok(raw) => matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => default,
    }
}
