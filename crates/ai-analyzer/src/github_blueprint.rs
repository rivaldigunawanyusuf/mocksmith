//! Deterministic blueprint assembly from a frontend scan report.

use std::collections::BTreeSet;

use ast_engine::importers::humanize;
use ast_engine::{ScanReport, UnresolvedCall};
use core_types::{
    Action, AuthConfig, Endpoint, Field, FieldType, HttpMethod, IdStrategy, ProjectBlueprint,
    Provenance, Resource, ResponseShape, Screen, SeedSource, SourceInfo, SourceKind, SourceRef,
};

use crate::error::AiError;
use crate::modes::UnresolvedItem;

/// Turns extracted frontend types and HTTP calls into a validated blueprint.
///
/// Endpoints and fields keep `SchemaVerified` provenance because they come from a
/// deterministic parse of the source. Seed rows are left empty for optional AI enrichment.
pub fn build_blueprint_from_scan(
    scan: &ScanReport,
    repo_url: &str,
) -> Result<ProjectBlueprint, AiError> {
    let repo_name = ast_engine::parse_github_url(repo_url)
        .map(|parsed| parsed.repo)
        .unwrap_or_else(|_| "Frontend".to_owned());

    let mut resources: Vec<Resource> = Vec::new();
    for extracted in &scan.types {
        let resource_name = resource_name_from_type(&extracted.name);
        if resources
            .iter()
            .any(|resource| resource.name == resource_name)
        {
            continue;
        }
        let type_ref = Some(SourceRef {
            file: Some(extracted.file.clone()),
            line: Some(extracted.line),
            note: None,
        });
        let mut fields: Vec<Field> = extracted
            .fields
            .iter()
            .map(|field| Field {
                name: sanitize_field_name(&field.name),
                ty: field.ty,
                required: !field.optional && !field.nullable,
                nullable: field.nullable,
                read_only: false,
                unique: false,
                enum_values: field.enum_values.clone(),
                min: None,
                max: None,
                max_length: None,
                default: None,
                references: None,
                description: Some(format!(
                    "Field `{}` on the `{}` type",
                    field.name, extracted.name
                )),
                provenance: Provenance::SchemaVerified,
                source_ref: type_ref.clone(),
            })
            .collect();
        let pk_index = fields.iter().position(|field| field.name == "id");
        let id_strategy = match pk_index {
            Some(index) => {
                let field = &mut fields[index];
                field.read_only = true;
                field.unique = true;
                field.required = true;
                field.nullable = false;
                if field.ty == FieldType::Uuid || field.ty == FieldType::String {
                    field.ty = FieldType::Uuid;
                    IdStrategy::Uuid
                } else {
                    field.ty = FieldType::Integer;
                    field.enum_values.clear();
                    IdStrategy::Increment
                }
            }
            None => {
                fields.insert(0, synthetic_id());
                IdStrategy::Increment
            }
        };
        let primary_key = fields[pk_index.unwrap_or(0).min(fields.len() - 1)]
            .name
            .clone();
        fields.truncate(core_types::MAX_FIELDS_PER_RESOURCE);
        resources.push(Resource {
            name: resource_name.clone(),
            label: humanize(&resource_name),
            description: Some(format!(
                "Type `{}` extracted from `{}`",
                extracted.name, extracted.file
            )),
            primary_key,
            id_strategy,
            fields,
            seed: Vec::new(),
            seed_source: SeedSource::Deterministic,
            provenance: Provenance::SchemaVerified,
            source_ref: type_ref,
        });
    }

    // Repos without typed models still get resources, derived from their request paths.
    if resources.is_empty() {
        resources = resources_from_paths(scan);
    }

    let mut endpoints: Vec<Endpoint> = Vec::new();
    let mut routes: BTreeSet<(HttpMethod, String)> = BTreeSet::new();
    for extracted in &scan.endpoints {
        let normalized = strip_api_prefix(&extracted.path);
        let segments: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
        let source_ref = Some(SourceRef {
            file: Some(extracted.file.clone()),
            line: Some(extracted.line),
            note: None,
        });
        let matched = segments
            .first()
            .and_then(|first| resources.iter().find(|resource| resource.name == *first));
        if let Some(resource) = matched {
            let rest = &segments[1..];
            let action = match (extracted.method, rest.len()) {
                (HttpMethod::Get, 0) => Some(Action::List),
                (HttpMethod::Post, 0) => Some(Action::Create),
                (HttpMethod::Get, 1) if rest[0].starts_with('{') => Some(Action::Get),
                (HttpMethod::Put, 1) if rest[0].starts_with('{') => Some(Action::Replace),
                (HttpMethod::Patch, 1) if rest[0].starts_with('{') => Some(Action::Update),
                (HttpMethod::Delete, 1) if rest[0].starts_with('{') => Some(Action::Delete),
                _ => None,
            };
            if let Some(action) = action {
                let path = match action {
                    Action::List | Action::Create => format!("/{}", resource.name),
                    _ => format!("/{}/{{{}}}", resource.name, resource.primary_key),
                };
                if !routes.insert((extracted.method, path.clone())) {
                    continue;
                }
                endpoints.push(Endpoint {
                    id: format!("{}.{}", resource.name, action.as_str()),
                    method: extracted.method,
                    path,
                    resource: Some(resource.name.clone()),
                    action,
                    auth_required: false,
                    summary: default_summary(action, &resource.label),
                    response_shape: if action == Action::List {
                        ResponseShape::Envelope
                    } else {
                        ResponseShape::Object
                    },
                    custom_response: None,
                    provenance: Provenance::SchemaVerified,
                    source_ref,
                });
                continue;
            }
        }
        let path = if normalized.starts_with('/') {
            normalized.clone()
        } else {
            format!("/{normalized}")
        };
        if !routes.insert((extracted.method, path.clone())) {
            continue;
        }
        let slug = custom_slug(extracted.method, &path);
        endpoints.push(Endpoint {
            id: format!("custom.{slug}"),
            method: extracted.method,
            path,
            resource: None,
            action: Action::Custom,
            auth_required: false,
            summary: format!("{} {}", extracted.method, extracted.path),
            response_shape: ResponseShape::Object,
            custom_response: None,
            provenance: Provenance::SchemaVerified,
            source_ref,
        });
    }

    if resources.is_empty() && endpoints.is_empty() {
        return Err(AiError::InvalidInput(
            "no endpoints or types were found in the repository sources".to_owned(),
        ));
    }
    if resources.is_empty() {
        return Err(AiError::InvalidInput(
            "no data types or resource paths were found in the repository sources".to_owned(),
        ));
    }

    // Large repos keep the resources their endpoints use first, then stay within blueprint limits.
    if resources.len() > core_types::MAX_RESOURCES {
        let used: BTreeSet<String> = endpoints
            .iter()
            .filter_map(|endpoint| endpoint.resource.clone())
            .collect();
        resources.sort_by_key(|resource| !used.contains(&resource.name));
        resources.truncate(core_types::MAX_RESOURCES);
    }
    endpoints.truncate(core_types::MAX_ENDPOINTS);

    let screens: Vec<Screen> = resources
        .iter()
        .filter_map(|resource| {
            let endpoint_ids: Vec<String> = endpoints
                .iter()
                .filter(|endpoint| endpoint.resource.as_deref() == Some(resource.name.as_str()))
                .map(|endpoint| endpoint.id.clone())
                .collect();
            if endpoint_ids.is_empty() {
                return None;
            }
            Some(Screen {
                id: format!("{}-screen", resource.name),
                name: resource.label.clone(),
                description: Some(format!("Manage {}", resource.label.to_ascii_lowercase())),
                endpoint_ids,
                provenance: Provenance::SchemaVerified,
            })
        })
        .take(core_types::MAX_SCREENS)
        .collect();

    let blueprint = ProjectBlueprint {
        schema_version: core_types::SCHEMA_VERSION,
        name: format!("{repo_name} API").chars().take(80).collect(),
        description: Some(
            format!("API blueprint extracted from the frontend source at {repo_url}")
                .chars()
                .take(500)
                .collect(),
        ),
        source: SourceInfo {
            kind: SourceKind::GithubRepo,
            label: "GitHub repository".to_owned(),
            ai_model: None,
        },
        auth: AuthConfig::default(),
        resources,
        endpoints,
        screens,
    };
    blueprint
        .validate()
        .map_err(|errors| AiError::Validation(errors.0))?;
    Ok(blueprint)
}

pub fn unresolved_items(scan: &ScanReport) -> Vec<UnresolvedItem> {
    scan.unresolved
        .iter()
        .map(|call: &UnresolvedCall| UnresolvedItem {
            file: Some(call.file.clone()),
            line: Some(call.line),
            reason: call.reason.clone(),
        })
        .collect()
}

/// One resource per distinct leading path segment, holding only a synthetic id field.
fn resources_from_paths(scan: &ScanReport) -> Vec<Resource> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    for extracted in &scan.endpoints {
        let normalized = strip_api_prefix(&extracted.path);
        let Some(first) = normalized.split('/').find(|segment| !segment.is_empty()) else {
            continue;
        };
        if first.starts_with('{') || first.contains('.') {
            continue;
        }
        let name = ast_engine::importers::sanitize_resource_name(first);
        if !name.is_empty() {
            names.insert(name);
        }
    }
    names
        .into_iter()
        .take(core_types::MAX_RESOURCES)
        .map(|name| Resource {
            label: humanize(&name),
            description: Some(format!("Resource inferred from `/{name}` request paths")),
            primary_key: "id".to_owned(),
            id_strategy: IdStrategy::Increment,
            fields: vec![synthetic_id()],
            seed: Vec::new(),
            seed_source: SeedSource::Deterministic,
            provenance: Provenance::SchemaVerified,
            source_ref: None,
            name,
        })
        .collect()
}

fn synthetic_id() -> Field {
    Field {
        name: "id".to_owned(),
        ty: FieldType::Integer,
        required: true,
        nullable: false,
        read_only: true,
        unique: true,
        enum_values: Vec::new(),
        min: None,
        max: None,
        max_length: None,
        default: None,
        references: None,
        description: Some(
            "Synthetic primary key for records extracted from the frontend".to_owned(),
        ),
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    }
}

fn strip_api_prefix(path: &str) -> String {
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let mut start = 0;
    while start < segments.len() && matches!(segments[start], "api" | "v1" | "v2" | "v3" | "v4") {
        start += 1;
    }
    if start >= segments.len() {
        "/".to_owned()
    } else {
        format!("/{}", segments[start..].join("/"))
    }
}

fn resource_name_from_type(type_name: &str) -> String {
    let snake = ast_engine::importers::to_snake_case(type_name);
    let plural = if snake.ends_with('s') {
        snake
    } else {
        ast_engine::importers::pluralize(&snake)
    };
    ast_engine::importers::sanitize_resource_name(&plural)
}

fn sanitize_field_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
    {
        cleaned
    } else {
        format!("f_{cleaned}")
    }
}

fn default_summary(action: Action, label: &str) -> String {
    match action {
        Action::List => format!("List {label}"),
        Action::Get => format!("Get one record from {label}"),
        Action::Create => format!("Create a record in {label}"),
        Action::Replace => format!("Replace a record in {label}"),
        Action::Update => format!("Update a record in {label}"),
        Action::Delete => format!("Delete a record from {label}"),
        Action::Custom => format!("Custom endpoint on {label}"),
    }
}

fn custom_slug(method: HttpMethod, path: &str) -> String {
    let raw = format!("{}_{}", method.as_str().to_ascii_lowercase(), path);
    let mut out: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
                ch
            } else {
                '_'
            }
        })
        .collect();
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let trimmed = out.trim_matches('_').to_owned();
    let bounded: String = trimmed.chars().take(40).collect();
    if bounded.is_empty() || bounded.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("op_{bounded}")
    } else {
        bounded
    }
}
