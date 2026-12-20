//! Server-sent event payloads streamed on `GET /api/projects/{id}/events`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;

use crate::blueprint::HttpMethod;
use crate::chaos::EndpointChaos;

/// Who triggered a request or record change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    External,
    Workspace,
    Mcp,
}

impl Origin {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::External => "external",
            Self::Workspace => "workspace",
            Self::Mcp => "mcp",
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Origin {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "external" => Ok(Self::External),
            "workspace" => Ok(Self::Workspace),
            "mcp" => Ok(Self::Mcp),
            other => Err(format!("unknown origin: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordOp {
    Create,
    Update,
    Delete,
}

/// Why a blueprint version was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionAuthor {
    Import,
    UserEdit,
    AiRevision,
    Rollback,
}

impl VersionAuthor {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::UserEdit => "user_edit",
            Self::AiRevision => "ai_revision",
            Self::Rollback => "rollback",
        }
    }
}

impl fmt::Display for VersionAuthor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for VersionAuthor {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "import" => Ok(Self::Import),
            "user_edit" => Ok(Self::UserEdit),
            "ai_revision" => Ok(Self::AiRevision),
            "rollback" => Ok(Self::Rollback),
            other => Err(format!("unknown version author: {other}")),
        }
    }
}

/// Chaos effects applied to a request, listed in application order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChaosEffect {
    RequireAuth,
    Delay,
    ForceStatus,
}

impl ChaosEffect {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RequireAuth => "require_auth",
            Self::Delay => "delay",
            Self::ForceStatus => "force_status",
        }
    }
}

impl fmt::Display for ChaosEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ChaosEffect {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "require_auth" => Ok(Self::RequireAuth),
            "delay" => Ok(Self::Delay),
            "force_status" => Ok(Self::ForceStatus),
            other => Err(format!("unknown chaos effect: {other}")),
        }
    }
}

/// Sent once when an event stream opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloEvent {
    pub project_id: String,
    pub version: i32,
    #[serde(with = "time::serde::rfc3339")]
    pub server_time: OffsetDateTime,
}

/// One completed mock request, broadcast as the `request` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrafficEvent {
    pub log_id: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub received_at: OffsetDateTime,
    pub method: HttpMethod,
    pub path: String,
    pub endpoint_id: String,
    pub status: u16,
    pub duration_ms: u64,
    pub simulated_delay_ms: u64,
    #[serde(default)]
    pub chaos: Vec<ChaosEffect>,
    pub origin: Origin,
    /// Table node ID for the Flow Map: the resource name, when the request matched one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// Screen node IDs whose `endpoint_ids` include the matched endpoint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screen_ids: Vec<String>,
    /// Request headers with sensitive values redacted.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub request_headers: Map<String, Value>,
    /// Redacted request body summary, truncated for the inspector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body_preview: Option<String>,
    /// Response body summary, truncated for the inspector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_body_preview: Option<String>,
    #[serde(default)]
    pub response_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordsChangedEvent {
    pub resource: String,
    pub op: RecordOp,
    pub key: Value,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintVersionEvent {
    pub version: i32,
    pub created_by: VersionAuthor,
    pub change_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChaosChangedEvent {
    pub endpoint_id: String,
    pub chaos: Option<EndpointChaos>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedResetEvent {
    pub resources: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyProgressEvent {
    pub done: u32,
    pub total: u32,
    pub current_endpoint_id: String,
}

/// Sent when a slow subscriber missed events and must refetch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaggedEvent {
    pub missed: u64,
}

/// Every event name and payload that can travel over the project event stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum SseEvent {
    Hello(HelloEvent),
    Request(TrafficEvent),
    RecordsChanged(RecordsChangedEvent),
    BlueprintVersion(BlueprintVersionEvent),
    ChaosChanged(ChaosChangedEvent),
    SeedReset(SeedResetEvent),
    VerifyProgress(VerifyProgressEvent),
    Lagged(LaggedEvent),
}

impl SseEvent {
    /// SSE `event:` field value.
    pub const fn event_name(&self) -> &'static str {
        match self {
            Self::Hello(_) => "hello",
            Self::Request(_) => "request",
            Self::RecordsChanged(_) => "records_changed",
            Self::BlueprintVersion(_) => "blueprint_version",
            Self::ChaosChanged(_) => "chaos_changed",
            Self::SeedReset(_) => "seed_reset",
            Self::VerifyProgress(_) => "verify_progress",
            Self::Lagged(_) => "lagged",
        }
    }

    /// SSE `data:` payload for this event, without the enum tag.
    pub fn payload(&self) -> Result<Value, serde_json::Error> {
        match self {
            Self::Hello(event) => serde_json::to_value(event),
            Self::Request(event) => serde_json::to_value(event),
            Self::RecordsChanged(event) => serde_json::to_value(event),
            Self::BlueprintVersion(event) => serde_json::to_value(event),
            Self::ChaosChanged(event) => serde_json::to_value(event),
            Self::SeedReset(event) => serde_json::to_value(event),
            Self::VerifyProgress(event) => serde_json::to_value(event),
            Self::Lagged(event) => serde_json::to_value(event),
        }
    }
}
