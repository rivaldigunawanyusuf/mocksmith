//! The three analysis modes: image, structured specs (SQL, Prisma, OpenAPI, notes), and repos.

use ast_engine::importers::openapi::import_openapi;
use ast_engine::importers::prisma::import_prisma;
use ast_engine::importers::sql::import_sql;
use ast_engine::{FetchError, RepoLimits, ScanReport};
use base64::Engine as _;
use core_types::{
    FieldRef, ProjectBlueprint, Provenance, Screen, SeedSource, SourceInfo, SourceKind,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::client::{ChatJson, ChatMessage, FireworksClient};
use crate::error::AiError;
use crate::github_blueprint::{build_blueprint_from_scan, unresolved_items};
use crate::schema::{blueprint_draft_schema, enrichment_schema};

const MAX_NOTES_CHARS: usize = 24_000;

const BLUEPRINT_SYSTEM_PROMPT: &str = "You design API blueprints for Mocksmith. Return only JSON matching the provided schema. Rules: schema_version is 1. Resource names are plural snake_case matching ^[a-z][a-z0-9_]{0,47}$ and must not be 'auth' or '_users'. Every resource has a primary key field named 'id' with type 'integer' (id_strategy 'increment') or type 'uuid' (id_strategy 'uuid'), marked read_only and unique. Field names match ^[a-zA-Z][a-zA-Z0-9_]{0,63}$. Give every resource and field a short description. Use type 'enum' with enum_values for status, type, role, and state fields. Endpoints: six CRUD endpoints per resource with ids '<resource>.list' GET '/<resource>', '<resource>.get' GET '/<resource>/{id}', '<resource>.create' POST '/<resource>', '<resource>.replace' PUT '/<resource>/{id}', '<resource>.update' PATCH '/<resource>/{id}', '<resource>.delete' DELETE '/<resource>/{id}'. Custom endpoints use ids 'custom.<slug>' with action 'custom'. Every endpoint needs a summary. Seed rows (6 to 12 per resource) must be realistic, domain-accurate, match every field type and constraint, satisfy foreign keys, use example.com or example.org emails and fictional names, and never use lorem ipsum. Mark model-created resources, fields, endpoints, and screens with provenance 'ai_inferred' and resources with seed_source 'ai_generated'. Screens reference existing endpoint ids only.";

const ENRICH_SYSTEM_PROMPT: &str = "You enrich an existing API blueprint. Return only JSON matching the provided schema. Write a one-sentence description for every resource and a short description for every field. Produce 6 to 12 realistic, domain-accurate seed rows per resource that satisfy every field type, required flag, unique constraint, enum value, and foreign key reference. Primary keys must be unique integers starting at 1 for increment resources. Use example.com or example.org emails and fictional names. Never use lorem ipsum. Only reference resources and fields that already exist.";

const GITHUB_ENRICH_SYSTEM_PROMPT: &str = "You complete an API blueprint extracted deterministically from a frontend codebase. Return only JSON matching the provided schema. Add field references (many-to-one foreign keys) where names imply a relation to another resource's primary key. Propose screens that group existing endpoint ids for realistic user flows. Write a one-sentence description for every resource and a short description for every field. Produce 6 to 12 realistic, domain-accurate seed rows per resource that satisfy every field type, required flag, unique constraint, enum value, and reference. Use example.com or example.org emails and fictional names. Never use lorem ipsum. Only reference resources, fields, and endpoint ids that already exist.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedItem {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub kind: String,
    pub verified_items: u32,
    pub inferred_items: u32,
    pub unresolved: Vec<UnresolvedItem>,
    pub warnings: Vec<String>,
    pub ai_model: Option<String>,
    pub ai_latency_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct AnalysisOutcome {
    pub blueprint: ProjectBlueprint,
    pub report: ImportReport,
}

#[derive(Debug, Clone)]
pub struct ChatMeta {
    pub model: String,
    pub latency_ms: u64,
}

impl From<&ChatJson> for ChatMeta {
    fn from(chat: &ChatJson) -> Self {
        Self {
            model: chat.model.clone(),
            latency_ms: chat.latency_ms,
        }
    }
}

/// Counts elements the model created or changed.
pub fn count_inferred(blueprint: &ProjectBlueprint) -> u32 {
    let mut count = 0u32;
    for resource in &blueprint.resources {
        if resource.provenance == Provenance::AiInferred {
            count += 1;
        }
        if resource.seed_source == SeedSource::AiGenerated {
            count += 1;
        }
        count += resource
            .fields
            .iter()
            .filter(|field| field.provenance == Provenance::AiInferred)
            .count() as u32;
    }
    count += blueprint
        .endpoints
        .iter()
        .filter(|endpoint| endpoint.provenance == Provenance::AiInferred)
        .count() as u32;
    count += blueprint
        .screens
        .iter()
        .filter(|screen| screen.provenance == Provenance::AiInferred)
        .count() as u32;
    count
}

/// Marks every element as model-created and every seed as model-generated.
pub fn force_ai_inferred(blueprint: &mut ProjectBlueprint) {
    for resource in &mut blueprint.resources {
        resource.provenance = Provenance::AiInferred;
        resource.seed_source = SeedSource::AiGenerated;
        for field in &mut resource.fields {
            field.provenance = Provenance::AiInferred;
        }
    }
    for endpoint in &mut blueprint.endpoints {
        endpoint.provenance = Provenance::AiInferred;
    }
    for screen in &mut blueprint.screens {
        screen.provenance = Provenance::AiInferred;
    }
}

// ---------------------------------------------------------------------------
// Blueprint generation with one validation retry
// ---------------------------------------------------------------------------

async fn request_blueprint_with_retry(
    client: &FireworksClient,
    model: &str,
    messages: &[ChatMessage],
) -> Result<(ProjectBlueprint, ChatMeta), AiError> {
    let schema = blueprint_draft_schema();
    let mut conversation = messages.to_vec();
    for attempt in 0..2 {
        let chat = client
            .chat_json(model, &conversation, "project_blueprint", &schema)
            .await?;
        let parsed: Result<ProjectBlueprint, serde_json::Error> =
            serde_json::from_value(chat.value.clone());
        let failure = match parsed {
            Ok(blueprint) => match blueprint.validate() {
                Ok(()) => return Ok((blueprint, ChatMeta::from(&chat))),
                Err(errors) => format_validation_feedback(&errors.0),
            },
            Err(error) => format!("output did not match the blueprint schema: {error}"),
        };
        if attempt == 1 {
            return Err(
                match serde_json::from_value::<ProjectBlueprint>(chat.value) {
                    Ok(blueprint) => AiError::Validation(
                        blueprint
                            .validate()
                            .err()
                            .map(|errors| errors.0)
                            .unwrap_or_default(),
                    ),
                    Err(_) => AiError::InvalidResponse(failure),
                },
            );
        }
        conversation.push(ChatMessage::text("assistant", chat.content));
        conversation.push(ChatMessage::text(
            "user",
            format!(
                "The previous JSON failed validation: {failure}. Fix every issue and return the complete corrected JSON only."
            ),
        ));
    }
    Err(AiError::InvalidResponse(
        "model returned no usable blueprint".to_owned(),
    ))
}

fn format_validation_feedback(issues: &[core_types::ValidationIssue]) -> String {
    issues
        .iter()
        .take(20)
        .map(|issue| format!("{} ({}): {}", issue.path, issue.code, issue.message))
        .collect::<Vec<_>>()
        .join("; ")
}

// ---------------------------------------------------------------------------
// Mode 1: image
// ---------------------------------------------------------------------------

pub async fn analyze_image(
    client: &FireworksClient,
    image_bytes: &[u8],
    mime: &str,
) -> Result<AnalysisOutcome, AiError> {
    if !client.is_configured() {
        return Err(AiError::Disabled);
    }
    if image_bytes.is_empty() {
        return Err(AiError::InvalidInput("image file is empty".to_owned()));
    }
    let data_url = format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(image_bytes)
    );
    let messages = vec![
        ChatMessage::text("system", BLUEPRINT_SYSTEM_PROMPT),
        ChatMessage::user_content(json!([
            {
                "type": "text",
                "text": "Analyze this UI screenshot. Infer the screens, resources, relations, endpoints, and realistic seed records of the API behind it. Mark every element provenance ai_inferred and seed_source ai_generated."
            },
            { "type": "image_url", "image_url": { "url": data_url } }
        ])),
    ];
    let (mut blueprint, meta) =
        request_blueprint_with_retry(client, client.model_vision(), &messages).await?;
    blueprint.source = SourceInfo {
        kind: SourceKind::Image,
        label: "Uploaded screenshot".to_owned(),
        ai_model: Some(meta.model.clone()),
    };
    force_ai_inferred(&mut blueprint);
    blueprint
        .validate()
        .map_err(|errors| AiError::Validation(errors.0))?;
    let inferred = count_inferred(&blueprint);
    Ok(AnalysisOutcome {
        blueprint,
        report: ImportReport {
            kind: "image".to_owned(),
            verified_items: 0,
            inferred_items: inferred,
            unresolved: Vec::new(),
            warnings: Vec::new(),
            ai_model: Some(meta.model),
            ai_latency_ms: Some(meta.latency_ms),
        },
    })
}

// ---------------------------------------------------------------------------
// Mode 2: structured specs and notes
// ---------------------------------------------------------------------------

pub async fn import_sql_spec(
    client: Option<&FireworksClient>,
    text: &str,
    ai_enrich: bool,
) -> Result<AnalysisOutcome, AiError> {
    let imported = import_sql(text).map_err(map_import_error)?;
    let mut blueprint = imported.blueprint;
    let mut report = ImportReport {
        kind: "sql".to_owned(),
        verified_items: imported.verified_items as u32,
        inferred_items: 0,
        unresolved: Vec::new(),
        warnings: imported.warnings,
        ai_model: None,
        ai_latency_ms: None,
    };
    if ai_enrich {
        let client = require_client(client)?;
        let meta = enrich_blueprint(client, &mut blueprint, "SQL schema").await?;
        report.ai_model = Some(meta.model);
        report.ai_latency_ms = Some(meta.latency_ms);
    }
    report.inferred_items = count_inferred(&blueprint);
    Ok(AnalysisOutcome { blueprint, report })
}

pub async fn import_prisma_spec(
    client: Option<&FireworksClient>,
    text: &str,
    ai_enrich: bool,
) -> Result<AnalysisOutcome, AiError> {
    let imported = import_prisma(text).map_err(map_import_error)?;
    let mut blueprint = imported.blueprint;
    let mut report = ImportReport {
        kind: "prisma".to_owned(),
        verified_items: imported.verified_items as u32,
        inferred_items: 0,
        unresolved: Vec::new(),
        warnings: imported.warnings,
        ai_model: None,
        ai_latency_ms: None,
    };
    if ai_enrich {
        let client = require_client(client)?;
        let meta = enrich_blueprint(client, &mut blueprint, "Prisma schema").await?;
        report.ai_model = Some(meta.model);
        report.ai_latency_ms = Some(meta.latency_ms);
    }
    report.inferred_items = count_inferred(&blueprint);
    Ok(AnalysisOutcome { blueprint, report })
}

pub async fn import_openapi_spec(
    client: Option<&FireworksClient>,
    text: &str,
    ai_enrich: bool,
) -> Result<AnalysisOutcome, AiError> {
    let imported = import_openapi(text).map_err(map_import_error)?;
    let mut blueprint = imported.blueprint;
    let mut report = ImportReport {
        kind: "openapi".to_owned(),
        verified_items: imported.verified_items as u32,
        inferred_items: 0,
        unresolved: Vec::new(),
        warnings: imported.warnings,
        ai_model: None,
        ai_latency_ms: None,
    };
    if ai_enrich {
        let client = require_client(client)?;
        let meta = enrich_blueprint(client, &mut blueprint, "OpenAPI document").await?;
        report.ai_model = Some(meta.model);
        report.ai_latency_ms = Some(meta.latency_ms);
    }
    report.inferred_items = count_inferred(&blueprint);
    Ok(AnalysisOutcome { blueprint, report })
}

pub async fn analyze_notes(
    client: &FireworksClient,
    notes: &str,
) -> Result<AnalysisOutcome, AiError> {
    if !client.is_configured() {
        return Err(AiError::Disabled);
    }
    if notes.trim().is_empty() {
        return Err(AiError::InvalidInput("product notes are empty".to_owned()));
    }
    let truncated: String = notes.chars().take(MAX_NOTES_CHARS).collect();
    let messages = vec![
        ChatMessage::text("system", BLUEPRINT_SYSTEM_PROMPT),
        ChatMessage::text(
            "user",
            format!(
                "Turn this product spec into an API blueprint with resources, fields, CRUD endpoints, screens, and realistic seed records. Mark everything provenance ai_inferred and seed_source ai_generated.\n\nProduct spec:\n{truncated}"
            ),
        ),
    ];
    let (mut blueprint, meta) =
        request_blueprint_with_retry(client, client.model_text(), &messages).await?;
    blueprint.source = SourceInfo {
        kind: SourceKind::Notes,
        label: "Product notes".to_owned(),
        ai_model: Some(meta.model.clone()),
    };
    force_ai_inferred(&mut blueprint);
    blueprint
        .validate()
        .map_err(|errors| AiError::Validation(errors.0))?;
    let inferred = count_inferred(&blueprint);
    Ok(AnalysisOutcome {
        blueprint,
        report: ImportReport {
            kind: "notes".to_owned(),
            verified_items: 0,
            inferred_items: inferred,
            unresolved: Vec::new(),
            warnings: Vec::new(),
            ai_model: Some(meta.model),
            ai_latency_ms: Some(meta.latency_ms),
        },
    })
}

fn map_import_error(error: ast_engine::importers::ImportError) -> AiError {
    match error {
        ast_engine::importers::ImportError::Validation(errors) => AiError::Validation(errors.0),
        other => AiError::InvalidInput(other.to_string()),
    }
}

fn require_client(client: Option<&FireworksClient>) -> Result<&FireworksClient, AiError> {
    match client {
        Some(client) if client.is_configured() => Ok(client),
        _ => Err(AiError::Disabled),
    }
}

// ---------------------------------------------------------------------------
// AI enrichment of deterministic blueprints
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
struct EnrichmentDraft {
    #[serde(default)]
    resources: Vec<EnrichmentResource>,
    #[serde(default)]
    screens: Vec<EnrichmentScreen>,
}

#[derive(Debug, Deserialize)]
struct EnrichmentResource {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    fields: Vec<EnrichmentField>,
    #[serde(default)]
    seed: Vec<Map<String, Value>>,
}

#[derive(Debug, Deserialize)]
struct EnrichmentField {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    references: Option<FieldRef>,
}

#[derive(Debug, Deserialize)]
struct EnrichmentScreen {
    id: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    endpoint_ids: Vec<String>,
}

/// Adds AI descriptions and realistic seed rows to a deterministic blueprint.
pub async fn enrich_blueprint(
    client: &FireworksClient,
    blueprint: &mut ProjectBlueprint,
    context: &str,
) -> Result<ChatMeta, AiError> {
    let schema = enrichment_schema(false, false);
    let pruned = json!({
        "resources": blueprint
            .resources
            .iter()
            .map(|resource| json!({
                "name": resource.name,
                "label": resource.label,
                "primary_key": resource.primary_key,
                "fields": resource
                    .fields
                    .iter()
                    .map(|field| json!({
                        "name": field.name,
                        "type": field.ty,
                        "required": field.required,
                        "nullable": field.nullable,
                        "unique": field.unique,
                        "enum_values": field.enum_values,
                        "references": field.references,
                    }))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>()
    });
    let messages = vec![
        ChatMessage::text("system", ENRICH_SYSTEM_PROMPT),
        ChatMessage::text(
            "user",
            format!(
                "Context: {context}. Existing blueprint resources:\n{}\n\nReturn descriptions for every resource and field and 6 to 12 realistic seed rows per resource that satisfy all field types, required flags, unique flags, enum values, and foreign keys.",
                serde_json::to_string_pretty(&pruned).unwrap_or_default()
            ),
        ),
    ];
    let mut warnings = Vec::new();
    run_enrichment_loop(
        client,
        blueprint,
        messages,
        schema,
        false,
        false,
        &mut warnings,
    )
    .await
}

/// Completes a deterministic repo blueprint with relations, screens, descriptions, and seed rows.
pub async fn enrich_github_blueprint(
    client: &FireworksClient,
    blueprint: &mut ProjectBlueprint,
    scan: &ScanReport,
    warnings: &mut Vec<String>,
) -> Result<ChatMeta, AiError> {
    let schema = enrichment_schema(true, true);
    let pruned = json!({
        "resources": blueprint
            .resources
            .iter()
            .map(|resource| json!({
                "name": resource.name,
                "primary_key": resource.primary_key,
                "fields": resource
                    .fields
                    .iter()
                    .map(|field| json!({
                        "name": field.name,
                        "type": field.ty,
                        "required": field.required,
                        "nullable": field.nullable,
                        "unique": field.unique,
                        "enum_values": field.enum_values,
                    }))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        "endpoints": blueprint
            .endpoints
            .iter()
            .map(|endpoint| json!({
                "id": endpoint.id,
                "method": endpoint.method,
                "path": endpoint.path,
                "resource": endpoint.resource,
                "action": endpoint.action,
            }))
            .collect::<Vec<_>>(),
        "extracted_types": scan
            .types
            .iter()
            .map(|ty| json!({ "name": ty.name, "file": ty.file }))
            .collect::<Vec<_>>(),
    });
    let messages = vec![
        ChatMessage::text("system", GITHUB_ENRICH_SYSTEM_PROMPT),
        ChatMessage::text(
            "user",
            format!(
                "Existing blueprint extracted from the frontend code:\n{}\n\nReturn field references, screens, descriptions, and realistic seed rows.",
                serde_json::to_string_pretty(&pruned).unwrap_or_default()
            ),
        ),
    ];
    run_enrichment_loop(client, blueprint, messages, schema, true, true, warnings).await
}

#[allow(clippy::too_many_arguments)]
async fn run_enrichment_loop(
    client: &FireworksClient,
    blueprint: &mut ProjectBlueprint,
    messages: Vec<ChatMessage>,
    schema: Value,
    allow_references: bool,
    allow_screens: bool,
    warnings: &mut Vec<String>,
) -> Result<ChatMeta, AiError> {
    let mut conversation = messages;
    let mut last_issues = Vec::new();
    for attempt in 0..2 {
        let chat = client
            .chat_json(
                client.model_text(),
                &conversation,
                "blueprint_enrichment",
                &schema,
            )
            .await?;
        let draft: Result<EnrichmentDraft, serde_json::Error> =
            serde_json::from_value(chat.value.clone());
        let failure = match draft {
            Ok(draft) => {
                let mut candidate = blueprint.clone();
                let mut local_warnings = Vec::new();
                apply_enrichment(
                    &mut candidate,
                    &draft,
                    allow_references,
                    allow_screens,
                    &mut local_warnings,
                );
                match candidate.validate() {
                    Ok(()) => {
                        *blueprint = candidate;
                        warnings.extend(local_warnings);
                        return Ok(ChatMeta::from(&chat));
                    }
                    Err(errors) => {
                        last_issues = errors.0.clone();
                        format_validation_feedback(&errors.0)
                    }
                }
            }
            Err(error) => format!("output did not match the enrichment schema: {error}"),
        };
        if attempt == 1 {
            return Err(if last_issues.is_empty() {
                AiError::InvalidResponse(failure)
            } else {
                AiError::Validation(last_issues)
            });
        }
        conversation.push(ChatMessage::text("assistant", chat.content));
        conversation.push(ChatMessage::text(
            "user",
            format!(
                "The previous JSON failed validation: {failure}. Fix every issue and return the complete corrected JSON only."
            ),
        ));
    }
    Err(AiError::InvalidResponse(
        "model returned no usable enrichment".to_owned(),
    ))
}

fn apply_enrichment(
    blueprint: &mut ProjectBlueprint,
    draft: &EnrichmentDraft,
    allow_references: bool,
    allow_screens: bool,
    warnings: &mut Vec<String>,
) {
    let targets: Vec<(String, String)> = blueprint
        .resources
        .iter()
        .map(|resource| (resource.name.clone(), resource.primary_key.clone()))
        .collect();
    for draft_resource in &draft.resources {
        let Some(resource) = blueprint
            .resources
            .iter_mut()
            .find(|resource| resource.name == draft_resource.name)
        else {
            warnings.push(format!(
                "AI enrichment referenced unknown resource `{}`",
                draft_resource.name
            ));
            continue;
        };
        if let Some(description) = draft_resource
            .description
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            && resource.description.as_deref() != Some(description)
        {
            resource.description = Some(description.to_owned());
            resource.provenance = Provenance::AiInferred;
        }
        for draft_field in &draft_resource.fields {
            let Some(field) = resource
                .fields
                .iter_mut()
                .find(|field| field.name == draft_field.name)
            else {
                warnings.push(format!(
                    "AI enrichment referenced unknown field `{}.{}`",
                    draft_resource.name, draft_field.name
                ));
                continue;
            };
            if let Some(description) = draft_field
                .description
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                && field.description.as_deref() != Some(description)
            {
                field.description = Some(description.to_owned());
                field.provenance = Provenance::AiInferred;
            }
            if allow_references && let Some(reference) = &draft_field.references {
                let valid = reference.resource != draft_resource.name
                    && targets.iter().any(|(name, primary_key)| {
                        *name == reference.resource && *primary_key == reference.field
                    });
                if valid {
                    if field.references.as_ref() != Some(reference) {
                        field.references = Some(reference.clone());
                        field.provenance = Provenance::AiInferred;
                    }
                } else {
                    warnings.push(format!(
                        "AI enrichment proposed an invalid reference on `{}.{}`",
                        draft_resource.name, draft_field.name
                    ));
                }
            }
        }
        if !draft_resource.seed.is_empty() {
            resource.seed = draft_resource.seed.clone();
            resource.seed_source = SeedSource::AiGenerated;
        }
    }
    if allow_screens && !draft.screens.is_empty() {
        let endpoint_ids: std::collections::BTreeSet<String> = blueprint
            .endpoints
            .iter()
            .map(|endpoint| endpoint.id.clone())
            .collect();
        let mut screens: Vec<Screen> = Vec::new();
        for draft_screen in &draft.screens {
            if draft_screen.id.trim().is_empty() || draft_screen.name.trim().is_empty() {
                continue;
            }
            if screens.iter().any(|screen| screen.id == draft_screen.id) {
                continue;
            }
            let valid_ids: Vec<String> = draft_screen
                .endpoint_ids
                .iter()
                .filter(|id| endpoint_ids.contains(*id))
                .cloned()
                .collect();
            if valid_ids.is_empty() {
                warnings.push(format!(
                    "AI enrichment proposed screen `{}` with no known endpoints",
                    draft_screen.id
                ));
                continue;
            }
            screens.push(Screen {
                id: draft_screen.id.clone(),
                name: draft_screen.name.clone(),
                description: draft_screen
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned),
                endpoint_ids: valid_ids,
                provenance: Provenance::AiInferred,
            });
        }
        if !screens.is_empty() {
            blueprint.screens = screens;
        }
    }
}

// ---------------------------------------------------------------------------
// Mode 3: public GitHub repository
// ---------------------------------------------------------------------------

pub async fn analyze_github(
    client: Option<&FireworksClient>,
    url: &str,
    ai_enrich: bool,
    token: Option<&str>,
) -> Result<AnalysisOutcome, AiError> {
    ast_engine::parse_github_url(url).map_err(|error| AiError::InvalidInput(error.to_string()))?;
    let limits = RepoLimits::default();
    let fetched = ast_engine::fetch_repo_files(url, token, &limits)
        .await
        .map_err(|error| match error {
            FetchError::InvalidUrl(_) | FetchError::DisallowedHost(_) => {
                AiError::InvalidInput(error.to_string())
            }
            other => AiError::Fetch(other.to_string()),
        })?;
    let files: Vec<(String, String)> = fetched
        .files
        .iter()
        .map(|file| (file.path.clone(), file.content.clone()))
        .collect();
    let scan = ast_engine::scan_files(&files);
    let mut blueprint = build_blueprint_from_scan(&scan, url)?;
    let mut warnings = Vec::new();
    if files.len() >= limits.max_files {
        warnings.push(format!(
            "only the {} highest-priority source files were scanned",
            limits.max_files
        ));
    }
    if blueprint.resources.is_empty() {
        warnings.push("no TypeScript interfaces or type aliases were found".to_owned());
    }
    let mut report = ImportReport {
        kind: "github_repo".to_owned(),
        verified_items: scan.verified_items() as u32,
        inferred_items: 0,
        unresolved: unresolved_items(&scan),
        warnings,
        ai_model: None,
        ai_latency_ms: None,
    };
    if ai_enrich {
        let client = require_client(client)?;
        let meta =
            enrich_github_blueprint(client, &mut blueprint, &scan, &mut report.warnings).await?;
        blueprint.source.ai_model = Some(meta.model.clone());
        report.ai_model = Some(meta.model);
        report.ai_latency_ms = Some(meta.latency_ms);
    }
    report.inferred_items = count_inferred(&blueprint);
    Ok(AnalysisOutcome { blueprint, report })
}
