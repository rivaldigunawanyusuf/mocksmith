//! Fireworks inference client for blueprint analysis, enrichment, and natural language revisions.
//!
//! Deterministic importers run before any AI call. Model output is always parsed strictly and
//! validated with the full blueprint validation; invalid output gets one corrective retry and
//! then fails with a visible error.

pub mod client;
pub mod error;
pub mod github_blueprint;
pub mod modes;
pub mod revision;
pub mod schema;

pub use client::{ChatJson, ChatMessage, FireworksClient, FireworksConfig, parse_json_content};
pub use error::AiError;
pub use github_blueprint::build_blueprint_from_scan;
pub use modes::{
    AnalysisOutcome, ChatMeta, ImportReport, UnresolvedItem, analyze_github, analyze_image,
    analyze_notes, count_inferred, enrich_blueprint, enrich_github_blueprint, force_ai_inferred,
    import_openapi_spec, import_prisma_spec, import_sql_spec,
};
pub use revision::{BlueprintDiff, RevisionOutcome, diff_blueprints, revise_blueprint};
pub use schema::{blueprint_draft_schema, enrichment_schema};
