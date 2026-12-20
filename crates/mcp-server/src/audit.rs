//! Deterministic Agent-Readiness Audit scored from 0 to 100.

use core_types::{Action, FieldType, HttpMethod, ProjectBlueprint, ResponseShape};
use serde::{Deserialize, Serialize};

const MAX_FINDINGS_PER_CHECK: usize = 25;
const ENUM_LIKE_NAMES: [&str; 4] = ["status", "type", "role", "state"];
const UNSAFE_GET_HINTS: [&str; 3] = ["/delete", "/cancel", "/approve"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditFinding {
    pub target: String,
    pub message: String,
    pub fix: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditCheck {
    pub id: String,
    pub weight: u32,
    pub points: f64,
    pub passed: u32,
    pub total: u32,
    pub findings: Vec<AuditFinding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditReport {
    pub score: u32,
    pub checks: Vec<AuditCheck>,
}

/// Scores a blueprint across the ten readiness checks. Pure and deterministic.
pub fn audit_blueprint(blueprint: &ProjectBlueprint) -> AuditReport {
    let checks = vec![
        endpoint_summaries(blueprint),
        field_descriptions(blueprint),
        typed_fields(blueprint),
        write_required_flags(blueprint),
        enums_enumerated(blueprint),
        auth_declared(blueprint),
        list_pagination(blueprint),
        consistent_naming(blueprint),
        examples_present(blueprint),
        safe_methods(blueprint),
    ];
    let total_points: f64 = checks.iter().map(|check| check.points).sum();
    let score = total_points.round().clamp(0.0, 100.0) as u32;
    AuditReport { score, checks }
}

fn finalize(
    id: &str,
    weight: u32,
    passed: u32,
    total: u32,
    mut findings: Vec<AuditFinding>,
) -> AuditCheck {
    let points = if total == 0 {
        f64::from(weight)
    } else {
        f64::from(weight) * f64::from(passed) / f64::from(total)
    };
    findings.truncate(MAX_FINDINGS_PER_CHECK);
    AuditCheck {
        id: id.to_owned(),
        weight,
        points: (points * 100.0).round() / 100.0,
        passed,
        total,
        findings,
    }
}

fn finding(
    target: impl Into<String>,
    message: impl Into<String>,
    fix: impl Into<String>,
) -> AuditFinding {
    AuditFinding {
        target: target.into(),
        message: message.into(),
        fix: fix.into(),
    }
}

fn endpoint_summaries(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    for endpoint in &blueprint.endpoints {
        if endpoint.summary.trim().is_empty() {
            findings.push(finding(
                format!("endpoints.{}", endpoint.id),
                "endpoint has no summary",
                "add a one-line summary describing what the endpoint does",
            ));
        } else {
            passed += 1;
        }
    }
    finalize(
        "endpoint_summaries",
        10,
        passed,
        blueprint.endpoints.len() as u32,
        findings,
    )
}

fn field_descriptions(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    let mut total = 0;
    for resource in &blueprint.resources {
        for field in &resource.fields {
            total += 1;
            let described = field
                .description
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty());
            if described {
                passed += 1;
            } else {
                findings.push(finding(
                    format!("resources.{}.fields.{}", resource.name, field.name),
                    "field has no description",
                    "add a short description so agents know what the field means",
                ));
            }
        }
    }
    finalize("field_descriptions", 10, passed, total, findings)
}

fn typed_fields(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    let mut total = 0;
    for resource in &blueprint.resources {
        for field in &resource.fields {
            total += 1;
            if field.ty == FieldType::Json {
                findings.push(finding(
                    format!("resources.{}.fields.{}", resource.name, field.name),
                    "field is typed json",
                    "replace json with a concrete scalar or enum type when the shape is known",
                ));
            } else {
                passed += 1;
            }
        }
    }
    finalize("typed_fields", 15, passed, total, findings)
}

fn write_required_flags(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    let mut total = 0;
    for endpoint in &blueprint.endpoints {
        if !matches!(
            endpoint.action,
            Action::Create | Action::Replace | Action::Update
        ) {
            continue;
        }
        total += 1;
        let has_required = endpoint
            .resource
            .as_deref()
            .and_then(|name| blueprint.resource(name))
            .is_some_and(|resource| {
                resource
                    .fields
                    .iter()
                    .any(|field| field.required && !field.read_only)
            });
        if has_required {
            passed += 1;
        } else {
            findings.push(finding(
                format!("endpoints.{}", endpoint.id),
                "write endpoint has no required fields",
                "mark at least one writable field as required",
            ));
        }
    }
    finalize("write_required_flags", 10, passed, total, findings)
}

fn enums_enumerated(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    let mut total = 0;
    for resource in &blueprint.resources {
        for field in &resource.fields {
            let lower = field.name.to_ascii_lowercase();
            let enum_like = ENUM_LIKE_NAMES.iter().any(|name| lower == *name);
            let string_like = matches!(field.ty, FieldType::String | FieldType::Text);
            if !(enum_like && string_like) {
                continue;
            }
            total += 1;
            findings.push(finding(
                format!("resources.{}.fields.{}", resource.name, field.name),
                "string field looks like an enum but is free text",
                "change the field type to enum and list the allowed values",
            ));
        }
        for field in &resource.fields {
            let lower = field.name.to_ascii_lowercase();
            let enum_like = ENUM_LIKE_NAMES.iter().any(|name| lower == *name);
            if enum_like && field.ty == FieldType::Enum {
                passed += 1;
                total += 1;
            }
        }
    }
    finalize("enums_enumerated", 10, passed, total, findings)
}

fn auth_declared(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut total = 1;
    let mut passed = 1;
    if blueprint.auth.enabled {
        // Auth is on; protected endpoints are declared per endpoint.
        for endpoint in &blueprint.endpoints {
            if matches!(
                endpoint.action,
                Action::Create | Action::Replace | Action::Update | Action::Delete
            ) && !endpoint.auth_required
            {
                total += 1;
                findings.push(finding(
                    format!("endpoints.{}", endpoint.id),
                    "write endpoint is public while auth is enabled",
                    "set auth_required on write endpoints or state that they are intentionally public",
                ));
            }
        }
        return finalize("auth_declared", 10, passed, total, findings);
    }
    for endpoint in &blueprint.endpoints {
        if matches!(
            endpoint.action,
            Action::Create | Action::Replace | Action::Update | Action::Delete
        ) {
            total += 1;
            if endpoint.auth_required {
                findings.push(finding(
                    format!("endpoints.{}", endpoint.id),
                    "endpoint requires auth but project auth is disabled",
                    "enable project auth or clear auth_required on this endpoint",
                ));
            } else {
                passed += 1;
            }
        }
    }
    finalize("auth_declared", 10, passed, total, findings)
}

fn list_pagination(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    let mut total = 0;
    for endpoint in &blueprint.endpoints {
        if endpoint.action != Action::List {
            continue;
        }
        total += 1;
        match endpoint.response_shape {
            ResponseShape::Envelope | ResponseShape::BareArray => passed += 1,
            ResponseShape::Object => findings.push(finding(
                format!("endpoints.{}", endpoint.id),
                "list endpoint uses the object response shape",
                "use the envelope shape with data and meta, or a bare array",
            )),
        }
    }
    finalize("list_pagination", 10, passed, total, findings)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum NamingStyle {
    Snake,
    Camel,
    Pascal,
    Other,
}

fn naming_style(name: &str) -> NamingStyle {
    let has_upper = name.chars().any(char::is_uppercase);
    let has_lower = name.chars().any(char::is_lowercase);
    let has_underscore = name.contains('_');
    if name.is_empty() {
        return NamingStyle::Other;
    }
    if has_underscore && !has_upper {
        NamingStyle::Snake
    } else if has_underscore {
        NamingStyle::Other
    } else if name.chars().next().is_some_and(char::is_uppercase) && has_lower {
        NamingStyle::Pascal
    } else if has_upper && has_lower {
        NamingStyle::Camel
    } else if has_lower || name.chars().all(|c| c.is_ascii_digit() || c == '_') {
        NamingStyle::Snake
    } else {
        NamingStyle::Other
    }
}

fn consistent_naming(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut counts: std::collections::BTreeMap<&'static str, u32> =
        std::collections::BTreeMap::new();
    let mut styles = Vec::new();
    for resource in &blueprint.resources {
        for field in &resource.fields {
            let style = naming_style(&field.name);
            let label = match style {
                NamingStyle::Snake => "snake_case",
                NamingStyle::Camel => "camelCase",
                NamingStyle::Pascal => "PascalCase",
                NamingStyle::Other => "other",
            };
            *counts.entry(label).or_insert(0) += 1;
            styles.push((
                format!("resources.{}.fields.{}", resource.name, field.name),
                label,
            ));
        }
    }
    let dominant = counts
        .iter()
        .max_by(|left, right| left.1.cmp(right.1).then_with(|| right.0.cmp(left.0)))
        .map(|(label, _)| *label)
        .unwrap_or("snake_case");
    let mut findings = Vec::new();
    let mut passed = 0;
    for (target, label) in &styles {
        if *label == dominant {
            passed += 1;
        } else {
            findings.push(finding(
                target.clone(),
                format!("field uses {label} while most fields use {dominant}"),
                format!("rename the field to {dominant}"),
            ));
        }
    }
    finalize(
        "consistent_naming",
        10,
        passed,
        styles.len() as u32,
        findings,
    )
}

fn examples_present(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    for resource in &blueprint.resources {
        if resource.seed.len() >= 3 {
            passed += 1;
        } else {
            findings.push(finding(
                format!("resources.{}", resource.name),
                format!(
                    "resource has {} seed rows; at least 3 are needed",
                    resource.seed.len()
                ),
                "add at least 3 realistic seed rows",
            ));
        }
    }
    finalize(
        "examples_present",
        10,
        passed,
        blueprint.resources.len() as u32,
        findings,
    )
}

fn safe_methods(blueprint: &ProjectBlueprint) -> AuditCheck {
    let mut findings = Vec::new();
    let mut passed = 0;
    let mut total = 0;
    for endpoint in &blueprint.endpoints {
        if endpoint.method != HttpMethod::Get {
            continue;
        }
        total += 1;
        let lower = endpoint.path.to_ascii_lowercase();
        if UNSAFE_GET_HINTS.iter().any(|hint| lower.contains(hint)) {
            findings.push(finding(
                format!("endpoints.{}", endpoint.id),
                "GET endpoint path implies a state change",
                "use POST, PATCH, or DELETE for state-changing operations",
            ));
        } else {
            passed += 1;
        }
    }
    finalize("safe_methods", 5, passed, total, findings)
}
