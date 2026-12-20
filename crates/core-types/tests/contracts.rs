mod common;

use common::valid_blueprint;
use core_types::{
    ApiError, ChaosConfig, ChaosEffect, EndpointChaos, ErrorCode, HelloEvent, HttpMethod, Origin,
    ProblemDetails, RecordOp, RecordsChangedEvent, SseEvent, TrafficEvent, VersionAuthor,
};
use serde_json::{Map, json};
use time::macros::datetime;

#[test]
fn traffic_event_serializes_with_contract_keys() {
    let event = TrafficEvent {
        log_id: 17,
        received_at: datetime!(2026-12-21 03:00:00 UTC),
        method: HttpMethod::Get,
        path: "/api/m/k3v9x2m0q7ab/orders".to_owned(),
        endpoint_id: "orders.list".to_owned(),
        status: 200,
        duration_ms: 12,
        simulated_delay_ms: 1500,
        chaos: vec![ChaosEffect::RequireAuth, ChaosEffect::Delay],
        origin: Origin::External,
        resource: Some("orders".to_owned()),
        screen_ids: vec!["home".to_owned()],
        request_headers: Map::new(),
        request_body_preview: None,
        response_body_preview: Some("{\"ok\":true}".to_owned()),
        response_size_bytes: 11,
    };
    let value = serde_json::to_value(&event).expect("serializes");
    assert_eq!(value["received_at"], json!("2026-12-21T03:00:00Z"));
    assert_eq!(value["method"], json!("GET"));
    assert_eq!(value["duration_ms"], json!(12));
    assert_eq!(value["simulated_delay_ms"], json!(1500));
    assert_eq!(value["chaos"], json!(["require_auth", "delay"]));
    assert_eq!(value["origin"], json!("external"));

    let restored: TrafficEvent = serde_json::from_value(value).expect("deserializes");
    assert_eq!(restored, event);
}

#[test]
fn sse_events_expose_names_and_untagged_payloads() {
    let event = SseEvent::Request(TrafficEvent {
        log_id: 1,
        received_at: datetime!(2026-12-21 03:00:00 UTC),
        method: HttpMethod::Post,
        path: "/api/m/abc/orders".to_owned(),
        endpoint_id: "orders.create".to_owned(),
        status: 201,
        duration_ms: 4,
        simulated_delay_ms: 0,
        chaos: Vec::new(),
        origin: Origin::Mcp,
        resource: None,
        screen_ids: Vec::new(),
        request_headers: Map::new(),
        request_body_preview: None,
        response_body_preview: None,
        response_size_bytes: 0,
    });
    assert_eq!(event.event_name(), "request");
    let payload = event.payload().expect("payload serializes");
    assert!(payload.get("event").is_none());
    assert_eq!(payload["endpoint_id"], json!("orders.create"));
    assert_eq!(payload["origin"], json!("mcp"));

    let hello = SseEvent::Hello(HelloEvent {
        project_id: "k3v9x2m0q7ab".to_owned(),
        version: 1,
        server_time: datetime!(2026-12-21 03:00:00 UTC),
    });
    assert_eq!(hello.event_name(), "hello");
    assert_eq!(
        hello.payload().expect("payload")["server_time"],
        json!("2026-12-21T03:00:00Z")
    );

    let records = SseEvent::RecordsChanged(RecordsChangedEvent {
        resource: "orders".to_owned(),
        op: RecordOp::Update,
        key: json!(3),
        origin: Origin::Workspace,
    });
    assert_eq!(records.event_name(), "records_changed");
    assert_eq!(records.payload().expect("payload")["op"], json!("update"));

    let round_trip: SseEvent =
        serde_json::from_value(serde_json::to_value(&records).expect("serializes"))
            .expect("deserializes");
    assert_eq!(round_trip, records);
}

#[test]
fn enum_string_forms_match_the_contract() {
    assert_eq!(HttpMethod::Get.as_str(), "GET");
    assert_eq!("PATCH".parse::<HttpMethod>(), Ok(HttpMethod::Patch));
    assert!("FETCH".parse::<HttpMethod>().is_err());
    assert_eq!(Origin::Mcp.as_str(), "mcp");
    assert_eq!("workspace".parse::<Origin>(), Ok(Origin::Workspace));
    assert_eq!(VersionAuthor::AiRevision.as_str(), "ai_revision");
    assert_eq!(
        "rollback".parse::<VersionAuthor>(),
        Ok(VersionAuthor::Rollback)
    );
    assert_eq!(ChaosEffect::ForceStatus.as_str(), "force_status");
    assert_eq!("delay".parse::<ChaosEffect>(), Ok(ChaosEffect::Delay));
}

#[test]
fn error_codes_have_stable_strings_and_statuses() {
    for code in ErrorCode::all() {
        let serialized = serde_json::to_value(code).expect("serializes");
        assert_eq!(serialized, json!(code.as_str()));
        let restored: ErrorCode = serde_json::from_value(serialized).expect("deserializes");
        assert_eq!(restored, *code);
    }
    assert_eq!(ErrorCode::ValidationFailed.status(), 422);
    assert_eq!(ErrorCode::Unauthorized.status(), 401);
    assert_eq!(ErrorCode::ProjectNotFound.status(), 404);
    assert_eq!(ErrorCode::MethodNotAllowed.status(), 405);
    assert_eq!(ErrorCode::UniqueViolation.status(), 409);
    assert_eq!(ErrorCode::RateLimited.status(), 429);
    assert_eq!(ErrorCode::PayloadTooLarge.status(), 413);
    assert_eq!(ErrorCode::UnsupportedMediaType.status(), 415);
    assert_eq!(ErrorCode::AiDisabled.status(), 503);
    assert_eq!(ErrorCode::ChaosForcedError.status(), 500);
    assert_eq!(ErrorCode::ChaosForcedValidation.status(), 422);
    assert_eq!(ErrorCode::all().len(), 24);
    assert_eq!(ErrorCode::AuthDisabled.status(), 400);
    assert_eq!(ErrorCode::InternalError.status(), 500);
    assert_eq!(ErrorCode::UriTooLong.status(), 414);
}

#[test]
fn validation_errors_become_problem_details() {
    let error = ApiError::from_validation_issues([
        core_types::ValidationIssue::new("resources[0].fields[1].name", "invalid_name", "bad"),
        core_types::ValidationIssue::new("resources[0].fields[2].name", "duplicate_name", "dup"),
    ]);
    assert_eq!(error.status(), 422);
    let problem = error.to_problem();
    assert_eq!(problem.type_uri, ProblemDetails::TYPE_BLANK);
    assert_eq!(problem.title, "Validation failed");
    assert_eq!(problem.status, 422);
    assert_eq!(problem.code, ErrorCode::ValidationFailed);
    assert_eq!(problem.detail, "2 fields are invalid");
    assert_eq!(problem.errors.len(), 2);
    assert_eq!(problem.errors[0].field, "resources[0].fields[1].name");
    assert_eq!(problem.errors[0].code, "invalid_name");

    let value = serde_json::to_value(&problem).expect("serializes");
    assert_eq!(value["type"], json!("about:blank"));
    assert_eq!(value["code"], json!("validation_failed"));
    assert_eq!(
        value["errors"][1]["field"],
        json!("resources[0].fields[2].name")
    );
    assert!(value.get("hint").is_none());
    assert!(value.get("chaos").is_none());

    let single = ApiError::validation(vec![core_types::FieldError::new(
        "name",
        "required",
        "is required",
    )]);
    assert_eq!(single.to_problem().detail, "1 field is invalid");
}

#[test]
fn forced_chaos_errors_mark_the_body() {
    let problem = ApiError::forced_chaos(ErrorCode::ChaosForcedError).to_problem();
    assert_eq!(problem.status, 500);
    assert_eq!(problem.code, ErrorCode::ChaosForcedError);
    assert_eq!(problem.chaos, Some(true));
    let value = serde_json::to_value(&problem).expect("serializes");
    assert_eq!(value["chaos"], json!(true));
    assert_eq!(value["code"], json!("chaos_forced_error"));

    let validation = ApiError::forced_chaos(ErrorCode::ChaosForcedValidation).to_problem();
    assert_eq!(validation.status, 422);
    assert_eq!(validation.code, ErrorCode::ChaosForcedValidation);
}

#[test]
fn hints_serialize_when_present() {
    let error = ApiError::new(ErrorCode::RouteNotFound, "no route for GET /nope")
        .with_hint("did you mean GET /orders?");
    let value = serde_json::to_value(error.to_problem()).expect("serializes");
    assert_eq!(value["status"], json!(404));
    assert_eq!(value["hint"], json!("did you mean GET /orders?"));
    assert_eq!(value["title"], json!("Route not found"));
}

#[test]
fn chaos_config_serializes_as_a_plain_map() {
    let mut config = ChaosConfig::new();
    config.insert(
        "orders.list",
        EndpointChaos {
            require_auth: false,
            delay_ms: 1500,
            force_status: None,
        },
    );
    config.insert(
        "orders.create",
        EndpointChaos {
            require_auth: true,
            delay_ms: 0,
            force_status: Some(500),
        },
    );
    assert_eq!(config.len(), 2);
    assert!(!config.is_empty());

    let value = serde_json::to_value(&config).expect("serializes");
    assert_eq!(
        value,
        json!({
            "orders.create": { "require_auth": true, "delay_ms": 0, "force_status": 500 },
            "orders.list": { "require_auth": false, "delay_ms": 1500, "force_status": null }
        })
    );
    let restored: ChaosConfig = serde_json::from_value(value).expect("deserializes");
    assert_eq!(restored, config);

    let ids: Vec<&str> = config.iter().map(|(id, _)| id).collect();
    assert_eq!(ids, vec!["orders.create", "orders.list"]);

    config.remove("orders.list");
    assert_eq!(config.len(), 1);
    config.clear();
    assert!(config.is_empty());
}

#[test]
fn endpoint_chaos_validates_values_and_orders_effects() {
    let all = EndpointChaos {
        require_auth: true,
        delay_ms: 3000,
        force_status: Some(422),
    };
    assert_eq!(all.validate(), Ok(()));
    assert!(all.is_active());
    assert_eq!(
        all.effects(),
        vec![
            ChaosEffect::RequireAuth,
            ChaosEffect::Delay,
            ChaosEffect::ForceStatus
        ]
    );

    let none = EndpointChaos::default();
    assert_eq!(none.validate(), Ok(()));
    assert!(!none.is_active());
    assert!(none.effects().is_empty());

    let bad_delay = EndpointChaos {
        delay_ms: 1000,
        ..EndpointChaos::default()
    };
    let error = bad_delay.validate().expect_err("1000 is not allowed");
    assert_eq!(error.code, ErrorCode::ValidationFailed);
    assert_eq!(error.errors[0].field, "delay_ms");

    let bad_status = EndpointChaos {
        force_status: Some(400),
        ..EndpointChaos::default()
    };
    let error = bad_status.validate().expect_err("400 is not allowed");
    assert_eq!(error.errors[0].field, "force_status");

    let unknown_fields =
        serde_json::from_value::<EndpointChaos>(json!({ "delay_ms": 0, "extra": true }));
    assert!(unknown_fields.is_err());
}

#[test]
fn chaos_config_validates_against_blueprint_endpoints() {
    let blueprint = valid_blueprint();
    let mut config = ChaosConfig::new();
    config.insert(
        "orders.list",
        EndpointChaos {
            delay_ms: 1500,
            ..EndpointChaos::default()
        },
    );
    assert_eq!(config.validate_against(&blueprint), Ok(()));

    config.insert(
        "orders.missing",
        EndpointChaos {
            delay_ms: 250,
            ..EndpointChaos::default()
        },
    );
    let error = config
        .validate_against(&blueprint)
        .expect_err("unknown endpoint and delay must fail");
    assert_eq!(error.code, ErrorCode::ValidationFailed);
    let fields: Vec<&str> = error.errors.iter().map(|e| e.field.as_str()).collect();
    assert!(fields.contains(&"orders.missing"));
    assert!(fields.contains(&"delay_ms"));
}
