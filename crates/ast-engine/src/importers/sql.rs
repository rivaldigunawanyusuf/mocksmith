//! PostgreSQL DDL importer built on `sqlparser`.

use std::collections::BTreeMap;

use core_types::{
    Field, FieldRef, FieldType, IdStrategy, ProjectBlueprint, Provenance, Resource, SeedSource,
    SourceKind,
};
use serde_json::Value as JsonValue;
use sqlparser::ast::{
    ColumnDef, ColumnOption, CreateTable, DataType, Expr, ObjectName, Statement, TableConstraint,
    UserDefinedTypeRepresentation,
};
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

use super::{ImportError, assemble_blueprint, humanize, sanitize_resource_name};

#[derive(Debug, Clone)]
pub struct SqlImport {
    pub blueprint: ProjectBlueprint,
    pub verified_items: usize,
    pub warnings: Vec<String>,
}

struct ColumnDraft {
    name: String,
    ty: FieldType,
    enum_values: Vec<String>,
    not_null: bool,
    is_pk: bool,
    unique: bool,
    read_only: bool,
    increment: bool,
    uuid_default: bool,
    max_length: Option<u32>,
    default: Option<JsonValue>,
    references: Option<FieldRef>,
}

/// Parses `CREATE TABLE` and `CREATE TYPE ... AS ENUM` statements into a blueprint.
pub fn import_sql(text: &str) -> Result<SqlImport, ImportError> {
    if text.trim().is_empty() {
        return Err(ImportError::Empty("SQL input is empty".to_owned()));
    }
    let dialect = PostgreSqlDialect {};
    let statements = Parser::parse_sql(&dialect, text)
        .map_err(|error| ImportError::parse(error.to_string(), error_line(&error.to_string())))?;

    let mut enum_types: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for statement in &statements {
        if let Statement::CreateType {
            name,
            representation: Some(UserDefinedTypeRepresentation::Enum { labels }),
        } = statement
        {
            enum_types.insert(
                object_name(name),
                labels.iter().map(|label| label.value.clone()).collect(),
            );
        }
    }

    let mut resources = Vec::new();
    let mut warnings = Vec::new();
    for statement in &statements {
        if let Statement::CreateTable(create) = statement {
            let table = object_name(&create.name);
            if table.starts_with('_')
                || table.starts_with("sqlx")
                || table == "migrations"
                || table == "schema_migrations"
            {
                warnings.push(format!("skipped internal table `{table}`"));
                continue;
            }
            match build_resource(create, &table, &enum_types) {
                Some(resource) => resources.push(resource),
                None => warnings.push(format!("skipped table `{table}`")),
            }
        }
    }
    if resources.is_empty() {
        return Err(ImportError::Empty(
            "no CREATE TABLE statements found".to_owned(),
        ));
    }
    let (blueprint, verified_items) = assemble_blueprint(
        "SQL Import",
        Some("API blueprint imported from a PostgreSQL schema.".to_owned()),
        SourceKind::Sql,
        "SQL schema",
        resources,
    )?;
    Ok(SqlImport {
        blueprint,
        verified_items,
        warnings,
    })
}

fn error_line(message: &str) -> Option<u32> {
    let index = message.find("Line: ")?;
    message[index + 6..]
        .split(',')
        .next()?
        .trim()
        .parse::<u32>()
        .ok()
}

fn object_name(name: &ObjectName) -> String {
    let text = name.to_string();
    text.rsplit('.')
        .next()
        .unwrap_or(&text)
        .trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']')
        .to_ascii_lowercase()
}

fn build_resource(
    create: &CreateTable,
    table: &str,
    enum_types: &BTreeMap<String, Vec<String>>,
) -> Option<Resource> {
    if create.columns.is_empty() {
        return None;
    }
    let mut drafts: Vec<ColumnDraft> = Vec::new();
    for column in &create.columns {
        drafts.push(column_draft(column, enum_types));
    }

    for constraint in &create.constraints {
        match constraint {
            TableConstraint::PrimaryKey(primary) => {
                if let Some(name) = primary
                    .columns
                    .iter()
                    .filter_map(|column| index_column_name(&column.to_string()))
                    .next()
                    && let Some(draft) = drafts.iter_mut().find(|draft| draft.name == name)
                {
                    draft.is_pk = true;
                    draft.not_null = true;
                    draft.unique = true;
                    draft.read_only = true;
                }
            }
            TableConstraint::Unique(unique) => {
                for column in &unique.columns {
                    if let Some(name) = index_column_name(&column.to_string())
                        && let Some(draft) = drafts.iter_mut().find(|draft| draft.name == name)
                    {
                        draft.unique = true;
                    }
                }
            }
            TableConstraint::ForeignKey(foreign) => {
                if let Some(name) = foreign
                    .columns
                    .first()
                    .map(|ident| ident.value.to_ascii_lowercase())
                    && let Some(draft) = drafts.iter_mut().find(|draft| draft.name == name)
                {
                    draft.references = Some(FieldRef {
                        resource: sanitize_resource_name(&object_name(&foreign.foreign_table)),
                        field: foreign
                            .referred_columns
                            .first()
                            .map(|ident| ident.value.to_ascii_lowercase())
                            .unwrap_or_else(|| "id".to_owned()),
                    });
                }
            }
            TableConstraint::Check(check) => {
                if let Some((column, values)) = parse_in_check(&check.expr.to_string())
                    && let Some(draft) = drafts.iter_mut().find(|draft| draft.name == column)
                {
                    draft.ty = FieldType::Enum;
                    draft.enum_values = values;
                }
            }
            _ => {}
        }
    }

    // Resolve the primary key: an explicit key, a column named `id`, or a synthetic key.
    let primary_index = drafts
        .iter()
        .position(|draft| draft.is_pk)
        .or_else(|| drafts.iter().position(|draft| draft.name == "id"));
    let id_strategy = match primary_index {
        Some(index) => {
            let draft = &mut drafts[index];
            draft.is_pk = true;
            draft.not_null = true;
            draft.unique = true;
            draft.read_only = true;
            if draft.ty == FieldType::Uuid || draft.uuid_default {
                draft.ty = FieldType::Uuid;
                IdStrategy::Uuid
            } else {
                draft.ty = FieldType::Integer;
                draft.enum_values.clear();
                IdStrategy::Increment
            }
        }
        None => {
            drafts.insert(
                0,
                ColumnDraft {
                    name: "id".to_owned(),
                    ty: FieldType::Integer,
                    enum_values: Vec::new(),
                    not_null: true,
                    is_pk: true,
                    unique: true,
                    read_only: true,
                    increment: true,
                    uuid_default: false,
                    max_length: None,
                    default: None,
                    references: None,
                },
            );
            IdStrategy::Increment
        }
    };

    let primary_key = drafts[primary_index.unwrap_or(0).min(drafts.len() - 1)]
        .name
        .clone();
    let mut fields: Vec<Field> = Vec::with_capacity(drafts.len());
    for draft in &drafts {
        let field_name = if draft
            .name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        {
            draft.name.clone()
        } else {
            format!("f_{}", draft.name)
        };
        let mut description = format!("Column `{}` on `{}`", draft.name, table);
        if draft.references.is_some() {
            description.push_str(", references the parent record");
        }
        fields.push(Field {
            name: field_name,
            ty: draft.ty,
            required: draft.is_pk
                || (draft.not_null && draft.default.is_none() && !draft.read_only),
            nullable: !draft.not_null && !draft.is_pk,
            read_only: draft.is_pk || draft.read_only,
            unique: draft.unique || draft.is_pk,
            enum_values: if draft.ty == FieldType::Enum {
                draft.enum_values.clone()
            } else {
                Vec::new()
            },
            min: None,
            max: None,
            max_length: draft.max_length,
            default: draft.default.clone(),
            references: draft.references.clone(),
            description: Some(description),
            provenance: Provenance::SchemaVerified,
            source_ref: None,
        });
    }
    let _ = (
        drafts.iter().any(|draft| draft.increment),
        drafts.iter().any(|draft| draft.uuid_default),
    );

    Some(Resource {
        name: sanitize_resource_name(table),
        label: humanize(table),
        description: Some(format!("Rows from the `{table}` table")),
        primary_key,
        id_strategy,
        fields,
        seed: Vec::new(),
        seed_source: SeedSource::Deterministic,
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    })
}

fn column_draft(column: &ColumnDef, enum_types: &BTreeMap<String, Vec<String>>) -> ColumnDraft {
    let name = column.name.value.to_ascii_lowercase();
    let (ty, enum_values, max_length) = map_sql_type(&column.data_type, enum_types);
    let mut draft = ColumnDraft {
        name: name.clone(),
        ty,
        enum_values,
        not_null: false,
        is_pk: false,
        unique: false,
        read_only: false,
        increment: false,
        uuid_default: false,
        max_length,
        default: None,
        references: None,
    };
    for option in &column.options {
        match &option.option {
            ColumnOption::NotNull => draft.not_null = true,
            ColumnOption::Null => draft.not_null = false,
            ColumnOption::PrimaryKey(_) => {
                draft.is_pk = true;
                draft.not_null = true;
                draft.unique = true;
                draft.read_only = true;
            }
            ColumnOption::Unique(_) => draft.unique = true,
            ColumnOption::Default(expr) => {
                let text = expr.to_string().to_ascii_lowercase();
                if text.contains("now()") || text.contains("current_timestamp") {
                    draft.read_only = true;
                } else if text.contains("gen_random_uuid") || text.contains("uuid_generate") {
                    draft.uuid_default = true;
                    draft.read_only = true;
                } else if text.contains("nextval") {
                    draft.increment = true;
                    draft.read_only = true;
                } else {
                    draft.default = expr_to_json(expr);
                }
            }
            ColumnOption::ForeignKey(foreign) => {
                draft.references = Some(FieldRef {
                    resource: sanitize_resource_name(&object_name(&foreign.foreign_table)),
                    field: foreign
                        .referred_columns
                        .first()
                        .map(|ident| ident.value.to_ascii_lowercase())
                        .unwrap_or_else(|| "id".to_owned()),
                });
            }
            ColumnOption::Check(check) => {
                if let Some((column_name, values)) = parse_in_check(&check.expr.to_string())
                    && column_name == name
                {
                    draft.ty = FieldType::Enum;
                    draft.enum_values = values;
                }
            }
            ColumnOption::Generated { .. } => {
                draft.read_only = true;
            }
            ColumnOption::DialectSpecific(_) => {
                draft.increment = true;
                draft.read_only = true;
            }
            _ => {}
        }
    }
    draft
}

fn index_column_name(text: &str) -> Option<String> {
    text.split_whitespace()
        .next()
        .map(|name| {
            name.trim_matches(|c| c == '"' || c == '`' || c == '(' || c == ')' || c == ',')
                .to_ascii_lowercase()
        })
        .filter(|name| !name.is_empty())
}

fn map_sql_type(
    data_type: &DataType,
    enum_types: &BTreeMap<String, Vec<String>>,
) -> (FieldType, Vec<String>, Option<u32>) {
    let varchar_length = |length: &Option<sqlparser::ast::CharacterLength>| match length {
        Some(sqlparser::ast::CharacterLength::IntegerLength { length, .. }) => Some(*length as u32),
        _ => None,
    };
    match data_type {
        DataType::Int(_)
        | DataType::Integer(_)
        | DataType::SmallInt(_)
        | DataType::BigInt(_)
        | DataType::TinyInt(_)
        | DataType::Int2(_)
        | DataType::Int4(_)
        | DataType::Int8(_)
        | DataType::MediumInt(_)
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::Int128
        | DataType::Int256
        | DataType::SmallIntUnsigned(_)
        | DataType::IntUnsigned(_)
        | DataType::IntegerUnsigned(_)
        | DataType::BigIntUnsigned(_)
        | DataType::TinyIntUnsigned(_)
        | DataType::Int2Unsigned(_)
        | DataType::Int4Unsigned(_)
        | DataType::Int8Unsigned(_)
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64 => (FieldType::Integer, Vec::new(), None),
        DataType::Numeric(_)
        | DataType::Decimal(_)
        | DataType::Dec(_)
        | DataType::BigNumeric(_)
        | DataType::BigDecimal(_)
        | DataType::Float(_)
        | DataType::Float4
        | DataType::Float8
        | DataType::Float32
        | DataType::Float64
        | DataType::Real
        | DataType::Double(_)
        | DataType::DoublePrecision => (FieldType::Number, Vec::new(), None),
        DataType::Varchar(length)
        | DataType::Char(length)
        | DataType::Character(length)
        | DataType::CharacterVarying(length)
        | DataType::CharVarying(length)
        | DataType::Nvarchar(length) => (FieldType::String, Vec::new(), varchar_length(length)),
        DataType::Text => (FieldType::Text, Vec::new(), None),
        DataType::Bool | DataType::Boolean => (FieldType::Boolean, Vec::new(), None),
        DataType::Date | DataType::Date32 => (FieldType::Date, Vec::new(), None),
        DataType::Datetime(_) | DataType::Datetime64(..) | DataType::Timestamp(..) => {
            (FieldType::Datetime, Vec::new(), None)
        }
        DataType::Uuid => (FieldType::Uuid, Vec::new(), None),
        DataType::JSON | DataType::JSONB => (FieldType::Json, Vec::new(), None),
        DataType::Custom(name, _) => {
            let raw = name.to_string().to_ascii_lowercase();
            let last = raw.rsplit('.').next().unwrap_or(&raw).to_owned();
            if let Some(values) = enum_types.get(&last) {
                return (FieldType::Enum, values.clone(), None);
            }
            match last.as_str() {
                "serial" | "smallserial" | "bigserial" | "int" | "integer" | "int4" | "int8" => {
                    (FieldType::Integer, Vec::new(), None)
                }
                "numeric" | "decimal" | "money" => (FieldType::Number, Vec::new(), None),
                "citext" | "varchar" | "character varying" | "bpchar" => {
                    (FieldType::String, Vec::new(), None)
                }
                "text" => (FieldType::Text, Vec::new(), None),
                "bool" | "boolean" => (FieldType::Boolean, Vec::new(), None),
                "json" | "jsonb" => (FieldType::Json, Vec::new(), None),
                "timestamptz"
                | "timestamp"
                | "timestamp with time zone"
                | "timestamp without time zone" => (FieldType::Datetime, Vec::new(), None),
                "uuid" => (FieldType::Uuid, Vec::new(), None),
                "date" => (FieldType::Date, Vec::new(), None),
                _ => (FieldType::String, Vec::new(), None),
            }
        }
        _ => (FieldType::Json, Vec::new(), None),
    }
}

fn expr_to_json(expr: &Expr) -> Option<JsonValue> {
    match expr {
        Expr::Value(value) => match &value.value {
            sqlparser::ast::Value::Number(text, _) => text
                .parse::<i64>()
                .map(JsonValue::from)
                .or_else(|_| text.parse::<f64>().map(JsonValue::from))
                .ok(),
            sqlparser::ast::Value::SingleQuotedString(text) => {
                Some(JsonValue::String(text.clone()))
            }
            sqlparser::ast::Value::Boolean(flag) => Some(JsonValue::Bool(*flag)),
            _ => None,
        },
        Expr::UnaryOp {
            op: sqlparser::ast::UnaryOperator::Minus,
            expr,
        } => match expr_to_json(expr) {
            Some(JsonValue::Number(number)) => number.as_f64().map(|value| JsonValue::from(-value)),
            _ => None,
        },
        _ => None,
    }
}

/// Extracts `(column, values)` from a CHECK expression such as `status IN ('a', 'b')`.
fn parse_in_check(expression: &str) -> Option<(String, Vec<String>)> {
    let upper = expression.to_ascii_uppercase();
    let index = upper.find(" IN (")?;
    let column = expression[..index]
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()?
        .trim_matches(|c| c == '"' || c == '`' || c == ')' || c == '(')
        .to_ascii_lowercase();
    if column.is_empty() {
        return None;
    }
    let after = &expression[index + 5..];
    let end = after.find(')').unwrap_or(after.len());
    let inside = &after[..end];
    let mut values = Vec::new();
    let mut chars = inside.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\'' {
            let mut value = String::new();
            while let Some(next) = chars.next() {
                if next == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                        value.push('\'');
                    } else {
                        break;
                    }
                } else {
                    value.push(next);
                }
            }
            values.push(value);
        }
    }
    if values.is_empty() {
        None
    } else {
        Some((column, values))
    }
}
