//! Canonical contracts shared by every Mocksmith crate.
//!
//! This crate is pure: no IO, no async runtime, no database or HTTP types.

pub mod blueprint;
pub mod chaos;
pub mod error;
pub mod events;
pub mod export;
pub mod presets;
pub mod validation;

pub use blueprint::{
    Action, AuthConfig, DEFAULT_PRIMARY_KEY, DEFAULT_TOKEN_TTL_SECS, Endpoint, Field, FieldRef,
    FieldType, HttpMethod, IdStrategy, MAX_BLUEPRINT_BYTES, MAX_DESCRIPTION_LEN, MAX_ENDPOINTS,
    MAX_ENUM_VALUES, MAX_FIELDS_PER_RESOURCE, MAX_JSON_DEPTH, MAX_NAME_LEN, MAX_RESOURCES,
    MAX_SCREENS, MAX_SEED_ROWS, ProjectBlueprint, Provenance, RESERVED_RESOURCE_NAMES, Relation,
    Resource, ResponseShape, SCHEMA_VERSION, Screen, SeedSource, SourceInfo, SourceKind, SourceRef,
};
pub use chaos::{ALLOWED_DELAY_MS, ALLOWED_FORCE_STATUSES, ChaosConfig, EndpointChaos};
pub use error::{
    ApiError, ErrorCode, FieldError, ProblemDetails, ValidationErrors, ValidationIssue,
};
pub use events::{
    BlueprintVersionEvent, ChaosChangedEvent, ChaosEffect, HelloEvent, LaggedEvent, Origin,
    RecordOp, RecordsChangedEvent, SeedResetEvent, SseEvent, TrafficEvent, VerifyProgressEvent,
    VersionAuthor,
};
pub use export::{
    ExportFormat, camel_case, openapi_json, openapi_yaml, pascal_case, postgres_ddl, prisma_schema,
    to_yaml, typescript,
};
pub use presets::{PRESET_SLUGS, PresetSummary, list_presets, load_preset, resolve_preset_slug};
pub use validation::{json_depth, validate_blueprint};
