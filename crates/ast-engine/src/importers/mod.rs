//! Deterministic schema importers that compile SQL, Prisma, and OpenAPI inputs into blueprints.

pub mod openapi;
pub mod prisma;
pub mod sql;

use core_types::{
    Action, Endpoint, HttpMethod, ProjectBlueprint, Provenance, Resource, ResponseShape, Screen,
    SourceInfo, SourceKind, ValidationErrors,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("input could not be parsed: {message}")]
    Parse { message: String, line: Option<u32> },
    #[error("input contains no importable schema: {0}")]
    Empty(String),
    #[error("unsupported input: {0}")]
    Unsupported(String),
    #[error("blueprint validation failed: {0}")]
    Validation(#[from] ValidationErrors),
}

impl ImportError {
    pub fn parse(message: impl Into<String>, line: Option<u32>) -> Self {
        Self::Parse {
            message: message.into(),
            line,
        }
    }

    pub fn line(&self) -> Option<u32> {
        match self {
            Self::Parse { line, .. } => *line,
            _ => None,
        }
    }
}

pub fn humanize(name: &str) -> String {
    name.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn pluralize(word: &str) -> String {
    if word.ends_with('s') {
        format!("{word}es")
    } else if word.ends_with('y')
        && !word.ends_with("ay")
        && !word.ends_with("ey")
        && !word.ends_with("oy")
        && !word.ends_with("uy")
        && word.len() > 1
    {
        format!("{}ies", &word[..word.len() - 1])
    } else {
        format!("{word}s")
    }
}

/// Converts camelCase or PascalCase identifiers to snake_case.
pub fn to_snake_case(name: &str) -> String {
    let mut out = String::new();
    for (index, ch) in name.chars().enumerate() {
        if ch.is_uppercase() {
            if index > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else if ch == '-' || ch == ' ' || ch == '.' {
            if !out.ends_with('_') {
                out.push('_');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Normalizes an identifier to the resource naming rule `^[a-z][a-z0-9_]{0,47}$`.
pub fn sanitize_resource_name(name: &str) -> String {
    let mut out: String = name
        .to_ascii_lowercase()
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
    if trimmed.is_empty() {
        "items".to_owned()
    } else if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("r_{trimmed}")
    } else {
        trimmed.chars().take(48).collect()
    }
}

pub fn crud_endpoints(resource: &Resource) -> Vec<Endpoint> {
    let name = &resource.name;
    let label = &resource.label;
    let item_path = format!("/{name}/{{{}}}", resource.primary_key);
    let make = |id: String,
                method: HttpMethod,
                path: String,
                action: Action,
                summary: String,
                shape: ResponseShape| Endpoint {
        id,
        method,
        path,
        resource: Some(name.clone()),
        action,
        auth_required: false,
        summary,
        response_shape: shape,
        custom_response: None,
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    };
    vec![
        make(
            format!("{name}.list"),
            HttpMethod::Get,
            format!("/{name}"),
            Action::List,
            format!("List {label}"),
            ResponseShape::Envelope,
        ),
        make(
            format!("{name}.get"),
            HttpMethod::Get,
            item_path.clone(),
            Action::Get,
            format!("Get one record from {label}"),
            ResponseShape::Object,
        ),
        make(
            format!("{name}.create"),
            HttpMethod::Post,
            format!("/{name}"),
            Action::Create,
            format!("Create a record in {label}"),
            ResponseShape::Object,
        ),
        make(
            format!("{name}.replace"),
            HttpMethod::Put,
            item_path.clone(),
            Action::Replace,
            format!("Replace a record in {label}"),
            ResponseShape::Object,
        ),
        make(
            format!("{name}.update"),
            HttpMethod::Patch,
            item_path.clone(),
            Action::Update,
            format!("Update a record in {label}"),
            ResponseShape::Object,
        ),
        make(
            format!("{name}.delete"),
            HttpMethod::Delete,
            item_path,
            Action::Delete,
            format!("Delete a record from {label}"),
            ResponseShape::Object,
        ),
    ]
}

pub fn default_screens(resources: &[Resource], provenance: Provenance) -> Vec<Screen> {
    resources
        .iter()
        .map(|resource| Screen {
            id: format!("{}-screen", resource.name),
            name: resource.label.clone(),
            description: Some(format!("Manage {}", resource.label.to_ascii_lowercase())),
            endpoint_ids: vec![
                format!("{}.list", resource.name),
                format!("{}.get", resource.name),
                format!("{}.create", resource.name),
                format!("{}.update", resource.name),
                format!("{}.delete", resource.name),
            ],
            provenance,
        })
        .collect()
}

/// Assembles endpoints and screens, validates the blueprint, and counts verified items.
pub fn assemble_blueprint(
    name: &str,
    description: Option<String>,
    source_kind: SourceKind,
    source_label: &str,
    resources: Vec<Resource>,
) -> Result<(ProjectBlueprint, usize), ImportError> {
    assemble_blueprint_with_auth(
        name,
        description,
        source_kind,
        source_label,
        resources,
        false,
    )
}

pub fn assemble_blueprint_with_auth(
    name: &str,
    description: Option<String>,
    source_kind: SourceKind,
    source_label: &str,
    resources: Vec<Resource>,
    auth_enabled: bool,
) -> Result<(ProjectBlueprint, usize), ImportError> {
    if resources.is_empty() {
        return Err(ImportError::Empty(
            "no tables, models, or schemas found".to_owned(),
        ));
    }
    let endpoints: Vec<Endpoint> = resources.iter().flat_map(crud_endpoints).collect();
    let screens = default_screens(&resources, Provenance::SchemaVerified);
    let verified_items = resources.len()
        + resources
            .iter()
            .map(|resource| resource.fields.len())
            .sum::<usize>()
        + endpoints.len()
        + screens.len();
    let blueprint = ProjectBlueprint {
        schema_version: core_types::SCHEMA_VERSION,
        name: name.chars().take(80).collect(),
        description: description.map(|text| text.chars().take(500).collect()),
        source: SourceInfo {
            kind: source_kind,
            label: source_label.to_owned(),
            ai_model: None,
        },
        auth: core_types::AuthConfig {
            enabled: auth_enabled,
            token_ttl_secs: core_types::DEFAULT_TOKEN_TTL_SECS,
        },
        resources,
        endpoints,
        screens,
    };
    blueprint.validate()?;
    Ok((blueprint, verified_items))
}
