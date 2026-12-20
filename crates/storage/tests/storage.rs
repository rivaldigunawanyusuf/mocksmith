mod common;

use std::collections::BTreeMap;

use common::{blueprint, blueprint_v2, new_project};
use core_types::{ChaosEffect, EndpointChaos, HttpMethod, Origin, VersionAuthor};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use storage::logs::{self, NewRequestLog};
use storage::projects;
use storage::records;
use storage::versions;
use storage::{DEFAULT_LOG_RETENTION, StorageError};
use time::{Duration, OffsetDateTime};

fn data(value: Value) -> Map<String, Value> {
    value.as_object().expect("object").clone()
}

fn sample_log(project_id: &str, index: u16) -> NewRequestLog {
    NewRequestLog {
        project_id: project_id.to_owned(),
        method: HttpMethod::Get,
        path: format!("/api/m/{project_id}/orders"),
        query: Some("page=1&limit=20".to_owned()),
        endpoint_id: Some("orders.list".to_owned()),
        status: 200 + index,
        duration_ms: 10 + u64::from(index),
        simulated_delay_ms: 1500,
        chaos: vec![ChaosEffect::Delay],
        origin: Origin::External,
        client_ip_hash: Some("0123456789abcdef".to_owned()),
        request_headers: data(
            json!({ "authorization": "[REDACTED]", "accept": "application/json" }),
        ),
        request_body: None,
        response_body: Some(format!("{{\"index\":{index}}}")),
        response_size_bytes: 128 + u64::from(index),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn migrations_create_expected_tables_and_columns(pool: PgPool) {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' ORDER BY table_name",
    )
    .fetch_all(&pool)
    .await
    .expect("tables query");
    assert_eq!(
        tables,
        vec![
            "_sqlx_migrations",
            "blueprint_versions",
            "mock_records",
            "projects",
            "request_logs",
            "resource_counters"
        ]
    );

    let record_columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns WHERE table_name = 'mock_records' ORDER BY ordinal_position",
    )
    .fetch_all(&pool)
    .await
    .expect("columns query");
    assert_eq!(
        record_columns,
        vec![
            "id",
            "project_id",
            "resource_name",
            "record_key",
            "data",
            "created_at",
            "updated_at"
        ]
    );

    let data_type: String = sqlx::query_scalar(
        "SELECT data_type::text FROM information_schema.columns WHERE table_name = 'mock_records' AND column_name = 'data'",
    )
    .fetch_one(&pool)
    .await
    .expect("data type query");
    assert_eq!(data_type, "jsonb");

    let duration_type: String = sqlx::query_scalar(
        "SELECT data_type::text FROM information_schema.columns WHERE table_name = 'request_logs' AND column_name = 'duration_ms'",
    )
    .fetch_one(&pool)
    .await
    .expect("duration type query");
    assert_eq!(duration_type, "bigint");

    let triggers: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_trigger WHERE tgname = 'blueprint_versions_immutable' AND NOT tgisinternal",
    )
    .fetch_one(&pool)
    .await
    .expect("trigger query");
    assert_eq!(triggers, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn create_project_inserts_version_one_and_seed_records(pool: PgPool) {
    let project = projects::create_project(&pool, new_project("proj00000001"))
        .await
        .expect("project created");
    assert_eq!(project.id, "proj00000001");
    assert_eq!(project.current_version, 1);
    assert!(project.chaos.is_empty());
    assert!(project.expires_at > project.created_at);

    let version_one = versions::get_version(&pool, &project.id, 1)
        .await
        .expect("version query")
        .expect("version one exists");
    assert_eq!(version_one.parent_version, None);
    assert_eq!(version_one.created_by, VersionAuthor::Import);
    assert_eq!(version_one.change_summary, "Initial version");
    assert_eq!(version_one.blueprint, blueprint());

    let current = versions::get_current_blueprint(&pool, &project.id)
        .await
        .expect("current query")
        .expect("current blueprint exists");
    assert_eq!(current.version, 1);
    assert_eq!(current.blueprint, blueprint());

    assert_eq!(
        records::count_records(&pool, &project.id, "customers")
            .await
            .expect("count"),
        2
    );
    assert_eq!(
        records::count_records(&pool, &project.id, "orders")
            .await
            .expect("count"),
        2
    );
    let counts = records::count_records_by_resource(&pool, &project.id)
        .await
        .expect("counts");
    assert_eq!(counts.get("customers"), Some(&2));
    assert_eq!(counts.get("orders"), Some(&2));

    let stored = records::get_record(&pool, &project.id, "orders", "1")
        .await
        .expect("record query")
        .expect("seeded order exists");
    assert_eq!(stored.data.get("status"), Some(&json!("paid")));
    assert_eq!(stored.data.get("total"), Some(&json!(42.5)));

    // Seed keys advance the increment counter past the highest seeded ID.
    assert_eq!(
        records::allocate_increment_key(&pool, &project.id, "customers")
            .await
            .expect("allocate"),
        3
    );
    assert_eq!(
        records::allocate_increment_key(&pool, &project.id, "customers")
            .await
            .expect("allocate"),
        4
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn project_crud_round_trip(pool: PgPool) {
    let created = projects::create_project(&pool, new_project("proj00000002"))
        .await
        .expect("created");
    assert_eq!(
        projects::get_project(&pool, "proj00000002")
            .await
            .expect("get"),
        Some(created.clone())
    );
    let listed = projects::list_projects(&pool).await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);

    let secrets = projects::get_project_secrets(&pool, &created.id)
        .await
        .expect("secrets")
        .expect("secrets exist");
    assert_eq!(secrets.owner_token_hash, "owner-token-hash");
    assert_eq!(secrets.jwt_secret, vec![7u8; 32]);

    let renamed = projects::rename_project(&pool, &created.id, "Renamed API")
        .await
        .expect("rename")
        .expect("project exists");
    assert_eq!(renamed.name, "Renamed API");
    assert!(renamed.updated_at >= created.updated_at);
    assert!(
        projects::rename_project(&pool, "missing", "Nope")
            .await
            .expect("rename")
            .is_none()
    );
    assert!(matches!(
        projects::rename_project(&pool, &created.id, "  ").await,
        Err(StorageError::InvalidInput(_))
    ));

    // Duplicate IDs and invalid blueprints are rejected before writing.
    assert!(matches!(
        projects::create_project(&pool, new_project("proj00000002")).await,
        Err(StorageError::DuplicateProject(_))
    ));
    let mut invalid = new_project("proj00000003");
    invalid.blueprint.name = String::new();
    assert!(matches!(
        projects::create_project(&pool, invalid).await,
        Err(StorageError::Validation(_))
    ));
    let mut bad_name = new_project("proj00000004");
    bad_name.name = "x".repeat(81);
    assert!(matches!(
        projects::create_project(&pool, bad_name).await,
        Err(StorageError::InvalidInput(_))
    ));
    assert_eq!(projects::list_projects(&pool).await.expect("list").len(), 1);

    assert!(
        projects::delete_project(&pool, &created.id)
            .await
            .expect("delete")
    );
    assert!(
        !projects::delete_project(&pool, &created.id)
            .await
            .expect("delete again")
    );
    assert_eq!(
        projects::get_project(&pool, &created.id)
            .await
            .expect("get"),
        None
    );
    // Cascade removes versions, records, counters, and logs.
    assert_eq!(
        versions::get_version(&pool, &created.id, 1)
            .await
            .expect("version"),
        None
    );
    assert_eq!(
        records::count_records(&pool, &created.id, "orders")
            .await
            .expect("count"),
        0
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn jsonb_record_crud_round_trip(pool: PgPool) {
    let project = projects::create_project(&pool, new_project("proj00000005"))
        .await
        .expect("created");
    let id = &project.id;

    let seeded = records::list_records(&pool, id, "orders")
        .await
        .expect("list");
    assert_eq!(seeded.len(), 2);
    assert_eq!(seeded[0].key, "1");
    assert_eq!(seeded[1].key, "2");
    assert!(seeded[0].id < seeded[1].id);

    let payload = data(json!({
        "id": 3,
        "customer_id": 1,
        "status": "shipped",
        "total": 99.5,
        "metadata": { "tags": ["gift", "express"], "gift_wrap": true },
        "notes": null
    }));
    let created = records::create_record(&pool, id, "orders", "3", payload.clone())
        .await
        .expect("created record");
    assert_eq!(created.key, "3");
    assert_eq!(created.data, payload);
    assert_eq!(created.data["metadata"]["tags"][1], json!("express"));

    assert_eq!(
        records::get_record(&pool, id, "orders", "3")
            .await
            .expect("get"),
        Some(created.clone())
    );
    assert_eq!(
        records::count_records(&pool, id, "orders")
            .await
            .expect("count"),
        3
    );

    let replacement = data(json!({
        "id": 3,
        "customer_id": 2,
        "status": "pending",
        "total": 12.0,
        "notes": "updated"
    }));
    let updated = records::update_record(&pool, id, "orders", "3", replacement.clone())
        .await
        .expect("update")
        .expect("record exists");
    assert_eq!(updated.data, replacement);
    assert_eq!(updated.created_at, created.created_at);
    assert!(updated.updated_at >= created.updated_at);
    assert!(
        records::update_record(&pool, id, "orders", "999", replacement.clone())
            .await
            .expect("update")
            .is_none()
    );

    // Duplicate keys, unknown projects, and cross-project isolation.
    assert!(matches!(
        records::create_record(&pool, id, "orders", "3", payload.clone()).await,
        Err(StorageError::DuplicateKey { .. })
    ));
    assert!(matches!(
        records::create_record(&pool, "missing", "orders", "1", payload.clone()).await,
        Err(StorageError::ProjectNotFound(_))
    ));
    assert_eq!(
        records::get_record(&pool, "missing", "orders", "1")
            .await
            .expect("get"),
        None
    );

    assert!(
        records::delete_record(&pool, id, "orders", "3")
            .await
            .expect("delete")
    );
    assert!(
        !records::delete_record(&pool, id, "orders", "3")
            .await
            .expect("delete again")
    );
    assert_eq!(
        records::get_record(&pool, id, "orders", "3")
            .await
            .expect("get"),
        None
    );

    // A resource without a counter row starts at 1; a missing project fails.
    assert_eq!(
        records::allocate_increment_key(&pool, id, "coupons")
            .await
            .expect("allocate"),
        1
    );
    assert_eq!(
        records::allocate_increment_key(&pool, id, "coupons")
            .await
            .expect("allocate"),
        2
    );
    assert!(matches!(
        records::allocate_increment_key(&pool, "missing", "coupons").await,
        Err(StorageError::ProjectNotFound(_))
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn seed_reset_restores_seed_rows(pool: PgPool) {
    let project = projects::create_project(&pool, new_project("proj00000006"))
        .await
        .expect("created");
    let id = &project.id;

    records::delete_record(&pool, id, "orders", "1")
        .await
        .expect("delete seed");
    records::update_record(
        &pool,
        id,
        "customers",
        "1",
        data(json!({
            "id": 1, "name": "Changed", "email": "changed@example.com"
        })),
    )
    .await
    .expect("update seed");
    records::create_record(
        &pool,
        id,
        "orders",
        "3",
        data(json!({
            "id": 3, "customer_id": 1, "status": "paid", "total": 5
        })),
    )
    .await
    .expect("extra record");
    assert_eq!(
        records::allocate_increment_key(&pool, id, "customers")
            .await
            .expect("allocate"),
        3
    );

    let counts = projects::seed_reset(&pool, id).await.expect("reset");
    let mut expected = BTreeMap::new();
    expected.insert("customers".to_owned(), 2);
    expected.insert("orders".to_owned(), 2);
    assert_eq!(counts, expected);

    assert_eq!(
        records::count_records(&pool, id, "orders")
            .await
            .expect("count"),
        2
    );
    let restored = records::get_record(&pool, id, "customers", "1")
        .await
        .expect("get")
        .expect("seed restored");
    assert_eq!(restored.data.get("name"), Some(&json!("Ava Mercer")));
    assert_eq!(
        records::get_record(&pool, id, "orders", "1")
            .await
            .expect("get")
            .expect("order restored")
            .data
            .get("status"),
        Some(&json!("paid"))
    );
    assert_eq!(
        records::get_record(&pool, id, "orders", "3")
            .await
            .expect("get"),
        None
    );
    // Counters reset to follow the seed's highest key.
    assert_eq!(
        records::allocate_increment_key(&pool, id, "customers")
            .await
            .expect("allocate"),
        3
    );
    assert!(matches!(
        projects::seed_reset(&pool, "missing").await,
        Err(StorageError::ProjectNotFound(_))
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn blueprint_versions_are_append_only_and_rollback_is_atomic(pool: PgPool) {
    let project = projects::create_project(&pool, new_project("proj00000007"))
        .await
        .expect("created");
    let id = &project.id;

    // Records must survive version changes untouched.
    records::create_record(
        &pool,
        id,
        "orders",
        "3",
        data(json!({
            "id": 3, "customer_id": 1, "status": "paid", "total": 5
        })),
    )
    .await
    .expect("record");

    let v2 = versions::create_version(
        &pool,
        id,
        Some(1),
        blueprint_v2(),
        VersionAuthor::UserEdit,
        "Rename project",
    )
    .await
    .expect("version 2");
    assert_eq!(v2.version, 2);
    assert_eq!(v2.parent_version, Some(1));
    assert_eq!(v2.created_by, VersionAuthor::UserEdit);
    assert_eq!(v2.change_summary, "Rename project");
    assert_eq!(v2.blueprint.name, "Shop API v2");

    let current = projects::get_project(&pool, id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(current.current_version, 2);
    assert_eq!(
        versions::get_current_blueprint(&pool, id)
            .await
            .expect("current")
            .expect("exists")
            .blueprint,
        blueprint_v2()
    );

    // Optimistic concurrency: a stale parent is rejected without writing.
    assert!(matches!(
        versions::create_version(
            &pool,
            id,
            Some(1),
            blueprint(),
            VersionAuthor::AiRevision,
            "Stale"
        )
        .await,
        Err(StorageError::VersionConflict {
            expected: 1,
            actual: 2
        })
    ));
    assert_eq!(
        projects::get_project(&pool, id)
            .await
            .expect("get")
            .expect("exists")
            .current_version,
        2
    );

    // Invalid blueprints never reach the table.
    let mut invalid = blueprint();
    invalid.name = String::new();
    assert!(matches!(
        versions::create_version(&pool, id, Some(2), invalid, VersionAuthor::UserEdit, "Bad").await,
        Err(StorageError::Validation(_))
    ));

    let rolled_back = versions::rollback_to_version(&pool, id, 1, None)
        .await
        .expect("rollback");
    assert_eq!(rolled_back.version, 3);
    assert_eq!(rolled_back.parent_version, Some(1));
    assert_eq!(rolled_back.created_by, VersionAuthor::Rollback);
    assert_eq!(rolled_back.change_summary, "Rollback to version 1");
    assert_eq!(rolled_back.blueprint, blueprint());
    assert_eq!(
        projects::get_project(&pool, id)
            .await
            .expect("get")
            .expect("exists")
            .current_version,
        3
    );
    // Rollback copies the blueprint but never rewrites records.
    assert_eq!(
        records::count_records(&pool, id, "orders")
            .await
            .expect("count"),
        3
    );
    assert_eq!(
        records::get_record(&pool, id, "orders", "3")
            .await
            .expect("get")
            .expect("record survives")
            .data
            .get("status"),
        Some(&json!("paid"))
    );

    // A missing target fails atomically: no version row, head unchanged.
    assert!(matches!(
        versions::rollback_to_version(&pool, id, 99, None).await,
        Err(StorageError::VersionNotFound { version: 99, .. })
    ));
    assert_eq!(
        projects::get_project(&pool, id)
            .await
            .expect("get")
            .expect("exists")
            .current_version,
        3
    );
    assert!(matches!(
        versions::rollback_to_version(&pool, "missing", 1, None).await,
        Err(StorageError::ProjectNotFound(_))
    ));

    let rolled_back_again = versions::rollback_to_version(&pool, id, 2, Some("Restore v2 layout"))
        .await
        .expect("rollback to v2");
    assert_eq!(rolled_back_again.version, 4);
    assert_eq!(rolled_back_again.parent_version, Some(2));
    assert_eq!(rolled_back_again.change_summary, "Restore v2 layout");
    assert_eq!(rolled_back_again.blueprint, blueprint_v2());

    let history = versions::list_versions(&pool, id).await.expect("history");
    let summary: Vec<(i32, Option<i32>, VersionAuthor)> = history
        .iter()
        .map(|entry| (entry.version, entry.parent_version, entry.created_by))
        .collect();
    assert_eq!(
        summary,
        vec![
            (4, Some(2), VersionAuthor::Rollback),
            (3, Some(1), VersionAuthor::Rollback),
            (2, Some(1), VersionAuthor::UserEdit),
            (1, None, VersionAuthor::Import),
        ]
    );
    assert_eq!(
        versions::get_version(&pool, id, 2)
            .await
            .expect("get")
            .expect("v2 exists")
            .blueprint,
        blueprint_v2()
    );
    assert_eq!(
        versions::get_version(&pool, id, 99).await.expect("get"),
        None
    );
    assert_eq!(
        versions::get_current_blueprint(&pool, "missing")
            .await
            .expect("current"),
        None
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn blueprint_version_rows_cannot_be_updated(pool: PgPool) {
    let project = projects::create_project(&pool, new_project("proj00000008"))
        .await
        .expect("created");

    let result = sqlx::query(
        "UPDATE blueprint_versions SET change_summary = 'tampered' WHERE project_id = $1",
    )
    .bind(&project.id)
    .execute(&pool)
    .await;
    let error = result.expect_err("update trigger must reject writes");
    assert!(
        error.to_string().contains("immutable"),
        "unexpected error: {error}"
    );

    let stored = versions::get_version(&pool, &project.id, 1)
        .await
        .expect("get")
        .expect("v1 exists");
    assert_eq!(stored.change_summary, "Initial version");
}

#[sqlx::test(migrations = "./migrations")]
async fn request_log_insert_query_and_prune(pool: PgPool) {
    let project = projects::create_project(&pool, new_project("proj00000009"))
        .await
        .expect("created");
    let id = &project.id;

    let mut ids = Vec::new();
    for index in 1..=5u16 {
        let log_id = logs::insert_request_log(&pool, &sample_log(id, index))
            .await
            .expect("insert log");
        ids.push(log_id);
    }
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));

    let newest = logs::list_request_logs(&pool, id, None, None)
        .await
        .expect("list");
    assert_eq!(newest.len(), 5);
    let returned_ids: Vec<i64> = newest.iter().map(|entry| entry.id).collect();
    assert_eq!(returned_ids, vec![ids[4], ids[3], ids[2], ids[1], ids[0]]);
    assert_eq!(newest[0].method, HttpMethod::Get);
    assert_eq!(newest[0].status, 205);
    assert_eq!(newest[0].duration_ms, 15);
    assert_eq!(newest[0].simulated_delay_ms, 1500);
    assert_eq!(newest[0].chaos, vec![ChaosEffect::Delay]);
    assert_eq!(newest[0].origin, Origin::External);
    assert_eq!(newest[0].endpoint_id.as_deref(), Some("orders.list"));

    let page = logs::list_request_logs(&pool, id, Some(2), None)
        .await
        .expect("page");
    let page_ids: Vec<i64> = page.iter().map(|entry| entry.id).collect();
    assert_eq!(page_ids, vec![ids[4], ids[3]]);

    let older = logs::list_request_logs(&pool, id, Some(10), Some(ids[2]))
        .await
        .expect("older page");
    let older_ids: Vec<i64> = older.iter().map(|entry| entry.id).collect();
    assert_eq!(older_ids, vec![ids[1], ids[0]]);

    // Limits clamp to 1..=500.
    assert_eq!(
        logs::list_request_logs(&pool, id, Some(0), None)
            .await
            .expect("clamped low")
            .len(),
        1
    );
    assert_eq!(
        logs::list_request_logs(&pool, id, Some(10_000), None)
            .await
            .expect("clamped high")
            .len(),
        5
    );

    let detail = logs::get_request_log(&pool, id, ids[0])
        .await
        .expect("detail")
        .expect("log exists");
    assert_eq!(detail.id, ids[0]);
    assert_eq!(detail.query.as_deref(), Some("page=1&limit=20"));
    assert_eq!(detail.client_ip_hash.as_deref(), Some("0123456789abcdef"));
    assert_eq!(
        detail.request_headers.get("authorization"),
        Some(&json!("[REDACTED]"))
    );
    assert_eq!(detail.request_body, None);
    assert_eq!(detail.response_body.as_deref(), Some("{\"index\":1}"));
    assert_eq!(detail.response_size_bytes, 129);
    assert_eq!(
        logs::get_request_log(&pool, "other", ids[0])
            .await
            .expect("detail"),
        None
    );

    assert!(matches!(
        logs::insert_request_log(&pool, &sample_log("missing", 1)).await,
        Err(StorageError::ProjectNotFound(_))
    ));

    assert_eq!(
        logs::prune_request_logs(&pool, id, DEFAULT_LOG_RETENTION)
            .await
            .expect("prune"),
        0
    );
    assert_eq!(
        logs::prune_request_logs(&pool, id, 2).await.expect("prune"),
        3
    );
    assert_eq!(logs::count_request_logs(&pool, id).await.expect("count"), 2);
    let remaining = logs::list_request_logs(&pool, id, None, None)
        .await
        .expect("list");
    let remaining_ids: Vec<i64> = remaining.iter().map(|entry| entry.id).collect();
    assert_eq!(remaining_ids, vec![ids[4], ids[3]]);

    assert_eq!(
        logs::prune_request_logs(&pool, id, 0)
            .await
            .expect("prune all"),
        2
    );
    assert_eq!(logs::count_request_logs(&pool, id).await.expect("count"), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn sweep_expired_projects_deletes_only_expired(pool: PgPool) {
    let mut expired = new_project("proj00000010");
    expired.ttl = Duration::seconds(-60);
    let expired_project = projects::create_project(&pool, expired)
        .await
        .expect("expired project created");
    let live_project = projects::create_project(&pool, new_project("proj00000011"))
        .await
        .expect("live project created");

    let now = OffsetDateTime::now_utc();
    assert_eq!(
        projects::sweep_expired_projects(&pool, now)
            .await
            .expect("sweep"),
        1
    );
    assert_eq!(
        projects::get_project(&pool, &expired_project.id)
            .await
            .expect("get"),
        None
    );
    assert_eq!(
        versions::get_version(&pool, &expired_project.id, 1)
            .await
            .expect("version"),
        None
    );
    assert_eq!(
        records::count_records(&pool, &expired_project.id, "orders")
            .await
            .expect("count"),
        0
    );
    assert!(
        projects::get_project(&pool, &live_project.id)
            .await
            .expect("get")
            .is_some()
    );
    assert_eq!(
        projects::sweep_expired_projects(&pool, now)
            .await
            .expect("sweep"),
        0
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn chaos_state_round_trip(pool: PgPool) {
    let project = projects::create_project(&pool, new_project("proj00000012"))
        .await
        .expect("created");
    let id = &project.id;

    let delay = EndpointChaos {
        require_auth: false,
        delay_ms: 1500,
        force_status: None,
    };
    let updated = projects::set_endpoint_chaos(&pool, id, "orders.list", delay)
        .await
        .expect("set chaos")
        .expect("project exists");
    assert_eq!(updated.chaos.len(), 1);
    assert_eq!(updated.chaos.get("orders.list"), Some(&delay));

    let failure = EndpointChaos {
        require_auth: true,
        delay_ms: 0,
        force_status: Some(500),
    };
    let updated = projects::set_endpoint_chaos(&pool, id, "orders.create", failure)
        .await
        .expect("set chaos")
        .expect("project exists");
    assert_eq!(updated.chaos.len(), 2);
    let stored = projects::get_project(&pool, id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(stored.chaos.get("orders.create"), Some(&failure));

    // An inactive toggle removes the endpoint entry instead of storing zeros.
    let updated = projects::set_endpoint_chaos(&pool, id, "orders.list", EndpointChaos::default())
        .await
        .expect("clear toggle")
        .expect("project exists");
    assert_eq!(updated.chaos.len(), 1);
    assert_eq!(updated.chaos.get("orders.list"), None);

    assert!(matches!(
        projects::set_endpoint_chaos(
            &pool,
            id,
            "orders.list",
            EndpointChaos {
                delay_ms: 250,
                ..EndpointChaos::default()
            }
        )
        .await,
        Err(StorageError::InvalidInput(_))
    ));
    assert!(
        projects::set_endpoint_chaos(&pool, "missing", "orders.list", delay)
            .await
            .expect("set chaos")
            .is_none()
    );

    assert!(projects::clear_chaos(&pool, id).await.expect("clear"));
    assert!(
        projects::get_project(&pool, id)
            .await
            .expect("get")
            .expect("exists")
            .chaos
            .is_empty()
    );
    assert!(
        !projects::clear_chaos(&pool, "missing")
            .await
            .expect("clear")
    );
}
