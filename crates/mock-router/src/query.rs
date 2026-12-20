//! List query engine: pagination, search, sort, and typed field filters.

use std::cmp::Ordering;

use core_types::{FieldError, FieldType, Resource};
use serde_json::{Map, Value};

pub const DEFAULT_LIMIT: u32 = 20;
pub const MAX_LIMIT: u32 = 100;
pub const MAX_SORT_FIELDS: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct ListParams {
    pub page: u32,
    pub limit: u32,
    pub search: Option<String>,
    /// `(field, descending)` pairs in priority order.
    pub sort: Vec<(String, bool)>,
    /// `(field, typed expected value)` pairs combined with AND.
    pub filters: Vec<(String, Value)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListResult {
    pub data: Vec<Map<String, Value>>,
    pub page: u32,
    pub limit: u32,
    pub total: u64,
    pub total_pages: u64,
}

/// Parses `?page=&limit=&search=&sort=&<field>=` against a resource schema.
pub fn parse_list_query(
    resource: &Resource,
    raw_query: Option<&str>,
) -> Result<ListParams, Vec<FieldError>> {
    let mut errors = Vec::new();
    let mut page: u32 = 1;
    let mut limit: u32 = DEFAULT_LIMIT;
    let mut search: Option<String> = None;
    let mut sort: Vec<(String, bool)> = Vec::new();
    let mut filters: Vec<(String, Value)> = Vec::new();

    let query = raw_query.unwrap_or("");
    for (key, raw_value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "page" => match raw_value.parse::<u32>() {
                Ok(value) if value >= 1 => page = value,
                _ => errors.push(FieldError::new(
                    "page",
                    "invalid_value",
                    "must be a positive integer",
                )),
            },
            "limit" => match raw_value.parse::<i64>() {
                Ok(value) => limit = value.clamp(1, i64::from(MAX_LIMIT)) as u32,
                Err(_) => errors.push(FieldError::new(
                    "limit",
                    "invalid_value",
                    "must be an integer",
                )),
            },
            "search" => {
                let trimmed = raw_value.trim();
                if !trimmed.is_empty() {
                    search = Some(trimmed.to_lowercase());
                }
            }
            "sort" => {
                for entry in raw_value.split(',').map(str::trim) {
                    if entry.is_empty() {
                        errors.push(FieldError::new(
                            "sort",
                            "invalid_value",
                            "sort entries must be field names",
                        ));
                        continue;
                    }
                    if sort.len() >= MAX_SORT_FIELDS {
                        errors.push(FieldError::new(
                            "sort",
                            "too_many",
                            format!("at most {MAX_SORT_FIELDS} sort fields are allowed"),
                        ));
                        break;
                    }
                    let (name, descending) = match entry.strip_prefix('-') {
                        Some(rest) => (rest, true),
                        None => (entry, false),
                    };
                    match resource.field(name) {
                        None => errors.push(FieldError::new(
                            "sort",
                            "unknown_field",
                            format!("'{name}' is not a field of '{}'", resource.name),
                        )),
                        Some(field) if field.ty == FieldType::Json => errors.push(FieldError::new(
                            "sort",
                            "unsupported",
                            format!("cannot sort by json field '{name}'"),
                        )),
                        Some(_) => sort.push((name.to_owned(), descending)),
                    }
                }
            }
            other => match resource.field(other) {
                None => errors.push(FieldError::new(
                    other,
                    "unknown_field",
                    format!("'{other}' is not a field of '{}'", resource.name),
                )),
                Some(field) => {
                    match parse_filter_value(field.ty, field.enum_values.as_slice(), &raw_value) {
                        Ok(parsed) => filters.push((other.to_owned(), parsed)),
                        Err(message) => {
                            errors.push(FieldError::new(other, "invalid_value", message))
                        }
                    }
                }
            },
        }
    }

    if errors.is_empty() {
        Ok(ListParams {
            page,
            limit,
            search,
            sort,
            filters,
        })
    } else {
        Err(errors)
    }
}

fn parse_filter_value(ty: FieldType, enum_values: &[String], raw: &str) -> Result<Value, String> {
    match ty {
        FieldType::Integer => raw
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| "expected integer".to_owned()),
        FieldType::Number => match raw.parse::<f64>() {
            Ok(number) if number.is_finite() => Ok(Value::from(number)),
            _ => Err("expected number".to_owned()),
        },
        FieldType::Boolean => match raw {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err("expected true or false".to_owned()),
        },
        FieldType::Enum => {
            if enum_values.iter().any(|allowed| allowed == raw) {
                Ok(Value::String(raw.to_owned()))
            } else {
                Err(format!("must be one of: {}", enum_values.join(", ")))
            }
        }
        FieldType::String
        | FieldType::Text
        | FieldType::Email
        | FieldType::Url
        | FieldType::Uuid
        | FieldType::Date
        | FieldType::Datetime => Ok(Value::String(raw.to_owned())),
        FieldType::Json => Err("filtering on json fields is not supported".to_owned()),
    }
}

/// Applies search, filters, sort, and pagination to projected records.
pub fn apply_list(records: Vec<Map<String, Value>>, params: &ListParams) -> ListResult {
    let mut filtered: Vec<Map<String, Value>> = records
        .into_iter()
        .filter(|record| matches_search(record, params.search.as_deref()))
        .filter(|record| matches_filters(record, &params.filters))
        .collect();

    if !params.sort.is_empty() {
        let sort = params.sort.clone();
        filtered.sort_by(|left, right| compare_records(left, right, &sort));
    }

    let total = filtered.len() as u64;
    let limit = u64::from(params.limit);
    let total_pages = if total == 0 { 0 } else { total.div_ceil(limit) };
    let offset = u64::from(params.page.saturating_sub(1)).saturating_mul(limit);
    let data = if offset >= total {
        Vec::new()
    } else {
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let count = usize::try_from(limit).unwrap_or(usize::MAX);
        filtered.into_iter().skip(start).take(count).collect()
    };

    ListResult {
        data,
        page: params.page,
        limit: params.limit,
        total,
        total_pages,
    }
}

fn matches_search(record: &Map<String, Value>, needle: Option<&str>) -> bool {
    let Some(needle) = needle else {
        return true;
    };
    record.values().any(|value| {
        value
            .as_str()
            .is_some_and(|text| text.to_lowercase().contains(needle))
    })
}

fn matches_filters(record: &Map<String, Value>, filters: &[(String, Value)]) -> bool {
    filters.iter().all(|(field, expected)| {
        record
            .get(field)
            .is_some_and(|actual| scalar_matches(actual, expected))
    })
}

fn scalar_matches(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Number(left), Value::Number(right)) => left.as_f64() == right.as_f64(),
        (Value::String(left), Value::String(right)) => left == right,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        _ => false,
    }
}

fn compare_records(
    left: &Map<String, Value>,
    right: &Map<String, Value>,
    sort: &[(String, bool)],
) -> Ordering {
    for (field, descending) in sort {
        let left_value = left.get(field);
        let right_value = right.get(field);
        let left_null = matches!(left_value, None | Some(Value::Null));
        let right_null = matches!(right_value, None | Some(Value::Null));
        // Missing values always sort last, regardless of direction.
        match (left_null, right_null) {
            (true, true) => continue,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            (false, false) => {}
        }
        let ordering = compare_values(left_value, right_value);
        let ordering = if *descending {
            ordering.reverse()
        } else {
            ordering
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn compare_values(left: Option<&Value>, right: Option<&Value>) -> Ordering {
    let (Some(left), Some(right)) = (left, right) else {
        return Ordering::Equal;
    };
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a
            .as_f64()
            .partial_cmp(&b.as_f64())
            .unwrap_or(Ordering::Equal),
        (Value::String(a), Value::String(b)) => a.cmp(b),
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        _ => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::Resource;
    use serde_json::json;

    fn resource() -> Resource {
        serde_json::from_value(json!({
            "name": "products",
            "label": "Products",
            "fields": [
                { "name": "id", "type": "integer", "required": true, "read_only": true, "unique": true, "provenance": "schema_verified" },
                { "name": "name", "type": "string", "required": true, "provenance": "schema_verified" },
                { "name": "price", "type": "number", "required": true, "provenance": "schema_verified" },
                { "name": "status", "type": "enum", "enum_values": ["active", "archived"], "provenance": "schema_verified" },
                { "name": "featured", "type": "boolean", "provenance": "schema_verified" },
                { "name": "metadata", "type": "json", "nullable": true, "provenance": "schema_verified" }
            ],
            "provenance": "schema_verified"
        }))
        .expect("resource fixture")
    }

    fn records() -> Vec<Map<String, Value>> {
        [
            json!({ "id": 1, "name": "Latte Mug", "price": 12.5, "status": "active", "featured": true, "metadata": null }),
            json!({ "id": 2, "name": "Espresso Cup", "price": 8.0, "status": "active", "featured": false, "metadata": null }),
            json!({ "id": 3, "name": "Pour Over Kettle", "price": 34.0, "status": "archived", "featured": true, "metadata": null }),
            json!({ "id": 4, "name": "latte spoon", "price": 4.5, "status": "active", "featured": false, "metadata": null }),
        ]
        .into_iter()
        .map(|value| value.as_object().expect("object").clone())
        .collect()
    }

    #[test]
    fn defaults_and_clamping() {
        let resource = resource();
        let params = parse_list_query(&resource, None).expect("defaults");
        assert_eq!(params.page, 1);
        assert_eq!(params.limit, 20);
        assert!(params.search.is_none());
        assert!(params.sort.is_empty());

        let params = parse_list_query(&resource, Some("limit=500")).expect("clamped high");
        assert_eq!(params.limit, 100);
        let params = parse_list_query(&resource, Some("limit=0")).expect("clamped low");
        assert_eq!(params.limit, 1);
        let params = parse_list_query(&resource, Some("limit=-4")).expect("clamped negative");
        assert_eq!(params.limit, 1);
    }

    #[test]
    fn search_is_case_insensitive_substring() {
        let resource = resource();
        let params = parse_list_query(&resource, Some("search=LATTE")).expect("params");
        let result = apply_list(records(), &params);
        let ids: Vec<i64> = result
            .data
            .iter()
            .map(|row| row["id"].as_i64().expect("id"))
            .collect();
        assert_eq!(ids, vec![1, 4]);
        assert_eq!(result.total, 2);
        assert_eq!(result.total_pages, 1);
    }

    #[test]
    fn typed_filters_combine_with_and() {
        let resource = resource();
        let params = parse_list_query(&resource, Some("status=active&featured=true&price=12.5"))
            .expect("params");
        let result = apply_list(records(), &params);
        assert_eq!(result.total, 1);
        assert_eq!(result.data[0]["name"], json!("Latte Mug"));

        let params = parse_list_query(&resource, Some("price=not-a-number")).expect_err("bad");
        assert_eq!(params[0].field, "price");
        let params = parse_list_query(&resource, Some("nope=1")).expect_err("unknown");
        assert_eq!(params[0].code, "unknown_field");
    }

    #[test]
    fn sort_supports_multiple_fields_and_descending() {
        let resource = resource();
        let params = parse_list_query(&resource, Some("sort=-price,name")).expect("params");
        let result = apply_list(records(), &params);
        let ids: Vec<i64> = result
            .data
            .iter()
            .map(|row| row["id"].as_i64().expect("id"))
            .collect();
        assert_eq!(ids, vec![3, 1, 2, 4]);

        let params =
            parse_list_query(&resource, Some("sort=id,name,price,status")).expect_err("too many");
        assert_eq!(params[0].code, "too_many");
    }

    #[test]
    fn pagination_reports_meta_and_bounds() {
        let resource = resource();
        let params = parse_list_query(&resource, Some("page=2&limit=3&sort=id")).expect("params");
        let result = apply_list(records(), &params);
        assert_eq!(result.total, 4);
        assert_eq!(result.total_pages, 2);
        assert_eq!(result.data.len(), 1);
        assert_eq!(result.data[0]["id"], json!(4));

        let params = parse_list_query(&resource, Some("page=5&limit=3")).expect("params");
        let result = apply_list(records(), &params);
        assert!(result.data.is_empty());
        assert_eq!(result.page, 5);
    }

    #[test]
    fn invalid_page_is_reported() {
        let resource = resource();
        let errors = parse_list_query(&resource, Some("page=0")).expect_err("invalid");
        assert_eq!(errors[0].field, "page");
        let errors = parse_list_query(&resource, Some("page=abc")).expect_err("invalid");
        assert_eq!(errors[0].field, "page");
    }
}
