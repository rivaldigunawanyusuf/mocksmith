mod common;

use common::{valid_blueprint, valid_blueprint_json};
use core_types::{
    FieldType, IdStrategy, MAX_BLUEPRINT_BYTES, ProjectBlueprint, Provenance, Resource, SeedSource,
    ValidationIssue,
};
use serde_json::{Value, json};

fn issue_codes(blueprint: &ProjectBlueprint) -> Vec<(String, String)> {
    blueprint
        .validate()
        .expect_err("blueprint should be invalid")
        .into_issues()
        .into_iter()
        .map(|issue| (issue.path, issue.code))
        .collect()
}

fn has_issue(issues: &[(String, String)], path: &str, code: &str) -> bool {
    issues
        .iter()
        .any(|(issue_path, issue_code)| issue_path == path && issue_code == code)
}

#[test]
fn valid_blueprint_passes_and_exposes_derived_relations() {
    let blueprint = valid_blueprint();
    assert_eq!(blueprint.validate(), Ok(()));
    assert_eq!(blueprint.schema_version, 1);
    assert_eq!(blueprint.auth.token_ttl_secs, 3600);

    let relations = blueprint.relations();
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].from_resource, "orders");
    assert_eq!(relations[0].from_field, "customer_id");
    assert_eq!(relations[0].to_resource, "customers");
    assert_eq!(relations[0].to_field, "id");

    assert!(blueprint.resource("orders").is_some());
    assert!(blueprint.endpoint("custom.health").is_some());
    let customers = blueprint.resource("customers").expect("customers exists");
    assert_eq!(
        customers.primary_key_field().map(|field| field.ty),
        Some(FieldType::Integer)
    );
    assert_eq!(customers.seed.len(), 2);
}

#[test]
fn serde_round_trip_preserves_blueprint() {
    let blueprint = valid_blueprint();
    let json = serde_json::to_string(&blueprint).expect("serializes");
    let restored: ProjectBlueprint = serde_json::from_str(&json).expect("deserializes");
    assert_eq!(blueprint, restored);
}

#[test]
fn unknown_fields_are_rejected() {
    let mut value = valid_blueprint_json();
    value["unexpected"] = json!(true);
    let error = serde_json::from_value::<ProjectBlueprint>(value)
        .expect_err("deny_unknown_fields must reject extra keys");
    assert!(error.to_string().contains("unexpected"), "{error}");
}

#[test]
fn default_auth_and_primary_key_apply() {
    let mut value = valid_blueprint_json();
    value.as_object_mut().expect("object").remove("auth");
    value["resources"][0]
        .as_object_mut()
        .expect("object")
        .remove("primary_key");
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    assert!(!blueprint.auth.enabled);
    assert_eq!(blueprint.auth.token_ttl_secs, 3600);
    assert_eq!(blueprint.resources[0].primary_key, "id");
    assert_eq!(blueprint.validate(), Ok(()));
}

#[test]
fn header_and_version_errors_have_precise_paths() {
    let mut value = valid_blueprint_json();
    value["schema_version"] = json!(2);
    value["name"] = json!("   ");
    value["description"] = json!("x".repeat(501));
    value["source"]["label"] = json!("");
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "schema_version", "unsupported_version"));
    assert!(has_issue(&issues, "name", "required"));
    assert!(has_issue(&issues, "description", "max_length"));
    assert!(has_issue(&issues, "source.label", "required"));
}

#[test]
fn resource_and_field_rules_report_exact_paths() {
    let mut value = valid_blueprint_json();
    // Reserved and duplicate resource names.
    value["resources"][1]["name"] = json!("auth");
    value["resources"][1]["fields"][0]["type"] = json!("text");
    // Invalid field name and duplicate field name.
    value["resources"][0]["fields"][1]["name"] = json!("1bad");
    value["resources"][0]["fields"][2]["name"] = json!("1bad");
    // Enum without values, range reversed, max_length zero, enum values on non-enum.
    value["resources"][1]["fields"][2]["enum_values"] = json!([]);
    value["resources"][1]["fields"][3]["min"] = json!(10);
    value["resources"][1]["fields"][3]["max"] = json!(1);
    value["resources"][0]["fields"][1]["max_length"] = json!(0);
    value["resources"][0]["fields"][1]["enum_values"] = json!(["a"]);

    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);

    assert!(has_issue(&issues, "resources[1].name", "reserved_name"));
    assert!(has_issue(
        &issues,
        "resources[0].fields[1].name",
        "invalid_name"
    ));
    assert!(has_issue(
        &issues,
        "resources[0].fields[2].name",
        "duplicate_name"
    ));
    assert!(has_issue(
        &issues,
        "resources[1].fields[2].enum_values",
        "invalid_enum"
    ));
    assert!(has_issue(
        &issues,
        "resources[1].fields[3].min",
        "invalid_range"
    ));
    assert!(has_issue(
        &issues,
        "resources[0].fields[1].max_length",
        "invalid_range"
    ));
    assert!(has_issue(
        &issues,
        "resources[0].fields[1].enum_values",
        "unexpected_enum_values"
    ));
    // Primary key type no longer matches the integer strategy.
    assert!(has_issue(
        &issues,
        "resources[1].primary_key",
        "primary_key_type_mismatch"
    ));
}

#[test]
fn duplicate_resource_names_and_primary_key_rules() {
    let mut value = valid_blueprint_json();
    value["resources"][1]["name"] = json!("customers");
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "resources[1].name", "duplicate_name"));

    let mut blueprint = valid_blueprint();
    let pk = &mut blueprint.resources[0].fields[0];
    pk.read_only = false;
    pk.unique = false;
    blueprint.resources[1].primary_key = "missing".to_owned();
    let issues = issue_codes(&blueprint);
    assert!(has_issue(
        &issues,
        "resources[0].primary_key",
        "primary_key_not_read_only"
    ));
    assert!(has_issue(
        &issues,
        "resources[0].primary_key",
        "primary_key_not_unique"
    ));
    assert!(has_issue(
        &issues,
        "resources[1].primary_key",
        "missing_primary_key"
    ));
}

#[test]
fn field_reference_must_target_existing_primary_key() {
    let mut value = valid_blueprint_json();
    value["resources"][1]["fields"][1]["references"] =
        json!({ "resource": "ghosts", "field": "id" });
    value["resources"][1]["fields"][2]["references"] =
        json!({ "resource": "customers", "field": "email" });
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);
    assert!(has_issue(
        &issues,
        "resources[1].fields[1].references",
        "unknown_resource"
    ));
    assert!(has_issue(
        &issues,
        "resources[1].fields[2].references",
        "invalid_reference"
    ));
}

#[test]
fn seed_rows_are_type_checked_against_the_schema() {
    let mut value = valid_blueprint_json();
    // Missing required field, wrong type, invalid enum, unknown field, duplicate key.
    value["resources"][0]["seed"][0] = json!({ "id": 1, "email": "ava@example.com" });
    value["resources"][0]["seed"][1] = json!({
        "id": 2, "name": 42, "email": "noah@example.org", "nickname": "noah"
    });
    value["resources"][1]["seed"][0] = json!({
        "id": 1, "customer_id": 1, "status": "refunded", "total": 42.5
    });
    value["resources"][1]["seed"][1] = json!({
        "id": 1, "customer_id": 1, "status": "paid", "total": -5
    });
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);

    assert!(has_issue(&issues, "resources[0].seed[0].name", "required"));
    assert!(has_issue(&issues, "resources[0].seed[1].name", "type"));
    assert!(has_issue(
        &issues,
        "resources[0].seed[1].nickname",
        "unknown_field"
    ));
    assert!(has_issue(&issues, "resources[1].seed[0].status", "enum"));
    assert!(has_issue(
        &issues,
        "resources[1].seed[1].id",
        "duplicate_key"
    ));
    assert!(has_issue(&issues, "resources[1].seed[1].total", "min"));
}

#[test]
fn seed_foreign_keys_must_exist() {
    let mut value = valid_blueprint_json();
    value["resources"][1]["seed"][1]["customer_id"] = json!(99);
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);
    assert!(has_issue(
        &issues,
        "resources[1].seed[1].customer_id",
        "reference_not_found"
    ));
}

#[test]
fn nullable_and_max_length_are_enforced_on_seed() {
    let mut value = valid_blueprint_json();
    value["resources"][1]["seed"][0]["notes"] = json!(5);
    value["resources"][0]["seed"][0]["name"] = json!("x".repeat(81));
    value["resources"][0]["seed"][1]["created_at"] = json!(null);
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "resources[1].seed[0].notes", "type"));
    assert!(has_issue(
        &issues,
        "resources[0].seed[0].name",
        "max_length"
    ));
    assert!(has_issue(
        &issues,
        "resources[0].seed[1].created_at",
        "nullable"
    ));
}

#[test]
fn endpoint_rules_report_exact_paths() {
    let mut value = valid_blueprint_json();
    value["auth"]["enabled"] = json!(true);
    // Duplicate route using a trailing slash, wrong method, wrong path, unknown resource.
    value["endpoints"][1]["path"] = json!("/customers/");
    value["endpoints"][2]["method"] = json!("GET");
    value["endpoints"][3]["path"] = json!("/customers/{slug}");
    value["endpoints"][4]["id"] = json!("customers.bogus");
    value["endpoints"][5]["resource"] = json!("ghosts");
    value["endpoints"][6]["path"] = json!("/auth/login");
    value["endpoints"][6]["action"] = json!("custom");
    value["endpoints"][6]["id"] = json!("custom.login");
    // Screen references a missing endpoint and repeats an ID.
    value["screens"][0]["endpoint_ids"] = json!(["customers.list", "customers.missing"]);
    value["screens"]
        .as_array_mut()
        .expect("array")
        .push(json!({ "id": "home", "name": "Duplicate", "provenance": "user_edited" }));

    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);

    assert!(has_issue(&issues, "endpoints[1].path", "duplicate_route"));
    assert!(has_issue(&issues, "endpoints[2].method", "method_mismatch"));
    assert!(has_issue(&issues, "endpoints[3].path", "path_mismatch"));
    assert!(has_issue(&issues, "endpoints[4].id", "invalid_id"));
    assert!(has_issue(
        &issues,
        "endpoints[5].resource",
        "unknown_resource"
    ));
    assert!(has_issue(&issues, "endpoints[6].path", "reserved_path"));
    assert!(has_issue(
        &issues,
        "screens[0].endpoint_ids[1]",
        "unknown_endpoint"
    ));
    assert!(has_issue(&issues, "screens[1].id", "duplicate_id"));
}

#[test]
fn custom_endpoint_id_must_use_custom_prefix() {
    let mut value = valid_blueprint_json();
    value["endpoints"][12]["id"] = json!("shop.health");
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "endpoints[12].id", "invalid_id"));
}

#[test]
fn collection_limits_are_enforced() {
    let mut blueprint = valid_blueprint();

    let template_resource = blueprint.resources[0].clone();
    blueprint.resources = (0..31)
        .map(|index| Resource {
            name: format!("resource_{index}"),
            ..template_resource.clone()
        })
        .collect();
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "resources", "too_many"));

    let mut blueprint = valid_blueprint();
    let mut fields = blueprint.resources[0].fields.clone();
    fields.truncate(1);
    let template_field = fields[0].clone();
    for index in 1..=61 {
        let mut field = template_field.clone();
        field.name = format!("field_{index}");
        field.read_only = false;
        field.unique = false;
        field.ty = FieldType::String;
        fields.push(field);
    }
    blueprint.resources[0].fields = fields;
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "resources[0].fields", "too_many"));

    let mut blueprint = valid_blueprint();
    let template_endpoint = blueprint.endpoints[0].clone();
    blueprint.endpoints = (0..151)
        .map(|index| core_types::Endpoint {
            id: format!("custom.endpoint_{index}"),
            method: core_types::HttpMethod::Get,
            path: format!("/custom/{index}"),
            action: core_types::Action::Custom,
            resource: None,
            ..template_endpoint.clone()
        })
        .collect();
    blueprint.screens.clear();
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "endpoints", "too_many"));

    let mut blueprint = valid_blueprint();
    blueprint.screens = (0..51)
        .map(|index| core_types::Screen {
            id: format!("screen_{index}"),
            name: "Screen".to_owned(),
            description: None,
            endpoint_ids: Vec::new(),
            provenance: Provenance::UserEdited,
        })
        .collect();
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "screens", "too_many"));

    let mut blueprint = valid_blueprint();
    let row = blueprint.resources[0].seed[0].clone();
    blueprint.resources[0].seed = vec![row; 51];
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "resources[0].seed", "too_many_rows"));
}

#[test]
fn deep_json_is_rejected() {
    let mut blueprint = valid_blueprint();
    blueprint.resources[0].fields.push(core_types::Field {
        name: "payload".to_owned(),
        ty: FieldType::Json,
        required: false,
        nullable: true,
        read_only: false,
        unique: false,
        enum_values: Vec::new(),
        min: None,
        max: None,
        max_length: None,
        default: None,
        references: None,
        description: None,
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    });
    let mut nested = json!(1);
    for _ in 0..9 {
        nested = json!({ "next": nested });
    }
    blueprint.resources[0].seed[0].insert("payload".to_owned(), nested);
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "resources[0].seed[0]", "json_too_deep"));
}

#[test]
fn oversized_blueprint_is_rejected() {
    let mut blueprint = valid_blueprint();
    blueprint.resources[0].fields.push(core_types::Field {
        name: "blob".to_owned(),
        ty: FieldType::Text,
        required: true,
        nullable: false,
        read_only: false,
        unique: false,
        enum_values: Vec::new(),
        min: None,
        max: None,
        max_length: None,
        default: None,
        references: None,
        description: None,
        provenance: Provenance::SchemaVerified,
        source_ref: None,
    });
    let blob = "x".repeat(MAX_BLUEPRINT_BYTES / 40);
    blueprint.resources[0].seed = (0..50)
        .map(|index| {
            let mut row = serde_json::Map::new();
            row.insert("id".to_owned(), json!(index + 1));
            row.insert("name".to_owned(), json!("n"));
            row.insert("email".to_owned(), json!(format!("u{index}@example.com")));
            row.insert("blob".to_owned(), json!(blob));
            row
        })
        .collect();
    let issues = issue_codes(&blueprint);
    assert!(has_issue(&issues, "", "blueprint_too_large"));
}

#[test]
fn uuid_strategy_requires_uuid_primary_key() {
    let mut blueprint = valid_blueprint();
    blueprint.resources[0].id_strategy = IdStrategy::Uuid;
    blueprint.resources[0].seed_source = SeedSource::Deterministic;
    let issues = issue_codes(&blueprint);
    assert!(has_issue(
        &issues,
        "resources[0].primary_key",
        "primary_key_type_mismatch"
    ));
}

#[test]
fn validation_issue_serializes_with_path_code_message() {
    let issue = ValidationIssue::new(
        "resources[2].fields[4].references",
        "invalid_reference",
        "bad",
    );
    let value: Value = serde_json::to_value(&issue).expect("serializes");
    assert_eq!(
        value,
        json!({
            "path": "resources[2].fields[4].references",
            "code": "invalid_reference",
            "message": "bad"
        })
    );
}

#[test]
fn json_schema_generation_includes_blueprint_properties() {
    let schema = ProjectBlueprint::json_schema().expect("schema serializes");
    assert!(schema.get("properties").is_some());
    let text = schema.to_string();
    assert!(text.contains("resources"));
    assert!(text.contains("endpoints"));
    assert!(text.contains("screens"));
}
