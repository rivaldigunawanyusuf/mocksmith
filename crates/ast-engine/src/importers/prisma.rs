//! Prisma schema importer: models, enums, scalar fields, and relations.

use std::collections::BTreeMap;

use core_types::{
    Field, FieldRef, FieldType, IdStrategy, ProjectBlueprint, Provenance, Resource, SeedSource,
    SourceKind,
};
use serde_json::Value as JsonValue;

use super::{
    ImportError, assemble_blueprint, humanize, pluralize, sanitize_resource_name, to_snake_case,
};

#[derive(Debug, Clone)]
pub struct PrismaImport {
    pub blueprint: ProjectBlueprint,
    pub verified_items: usize,
    pub warnings: Vec<String>,
}

#[derive(Default)]
struct ModelDraft {
    name: String,
    fields: Vec<FieldDraft>,
    relations: Vec<RelationDraft>,
}

struct FieldDraft {
    original: String,
    name: String,
    ty: FieldType,
    enum_values: Vec<String>,
    optional: bool,
    is_pk: bool,
    unique: bool,
    default: Option<JsonValue>,
    auto_increment: bool,
    uuid_default: bool,
    read_only: bool,
    references: Option<FieldRef>,
}

struct RelationDraft {
    target_model: String,
    scalar_field: String,
    referenced_field: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Model,
    Enum,
    Ignored,
}

struct Block {
    kind: BlockKind,
    name: String,
}

/// Parses a Prisma schema document into a blueprint.
pub fn import_prisma(text: &str) -> Result<PrismaImport, ImportError> {
    if text.trim().is_empty() {
        return Err(ImportError::Empty("Prisma input is empty".to_owned()));
    }
    let mut enums: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut models: Vec<ModelDraft> = Vec::new();
    let mut warnings = Vec::new();
    let mut block: Option<Block> = None;

    for (index, raw_line) in text.lines().enumerate() {
        let line_number = index as u32 + 1;
        let line = raw_line.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(current) = &block {
            if line.starts_with('}') {
                block = None;
                continue;
            }
            match current.kind {
                BlockKind::Enum => {
                    if let Some(value) = line.split_whitespace().next() {
                        enums
                            .entry(current.name.clone())
                            .or_default()
                            .push(value.to_owned());
                    }
                }
                BlockKind::Model => {
                    if line.starts_with("@@") {
                        continue;
                    }
                    let Some(model) = models.last_mut() else {
                        continue;
                    };
                    parse_model_line(model, line, &enums, &mut warnings);
                }
                BlockKind::Ignored => {}
            }
            continue;
        }
        if !line.ends_with('{') {
            let first = line.split_whitespace().next().unwrap_or("");
            if matches!(first, "model" | "enum") && line.contains('{') {
                return Err(ImportError::parse(
                    "block must be written across multiple lines",
                    Some(line_number),
                ));
            }
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(keyword) = tokens.first() else {
            continue;
        };
        let name = tokens.get(1).copied().unwrap_or("").to_owned();
        match *keyword {
            "model" => {
                if name.is_empty() {
                    return Err(ImportError::parse(
                        "model block has no name",
                        Some(line_number),
                    ));
                }
                models.push(ModelDraft {
                    name,
                    ..ModelDraft::default()
                });
                block = Some(Block {
                    kind: BlockKind::Model,
                    name: String::new(),
                });
            }
            "enum" => {
                if name.is_empty() {
                    return Err(ImportError::parse(
                        "enum block has no name",
                        Some(line_number),
                    ));
                }
                enums.entry(name.clone()).or_default();
                block = Some(Block {
                    kind: BlockKind::Enum,
                    name,
                });
            }
            _ => {
                block = Some(Block {
                    kind: BlockKind::Ignored,
                    name,
                });
            }
        }
    }
    if block.is_some() {
        return Err(ImportError::parse(
            "unclosed block at end of input",
            Some(text.lines().count() as u32),
        ));
    }
    if models.is_empty() {
        return Err(ImportError::Empty("no model blocks found".to_owned()));
    }

    // Resolve relation fields into foreign keys on scalar fields.
    for model in &mut models {
        let relations = std::mem::take(&mut model.relations);
        for relation in relations {
            let target_resource = resource_name(&relation.target_model);
            let Some(field) = model.fields.iter_mut().find(|field| {
                field.original == relation.scalar_field
                    || field.name == to_snake_case(&relation.scalar_field)
            }) else {
                warnings.push(format!(
                    "relation on {}.{} references a missing scalar field",
                    model.name, relation.scalar_field
                ));
                continue;
            };
            field.references = Some(FieldRef {
                resource: target_resource,
                field: to_snake_case(&relation.referenced_field),
            });
        }
    }

    let mut resources = Vec::new();
    for model in &models {
        resources.push(build_resource(model, &enums));
    }
    let (blueprint, verified_items) = assemble_blueprint(
        "Prisma Import",
        Some("API blueprint imported from a Prisma schema.".to_owned()),
        SourceKind::Prisma,
        "Prisma schema",
        resources,
    )?;
    Ok(PrismaImport {
        blueprint,
        verified_items,
        warnings,
    })
}

fn parse_model_line(
    model: &mut ModelDraft,
    line: &str,
    enums: &BTreeMap<String, Vec<String>>,
    warnings: &mut Vec<String>,
) {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 2 {
        return;
    }
    let original = tokens[0].to_owned();
    let raw_type = tokens[1];
    if raw_type.ends_with("[]") {
        return;
    }
    let optional = raw_type.ends_with('?');
    let base_type = raw_type.trim_end_matches('?');
    let attr_text = tokens[2..].join(" ");

    if let Some(enum_values) = enums.get(base_type) {
        model.fields.push(FieldDraft {
            name: to_snake_case(&original),
            original,
            ty: FieldType::Enum,
            enum_values: enum_values.clone(),
            optional,
            is_pk: attr_text.contains("@id"),
            unique: attr_text.contains("@unique"),
            default: enum_default(&attr_text, enum_values),
            auto_increment: false,
            uuid_default: false,
            read_only: attr_text.contains("@id"),
            references: None,
        });
        return;
    }

    let ty = match base_type {
        "Int" | "BigInt" => Some(FieldType::Integer),
        "Float" | "Decimal" => Some(FieldType::Number),
        "String" => Some(FieldType::String),
        "Boolean" => Some(FieldType::Boolean),
        "DateTime" => Some(FieldType::Datetime),
        "Json" => Some(FieldType::Json),
        "Bytes" => Some(FieldType::Json),
        _ => None,
    };
    let Some(mut ty) = ty else {
        // A named type that is not an enum is a relation field.
        if let Some((scalar_field, referenced_field)) = parse_relation(&attr_text) {
            model.relations.push(RelationDraft {
                target_model: base_type.to_owned(),
                scalar_field,
                referenced_field,
            });
        }
        return;
    };

    let mut is_pk = false;
    let mut unique = false;
    let mut default = None;
    let mut auto_increment = false;
    let mut uuid_default = false;
    let mut read_only = false;

    if attr_text.contains("@id") {
        is_pk = true;
        read_only = true;
    }
    if attr_text.contains("@unique") {
        unique = true;
    }
    if let Some(value) = default_argument(&attr_text, "autoincrement()") {
        let _ = value;
        auto_increment = true;
        read_only = true;
    }
    if default_argument(&attr_text, "uuid()").is_some()
        || default_argument(&attr_text, "cuid()").is_some()
    {
        uuid_default = true;
        read_only = true;
    }
    if default_argument(&attr_text, "now()").is_some() {
        read_only = true;
    }
    if let Some(literal) = default_literal(&attr_text) {
        default = literal;
    }
    if attr_text.contains("@db.Uuid") {
        ty = FieldType::Uuid;
    }
    let _ = warnings;

    model.fields.push(FieldDraft {
        name: to_snake_case(&original),
        original,
        ty,
        enum_values: Vec::new(),
        optional,
        is_pk,
        unique,
        default,
        auto_increment,
        uuid_default,
        read_only,
        references: None,
    });
}

fn enum_default(attr_text: &str, enum_values: &[String]) -> Option<JsonValue> {
    let start = attr_text.find("@default(")?;
    let rest = &attr_text[start + "@default(".len()..];
    let end = rest.find(')')?;
    let inner = rest[..end].trim();
    if enum_values.iter().any(|value| value == inner) {
        Some(JsonValue::String(inner.to_owned()))
    } else {
        None
    }
}

fn default_argument(attr_text: &str, needle: &str) -> Option<String> {
    let marker = format!("@default({needle}");
    attr_text
        .find(&marker)
        .map(|index| attr_text[index..].to_owned())
}

fn default_literal(attr_text: &str) -> Option<Option<JsonValue>> {
    let start = attr_text.find("@default(")?;
    let rest = &attr_text[start + "@default(".len()..];
    let end = rest.find(')')?;
    let inner = rest[..end].trim();
    if inner.is_empty()
        || inner.contains("autoincrement")
        || inner.contains("uuid")
        || inner.contains("cuid")
        || inner.contains("now")
        || inner.starts_with("dbgenerated")
        || inner.starts_with("env")
    {
        return Some(None);
    }
    let value = if let Some(text) = inner
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
    {
        Some(JsonValue::String(text.to_owned()))
    } else if inner == "true" {
        Some(JsonValue::Bool(true))
    } else if inner == "false" {
        Some(JsonValue::Bool(false))
    } else if let Ok(number) = inner.parse::<i64>() {
        Some(JsonValue::from(number))
    } else if let Ok(number) = inner.parse::<f64>() {
        Some(JsonValue::from(number))
    } else {
        None
    };
    Some(value)
}

fn parse_relation(attr_text: &str) -> Option<(String, String)> {
    let start = attr_text.find("@relation(")?;
    let rest = &attr_text[start..];
    let fields_start = rest.find("fields:")?;
    let fields_part = &rest[fields_start + "fields:".len()..];
    let fields_end = fields_part.find(']')?;
    let scalar_field = fields_part[..fields_end]
        .trim_start_matches([' ', '['])
        .trim_matches(|c: char| c == ' ' || c == '[' || c == ',')
        .to_owned();
    let references_start = rest.find("references:")?;
    let references_part = &rest[references_start + "references:".len()..];
    let references_end = references_part.find(']')?;
    let referenced_field = references_part[..references_end]
        .trim_start_matches([' ', '['])
        .trim_matches(|c: char| c == ' ' || c == '[' || c == ',')
        .to_owned();
    if scalar_field.is_empty() || referenced_field.is_empty() {
        None
    } else {
        Some((scalar_field, referenced_field))
    }
}

fn resource_name(model_name: &str) -> String {
    let snake = to_snake_case(model_name);
    if snake.ends_with('s') {
        sanitize_resource_name(&snake)
    } else {
        sanitize_resource_name(&pluralize(&snake))
    }
}

fn build_resource(model: &ModelDraft, _enums: &BTreeMap<String, Vec<String>>) -> Resource {
    let name = resource_name(&model.name);
    let mut fields: Vec<Field> = model
        .fields
        .iter()
        .map(|draft| Field {
            name: if draft
                .name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            {
                draft.name.clone()
            } else {
                format!("f_{}", draft.name)
            },
            ty: draft.ty,
            required: !draft.optional
                && !draft.read_only
                && !draft.is_pk
                && draft.default.is_none(),
            nullable: draft.optional,
            read_only: draft.read_only,
            unique: draft.unique || draft.is_pk,
            enum_values: draft.enum_values.clone(),
            min: None,
            max: None,
            max_length: None,
            default: draft.default.clone(),
            references: draft.references.clone(),
            description: Some(format!("Field `{}` on model `{}`", draft.name, model.name)),
            provenance: Provenance::SchemaVerified,
            source_ref: None,
        })
        .collect();
    // Primary key: explicit @id, a field named `id`, or a synthetic key.
    let pk_index = model
        .fields
        .iter()
        .position(|draft| draft.is_pk)
        .or_else(|| model.fields.iter().position(|draft| draft.name == "id"));
    let mut id_strategy = IdStrategy::Increment;
    match pk_index {
        Some(index) => {
            let draft = &model.fields[index];
            let field = &mut fields[index];
            field.read_only = true;
            field.unique = true;
            field.required = true;
            field.nullable = false;
            if (draft.ty == FieldType::Uuid || draft.uuid_default) && !draft.auto_increment {
                field.ty = FieldType::Uuid;
                id_strategy = IdStrategy::Uuid;
            } else {
                field.ty = FieldType::Integer;
                field.enum_values.clear();
                id_strategy = IdStrategy::Increment;
            }
        }
        None => {
            fields.insert(
                0,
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
                    description: Some(format!("Synthetic primary key for `{}`", model.name)),
                    provenance: Provenance::SchemaVerified,
                    source_ref: None,
                },
            );
        }
    }
    let primary_key = match pk_index {
        Some(index) => fields[index].name.clone(),
        None => "id".to_owned(),
    };
    Resource {
        name: sanitize_resource_name(&name),
        label: humanize(&name),
        description: Some(format!("Rows from the `{}` model", model.name)),
        primary_key,
        id_strategy,
        fields,
        seed: Vec::new(),
        seed_source: SeedSource::Deterministic,
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    }
}
