//! Natural language blueprint revisions with a deterministic diff summary.

use std::collections::BTreeMap;

use core_types::{
    Endpoint, Field, ProjectBlueprint, Provenance, Resource, Screen, SeedSource, SourceInfo,
    ValidationIssue,
};
use serde::{Deserialize, Serialize};

use crate::client::{ChatMessage, FireworksClient};
use crate::error::AiError;
use crate::schema::blueprint_draft_schema;

const REVISION_SYSTEM_PROMPT: &str = "You revise API blueprints for Mocksmith. Apply the user's instruction to the current blueprint and return the complete updated blueprint JSON matching the provided schema. Keep everything the instruction does not mention unchanged, including resource names, fields, endpoints, screens, and seed rows. Preserve schema_version 1. Resource names are plural snake_case and field names are snake_case. Every resource needs a primary key field named 'id' with type 'integer' (id_strategy 'increment') or 'uuid' (id_strategy 'uuid'), marked read_only and unique. CRUD endpoints use ids '<resource>.list', '<resource>.get', '<resource>.create', '<resource>.replace', '<resource>.update', '<resource>.delete' with the standard paths. Mark every added or changed resource, field, endpoint, and screen with provenance 'ai_inferred'. When you add or change seed rows, keep them realistic and consistent with field types, enums, and foreign keys, and use example.com or example.org emails and fictional names. Never use lorem ipsum.";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintDiff {
    pub summary: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RevisionOutcome {
    pub blueprint: ProjectBlueprint,
    pub diff: BlueprintDiff,
    pub summary: String,
    pub model: String,
    pub latency_ms: u64,
}

/// Asks the model for an updated blueprint, validates it, and returns the diff.
///
/// On a validation failure the model gets one retry that includes the issue list.
pub async fn revise_blueprint(
    client: &FireworksClient,
    current: &ProjectBlueprint,
    instruction: &str,
) -> Result<RevisionOutcome, AiError> {
    if !client.is_configured() {
        return Err(AiError::Disabled);
    }
    let instruction = instruction.trim();
    if instruction.is_empty() {
        return Err(AiError::InvalidInput(
            "revision instruction must not be empty".to_owned(),
        ));
    }
    let schema = blueprint_draft_schema();
    let mut conversation = vec![
        ChatMessage::text("system", REVISION_SYSTEM_PROMPT),
        ChatMessage::text(
            "user",
            format!(
                "Current blueprint JSON:\n{}\n\nInstruction: {instruction}\n\nReturn the complete updated blueprint JSON only.",
                serde_json::to_string(current).unwrap_or_default()
            ),
        ),
    ];
    let mut last_issues: Vec<ValidationIssue> = Vec::new();
    for attempt in 0..2 {
        let chat = client
            .chat_json(
                client.model_text(),
                &conversation,
                "project_blueprint",
                &schema,
            )
            .await?;
        let parsed: Result<ProjectBlueprint, serde_json::Error> =
            serde_json::from_value(chat.value.clone());
        let failure = match parsed {
            Ok(mut candidate) => {
                candidate.source = SourceInfo {
                    kind: current.source.kind,
                    label: current.source.label.clone(),
                    ai_model: Some(chat.model.clone()),
                };
                mark_changes_ai_inferred(current, &mut candidate);
                match candidate.validate() {
                    Ok(()) => {
                        let diff = diff_blueprints(current, &candidate);
                        let summary = if diff.summary.is_empty() {
                            "AI revision".to_owned()
                        } else {
                            diff.summary.clone()
                        };
                        return Ok(RevisionOutcome {
                            blueprint: candidate,
                            diff,
                            summary,
                            model: chat.model,
                            latency_ms: chat.latency_ms,
                        });
                    }
                    Err(errors) => {
                        last_issues = errors.0.clone();
                        errors
                            .0
                            .iter()
                            .take(20)
                            .map(|issue| {
                                format!("{} ({}): {}", issue.path, issue.code, issue.message)
                            })
                            .collect::<Vec<_>>()
                            .join("; ")
                    }
                }
            }
            Err(error) => format!("output did not match the blueprint schema: {error}"),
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
        "model returned no usable blueprint".to_owned(),
    ))
}

/// Marks added or changed elements as `AiInferred` so the UI can show what the model touched.
pub fn mark_changes_ai_inferred(old: &ProjectBlueprint, new: &mut ProjectBlueprint) {
    let old_resources: BTreeMap<&str, &Resource> = old
        .resources
        .iter()
        .map(|resource| (resource.name.as_str(), resource))
        .collect();
    for resource in &mut new.resources {
        match old_resources.get(resource.name.as_str()) {
            None => {
                resource.provenance = Provenance::AiInferred;
                resource.seed_source = SeedSource::AiGenerated;
                for field in &mut resource.fields {
                    field.provenance = Provenance::AiInferred;
                }
            }
            Some(old_resource) => {
                let old_fields: BTreeMap<&str, &Field> = old_resource
                    .fields
                    .iter()
                    .map(|field| (field.name.as_str(), field))
                    .collect();
                for field in &mut resource.fields {
                    let changed = old_fields
                        .get(field.name.as_str())
                        .is_none_or(|old_field| fields_differ(old_field, field));
                    if changed {
                        field.provenance = Provenance::AiInferred;
                    }
                }
                if resource_meta_differs(old_resource, resource) {
                    resource.provenance = Provenance::AiInferred;
                }
                if old_resource.seed != resource.seed {
                    resource.seed_source = SeedSource::AiGenerated;
                }
            }
        }
    }
    let old_endpoints: BTreeMap<&str, &Endpoint> = old
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.id.as_str(), endpoint))
        .collect();
    for endpoint in &mut new.endpoints {
        let changed = old_endpoints
            .get(endpoint.id.as_str())
            .is_none_or(|old_endpoint| endpoint_differs(old_endpoint, endpoint));
        if changed {
            endpoint.provenance = Provenance::AiInferred;
        }
    }
    let old_screens: BTreeMap<&str, &Screen> = old
        .screens
        .iter()
        .map(|screen| (screen.id.as_str(), screen))
        .collect();
    for screen in &mut new.screens {
        let changed = old_screens
            .get(screen.id.as_str())
            .is_none_or(|old_screen| screen_differs(old_screen, screen));
        if changed {
            screen.provenance = Provenance::AiInferred;
        }
    }
}

/// Deterministic structural diff between two blueprints.
pub fn diff_blueprints(old: &ProjectBlueprint, new: &ProjectBlueprint) -> BlueprintDiff {
    let mut added: Vec<String> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    let mut changed: Vec<String> = Vec::new();

    if old.name != new.name {
        changed.push("blueprint name".to_owned());
    }
    if old.description != new.description {
        changed.push("blueprint description".to_owned());
    }
    if old.auth != new.auth {
        changed.push("auth settings".to_owned());
    }

    let old_resources: BTreeMap<&str, &Resource> = old
        .resources
        .iter()
        .map(|resource| (resource.name.as_str(), resource))
        .collect();
    let new_resources: BTreeMap<&str, &Resource> = new
        .resources
        .iter()
        .map(|resource| (resource.name.as_str(), resource))
        .collect();
    for name in new_resources.keys() {
        if !old_resources.contains_key(name) {
            added.push(format!("resource {name}"));
        }
    }
    for name in old_resources.keys() {
        if !new_resources.contains_key(name) {
            removed.push(format!("resource {name}"));
        }
    }
    for (name, new_resource) in &new_resources {
        let Some(old_resource) = old_resources.get(name) else {
            continue;
        };
        if resource_meta_differs(old_resource, new_resource) {
            changed.push(format!("resource {name}"));
        }
        let old_fields: BTreeMap<&str, &Field> = old_resource
            .fields
            .iter()
            .map(|field| (field.name.as_str(), field))
            .collect();
        let new_fields: BTreeMap<&str, &Field> = new_resource
            .fields
            .iter()
            .map(|field| (field.name.as_str(), field))
            .collect();
        for field_name in new_fields.keys() {
            if !old_fields.contains_key(field_name) {
                added.push(format!("field {name}.{field_name}"));
            }
        }
        for field_name in old_fields.keys() {
            if !new_fields.contains_key(field_name) {
                removed.push(format!("field {name}.{field_name}"));
            }
        }
        for (field_name, new_field) in &new_fields {
            if let Some(old_field) = old_fields.get(field_name)
                && fields_differ(old_field, new_field)
            {
                changed.push(format!("field {name}.{field_name}"));
            }
        }
        if old_resource.seed != new_resource.seed {
            changed.push(format!("seed rows of {name}"));
        }
    }

    let old_endpoints: BTreeMap<&str, &Endpoint> = old
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.id.as_str(), endpoint))
        .collect();
    let new_endpoints: BTreeMap<&str, &Endpoint> = new
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.id.as_str(), endpoint))
        .collect();
    for id in new_endpoints.keys() {
        if !old_endpoints.contains_key(id) {
            added.push(format!("endpoint {id}"));
        }
    }
    for id in old_endpoints.keys() {
        if !new_endpoints.contains_key(id) {
            removed.push(format!("endpoint {id}"));
        }
    }
    for (id, new_endpoint) in &new_endpoints {
        if let Some(old_endpoint) = old_endpoints.get(id)
            && endpoint_differs(old_endpoint, new_endpoint)
        {
            changed.push(format!("endpoint {id}"));
        }
    }

    let old_screens: BTreeMap<&str, &Screen> = old
        .screens
        .iter()
        .map(|screen| (screen.id.as_str(), screen))
        .collect();
    let new_screens: BTreeMap<&str, &Screen> = new
        .screens
        .iter()
        .map(|screen| (screen.id.as_str(), screen))
        .collect();
    for id in new_screens.keys() {
        if !old_screens.contains_key(id) {
            added.push(format!("screen {id}"));
        }
    }
    for id in old_screens.keys() {
        if !new_screens.contains_key(id) {
            removed.push(format!("screen {id}"));
        }
    }
    for (id, new_screen) in &new_screens {
        if let Some(old_screen) = old_screens.get(id)
            && screen_differs(old_screen, new_screen)
        {
            changed.push(format!("screen {id}"));
        }
    }

    let mut parts: Vec<String> = Vec::new();
    parts.extend(added.iter().cloned());
    parts.extend(removed.iter().cloned());
    parts.extend(changed.iter().cloned());
    let summary = if parts.is_empty() {
        String::new()
    } else {
        let shown: Vec<String> = parts.iter().take(6).cloned().collect();
        let mut text = shown.join("; ");
        if parts.len() > 6 {
            text.push_str(&format!(" (+{} more)", parts.len() - 6));
        }
        text
    };

    BlueprintDiff {
        summary,
        added,
        removed,
        changed,
    }
}

fn fields_differ(old: &Field, new: &Field) -> bool {
    old.ty != new.ty
        || old.required != new.required
        || old.nullable != new.nullable
        || old.read_only != new.read_only
        || old.unique != new.unique
        || old.enum_values != new.enum_values
        || old.min != new.min
        || old.max != new.max
        || old.max_length != new.max_length
        || old.default != new.default
        || old.references != new.references
        || old.description != new.description
}

fn resource_meta_differs(old: &Resource, new: &Resource) -> bool {
    old.label != new.label
        || old.description != new.description
        || old.primary_key != new.primary_key
        || old.id_strategy != new.id_strategy
}

fn endpoint_differs(old: &Endpoint, new: &Endpoint) -> bool {
    old.method != new.method
        || old.path != new.path
        || old.resource != new.resource
        || old.action != new.action
        || old.auth_required != new.auth_required
        || old.summary != new.summary
        || old.response_shape != new.response_shape
        || old.custom_response != new.custom_response
}

fn screen_differs(old: &Screen, new: &Screen) -> bool {
    old.name != new.name
        || old.description != new.description
        || old.endpoint_ids != new.endpoint_ids
}
