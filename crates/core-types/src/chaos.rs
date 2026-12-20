//! Per-endpoint chaos toggles. Chaos is mutable project state, not part of versioned blueprints.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::blueprint::ProjectBlueprint;
use crate::error::{ApiError, ErrorCode, FieldError};
use crate::events::ChaosEffect;

/// Delay values accepted by the chaos API, in milliseconds.
pub const ALLOWED_DELAY_MS: [u32; 3] = [0, 1500, 3000];
/// Forced failure statuses accepted by the chaos API.
pub const ALLOWED_FORCE_STATUSES: [u16; 2] = [422, 500];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointChaos {
    #[serde(default)]
    pub require_auth: bool,
    #[serde(default)]
    pub delay_ms: u32,
    #[serde(default)]
    pub force_status: Option<u16>,
}

impl EndpointChaos {
    pub fn is_active(&self) -> bool {
        self.require_auth || self.delay_ms > 0 || self.force_status.is_some()
    }

    pub fn validate(&self) -> Result<(), ApiError> {
        let mut errors = Vec::new();
        if !ALLOWED_DELAY_MS.contains(&self.delay_ms) {
            errors.push(FieldError::new(
                "delay_ms",
                "invalid_value",
                "must be 0, 1500, or 3000",
            ));
        }
        if let Some(status) = self.force_status
            && !ALLOWED_FORCE_STATUSES.contains(&status)
        {
            errors.push(FieldError::new(
                "force_status",
                "invalid_value",
                "must be null, 422, or 500",
            ));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ApiError::validation(errors))
        }
    }

    /// Effects in the order the router applies them.
    pub fn effects(&self) -> Vec<ChaosEffect> {
        let mut effects = Vec::new();
        if self.require_auth {
            effects.push(ChaosEffect::RequireAuth);
        }
        if self.delay_ms > 0 {
            effects.push(ChaosEffect::Delay);
        }
        if self.force_status.is_some() {
            effects.push(ChaosEffect::ForceStatus);
        }
        effects
    }
}

/// Map of endpoint ID to its chaos toggles, stored as `projects.chaos`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ChaosConfig(pub BTreeMap<String, EndpointChaos>);

impl ChaosConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, endpoint_id: &str) -> Option<&EndpointChaos> {
        self.0.get(endpoint_id)
    }

    pub fn insert(&mut self, endpoint_id: impl Into<String>, chaos: EndpointChaos) {
        self.0.insert(endpoint_id.into(), chaos);
    }

    pub fn remove(&mut self, endpoint_id: &str) -> Option<EndpointChaos> {
        self.0.remove(endpoint_id)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &EndpointChaos)> {
        self.0.iter().map(|(id, chaos)| (id.as_str(), chaos))
    }

    /// Every toggle must name a known endpoint and use allowed values.
    pub fn validate_against(&self, blueprint: &ProjectBlueprint) -> Result<(), ApiError> {
        let mut errors = Vec::new();
        for (endpoint_id, chaos) in &self.0 {
            if blueprint.endpoint(endpoint_id).is_none() {
                errors.push(FieldError::new(
                    endpoint_id.clone(),
                    "unknown_endpoint",
                    "endpoint does not exist in the current blueprint",
                ));
            }
            if let Err(error) = chaos.validate() {
                errors.extend(error.errors);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ApiError {
                code: ErrorCode::ValidationFailed,
                detail: match errors.len() {
                    1 => "1 chaos setting is invalid".to_owned(),
                    count => format!("{count} chaos settings are invalid"),
                },
                errors,
                hint: None,
                chaos: false,
            })
        }
    }
}
