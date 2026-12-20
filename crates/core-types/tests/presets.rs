use core_types::{FieldType, PRESET_SLUGS, list_presets, load_preset, resolve_preset_slug};

#[test]
fn every_preset_loads_and_validates() {
    for slug in PRESET_SLUGS {
        let blueprint = load_preset(slug).unwrap_or_else(|| panic!("preset {slug} loads"));
        blueprint
            .validate()
            .unwrap_or_else(|errors| panic!("preset {slug} invalid: {errors:?}"));
        assert!(blueprint.name.len() <= 80);
        assert!(blueprint.resources.len() >= 4, "{slug}");
        assert!(blueprint.screens.len() >= 2, "{slug}");
        assert_eq!(blueprint.source.kind, core_types::SourceKind::Preset);
        assert_eq!(blueprint.schema_version, 1);
    }
}

#[test]
fn aliases_resolve_to_canonical_slugs() {
    assert_eq!(resolve_preset_slug("ecommerce"), Some("ecommerce"));
    assert_eq!(
        resolve_preset_slug("ecommerce-storefront"),
        Some("ecommerce")
    );
    assert_eq!(resolve_preset_slug("pos"), Some("pos"));
    assert_eq!(resolve_preset_slug("pos-cashier"), Some("pos"));
    assert_eq!(resolve_preset_slug("booking"), Some("booking"));
    assert_eq!(resolve_preset_slug("court-booking"), Some("booking"));
    assert_eq!(resolve_preset_slug("unknown"), None);
    assert!(load_preset("court-booking").is_some());
    assert!(load_preset("nope").is_none());
}

#[test]
fn list_presets_returns_stable_summaries() {
    let presets = list_presets();
    assert_eq!(presets.len(), 3);
    let slugs: Vec<&str> = presets.iter().map(|preset| preset.slug.as_str()).collect();
    assert_eq!(slugs, vec!["ecommerce", "pos", "booking"]);
    let names: Vec<&str> = presets.iter().map(|preset| preset.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "E-Commerce Storefront",
            "POS Cashier Dashboard",
            "Sports Court Booking System"
        ]
    );
    for preset in &presets {
        assert!(!preset.description.is_empty());
        assert!(preset.resources >= 4);
        assert_eq!(preset.endpoints, preset.resources * 6);
    }
}

#[test]
fn preset_seed_data_is_realistic_and_consistent() {
    for slug in PRESET_SLUGS {
        let blueprint = load_preset(slug).expect("preset loads");
        for resource in &blueprint.resources {
            assert!(
                resource.seed.len() >= 3,
                "{slug}.{} needs at least 3 seed rows",
                resource.name
            );
            for row in &resource.seed {
                let rendered = serde_json::to_string(row)
                    .expect("row serializes")
                    .to_ascii_lowercase();
                assert!(
                    !rendered.contains("lorem ipsum"),
                    "{slug}.{}",
                    resource.name
                );
                assert!(
                    !rendered.contains("placeholder"),
                    "{slug}.{}",
                    resource.name
                );
                for field in &resource.fields {
                    if field.ty == FieldType::Email
                        && let Some(email) = row.get(&field.name).and_then(|value| value.as_str())
                    {
                        assert!(
                            email.ends_with("@example.com") || email.ends_with("@example.org"),
                            "{slug}.{} email {email}",
                            resource.name
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn presets_are_well_documented_for_agents() {
    for slug in PRESET_SLUGS {
        let blueprint = load_preset(slug).expect("preset loads");
        for resource in &blueprint.resources {
            assert!(
                resource
                    .description
                    .as_deref()
                    .is_some_and(|text| !text.is_empty()),
                "{slug}.{} description",
                resource.name
            );
            for field in &resource.fields {
                assert!(
                    field
                        .description
                        .as_deref()
                        .is_some_and(|text| !text.is_empty()),
                    "{slug}.{}.{} description",
                    resource.name,
                    field.name
                );
                if matches!(field.name.as_str(), "status" | "type" | "role" | "state") {
                    assert_eq!(
                        field.ty,
                        FieldType::Enum,
                        "{slug}.{}.{} should be an enum",
                        resource.name,
                        field.name
                    );
                }
            }
        }
        for endpoint in &blueprint.endpoints {
            assert!(
                !endpoint.summary.trim().is_empty(),
                "{slug}.{} summary",
                endpoint.id
            );
        }
        for screen in &blueprint.screens {
            assert!(!screen.endpoint_ids.is_empty());
        }
    }
}

#[test]
fn pos_preset_requires_auth_on_writes() {
    let pos = load_preset("pos").expect("pos loads");
    assert!(pos.auth.enabled);
    for endpoint in &pos.endpoints {
        if matches!(
            endpoint.action,
            core_types::Action::Create
                | core_types::Action::Replace
                | core_types::Action::Update
                | core_types::Action::Delete
        ) {
            assert!(
                endpoint.auth_required,
                "{} should require auth",
                endpoint.id
            );
        }
    }
    let ecommerce = load_preset("ecommerce").expect("ecommerce loads");
    assert!(!ecommerce.auth.enabled);
}
