//! Canonical `ProjectBlueprint` schema shared by every input mode and consumer.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::ValidationErrors;
use crate::validation::validate_blueprint;

/// Current blueprint format version.
pub const SCHEMA_VERSION: u32 = 1;

pub const MAX_NAME_LEN: usize = 80;
pub const MAX_DESCRIPTION_LEN: usize = 500;
pub const MAX_RESOURCES: usize = 30;
pub const MAX_FIELDS_PER_RESOURCE: usize = 60;
pub const MAX_ENDPOINTS: usize = 150;
pub const MAX_SCREENS: usize = 50;
pub const MAX_SEED_ROWS: usize = 50;
pub const MAX_ENUM_VALUES: usize = 50;
pub const MAX_JSON_DEPTH: usize = 8;
pub const MAX_BLUEPRINT_BYTES: usize = 512 * 1024;
pub const RESERVED_RESOURCE_NAMES: [&str; 2] = ["auth", "_users"];
pub const DEFAULT_PRIMARY_KEY: &str = "id";
pub const DEFAULT_TOKEN_TTL_SECS: u32 = 3600;

/// The single canonical description of a mock API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectBlueprint {
    pub schema_version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub source: SourceInfo,
    #[serde(default)]
    pub auth: AuthConfig,
    pub resources: Vec<Resource>,
    pub endpoints: Vec<Endpoint>,
    #[serde(default)]
    pub screens: Vec<Screen>,
}

impl ProjectBlueprint {
    /// Validates every schema, limit, and cross-reference rule.
    pub fn validate(&self) -> Result<(), ValidationErrors> {
        validate_blueprint(self)
    }

    /// Relations derived from `Field.references`; the single source of truth for links.
    pub fn relations(&self) -> Vec<Relation> {
        let mut relations = Vec::new();
        for resource in &self.resources {
            for field in &resource.fields {
                if let Some(reference) = &field.references {
                    relations.push(Relation {
                        from_resource: resource.name.clone(),
                        from_field: field.name.clone(),
                        to_resource: reference.resource.clone(),
                        to_field: reference.field.clone(),
                    });
                }
            }
        }
        relations
    }

    pub fn resource(&self, name: &str) -> Option<&Resource> {
        self.resources.iter().find(|resource| resource.name == name)
    }

    pub fn endpoint(&self, id: &str) -> Option<&Endpoint> {
        self.endpoints.iter().find(|endpoint| endpoint.id == id)
    }

    /// JSON Schema for the blueprint, used for documentation and AI structured output.
    pub fn json_schema() -> Result<Value, serde_json::Error> {
        serde_json::to_value(schemars::schema_for!(ProjectBlueprint))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceInfo {
    pub kind: SourceKind,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Preset,
    Sql,
    Prisma,
    Openapi,
    JsonSample,
    GithubRepo,
    Image,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_token_ttl_secs")]
    pub token_ttl_secs: u32,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            token_ttl_secs: DEFAULT_TOKEN_TTL_SECS,
        }
    }
}

fn default_token_ttl_secs() -> u32 {
    DEFAULT_TOKEN_TTL_SECS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "default_primary_key")]
    pub primary_key: String,
    #[serde(default)]
    pub id_strategy: IdStrategy,
    pub fields: Vec<Field>,
    #[serde(default)]
    pub seed: Vec<Map<String, Value>>,
    #[serde(default)]
    pub seed_source: SeedSource,
    pub provenance: Provenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
}

impl Resource {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.name == name)
    }

    pub fn primary_key_field(&self) -> Option<&Field> {
        self.field(&self.primary_key)
    }
}

fn default_primary_key() -> String {
    DEFAULT_PRIMARY_KEY.to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdStrategy {
    #[default]
    Increment,
    Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SeedSource {
    #[default]
    Fixture,
    Deterministic,
    AiGenerated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub unique: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enum_values: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<FieldRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub provenance: Provenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    String,
    Text,
    Integer,
    Number,
    Boolean,
    Datetime,
    Date,
    Uuid,
    Email,
    Url,
    Enum,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldRef {
    pub resource: String,
    pub field: String,
}

/// Many-to-one link derived from a field's `references`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Relation {
    pub from_resource: String,
    pub from_field: String,
    pub to_resource: String,
    pub to_field: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub id: String,
    pub method: HttpMethod,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    pub action: Action,
    #[serde(default)]
    pub auth_required: bool,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub response_shape: ResponseShape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_response: Option<Value>,
    pub provenance: Provenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HttpMethod {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "PATCH" => Ok(Self::Patch),
            "DELETE" => Ok(Self::Delete),
            other => Err(format!("unknown HTTP method: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    List,
    Get,
    Create,
    Replace,
    Update,
    Delete,
    Custom,
}

impl Action {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Get => "get",
            Self::Create => "create",
            Self::Replace => "replace",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::Custom => "custom",
        }
    }

    /// Method required by the default CRUD mapping; `Custom` accepts any method.
    pub const fn crud_method(self) -> Option<HttpMethod> {
        match self {
            Self::List | Self::Get => Some(HttpMethod::Get),
            Self::Create => Some(HttpMethod::Post),
            Self::Replace => Some(HttpMethod::Put),
            Self::Update => Some(HttpMethod::Patch),
            Self::Delete => Some(HttpMethod::Delete),
            Self::Custom => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResponseShape {
    #[default]
    Envelope,
    BareArray,
    Object,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub endpoint_ids: Vec<String>,
    pub provenance: Provenance,
}

/// Where an element came from and how much it can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    SchemaVerified,
    AiInferred,
    UserEdited,
}

impl Provenance {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SchemaVerified => "schema_verified",
            Self::AiInferred => "ai_inferred",
            Self::UserEdited => "user_edited",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
