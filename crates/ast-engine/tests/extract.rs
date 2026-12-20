use ast_engine::{scan_files, scan_source};
use core_types::{FieldType, HttpMethod};

#[test]
fn extracts_fetch_and_axios_calls_from_typescript() {
    let report = scan_source("src/api.ts", include_str!("fixtures/api.ts"));
    let routes: Vec<(HttpMethod, &str)> = report
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.method, endpoint.path.as_str()))
        .collect();

    assert!(routes.contains(&(HttpMethod::Get, "/api/users")));
    assert!(routes.contains(&(HttpMethod::Post, "/api/users")));
    assert!(routes.contains(&(HttpMethod::Get, "/api/v1/users/{userId}")));
    assert!(routes.contains(&(HttpMethod::Patch, "/api/users/{id}")));
    assert!(routes.contains(&(HttpMethod::Delete, "/api/users/{id}")));
    assert!(routes.contains(&(HttpMethod::Post, "/api/orders")));
    assert!(routes.contains(&(HttpMethod::Get, "/api/items")));

    // Repeated identical routes are deduplicated.
    assert_eq!(
        report
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.method == HttpMethod::Get && endpoint.path == "/api/users")
            .count(),
        1
    );

    // Query strings are stripped from paths.
    let items = report
        .endpoints
        .iter()
        .find(|endpoint| endpoint.path == "/api/items")
        .expect("items route");
    assert_eq!(items.raw_url, "'/api/items?page=1'");

    // Runtime-built URLs are reported instead of guessed.
    assert_eq!(report.unresolved.len(), 1);
    assert_eq!(report.unresolved[0].file, "src/api.ts");
    assert!(report.unresolved[0].reason.contains("runtime"));
    assert!(report.unresolved[0].raw.contains("buildUrl"));

    // Line numbers are 1-based and point at the call expression.
    let list = report
        .endpoints
        .iter()
        .find(|endpoint| endpoint.method == HttpMethod::Get && endpoint.path == "/api/users")
        .expect("list route");
    assert_eq!(list.line, 25);
    assert_eq!(list.file, "src/api.ts");
    assert_eq!(report.files_scanned, 1);
}

#[test]
fn extracts_interfaces_type_aliases_and_enums() {
    let report = scan_source("src/api.ts", include_str!("fixtures/api.ts"));
    let user = report
        .types
        .iter()
        .find(|ty| ty.name == "User")
        .expect("User interface");
    let fields: Vec<(&str, FieldType, bool, bool, Vec<String>)> = user
        .fields
        .iter()
        .map(|field| {
            (
                field.name.as_str(),
                field.ty,
                field.optional,
                field.nullable,
                field.enum_values.clone(),
            )
        })
        .collect();
    assert_eq!(fields.len(), 8);
    assert_eq!(fields[0], ("id", FieldType::Number, false, false, vec![]));
    assert_eq!(fields[1], ("email", FieldType::Email, false, false, vec![]));
    assert_eq!(
        fields[2],
        ("website_url", FieldType::Url, true, false, vec![])
    );
    assert_eq!(
        fields[3],
        (
            "role",
            FieldType::Enum,
            false,
            false,
            vec!["admin".to_owned(), "member".to_owned(), "guest".to_owned()]
        )
    );
    assert_eq!(
        fields[4],
        ("createdAt", FieldType::Datetime, false, false, vec![])
    );
    assert_eq!(fields[5], ("bio", FieldType::String, false, true, vec![]));
    assert_eq!(
        fields[6],
        ("active", FieldType::Boolean, false, false, vec![])
    );
    assert_eq!(
        fields[7],
        ("settings", FieldType::Json, false, false, vec![])
    );
    assert_eq!(user.line, 5);

    let order = report
        .types
        .iter()
        .find(|ty| ty.name == "Order")
        .expect("Order type alias");
    assert!(order.fields.iter().any(|field| {
        field.name == "status"
            && field.ty == FieldType::Enum
            && field.enum_values == vec!["pending".to_owned(), "paid".to_owned()]
    }));
    assert!(
        order
            .fields
            .iter()
            .any(|field| field.name == "note" && field.optional)
    );
    assert_eq!(order.line, 16);
}

#[test]
fn extracts_calls_from_tsx_components() {
    let report = scan_source(
        "src/ProductList.tsx",
        include_str!("fixtures/component.tsx"),
    );
    let routes: Vec<(HttpMethod, &str)> = report
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.method, endpoint.path.as_str()))
        .collect();
    assert_eq!(
        routes,
        vec![
            (HttpMethod::Get, "/api/products"),
            (HttpMethod::Delete, "/api/products/{id}")
        ]
    );
    assert!(report.unresolved.is_empty());
}

#[test]
fn extracts_calls_from_javascript() {
    let report = scan_source("src/legacy.js", include_str!("fixtures/legacy.js"));
    let routes: Vec<(HttpMethod, &str)> = report
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.method, endpoint.path.as_str()))
        .collect();
    assert_eq!(
        routes,
        vec![
            (HttpMethod::Put, "/api/legacy"),
            (HttpMethod::Post, "/api/legacy")
        ]
    );
}

#[test]
fn extracts_script_blocks_from_svelte_with_line_offsets() {
    let report = scan_source("src/Widget.svelte", include_str!("fixtures/Widget.svelte"));
    assert_eq!(report.files_scanned, 1);
    let routes: Vec<(HttpMethod, &str, u32)> = report
        .endpoints
        .iter()
        .map(|endpoint| (endpoint.method, endpoint.path.as_str(), endpoint.line))
        .collect();
    assert!(routes.contains(&(HttpMethod::Get, "/widgets-api/items/{id}", 6)));
    assert!(routes.contains(&(HttpMethod::Post, "/widgets", 9)));
    let widget = report
        .types
        .iter()
        .find(|ty| ty.name == "Widget")
        .expect("Widget interface");
    assert_eq!(widget.line, 3);
    assert_eq!(widget.fields.len(), 3);
    assert!(
        widget
            .fields
            .iter()
            .any(|field| field.name == "price" && field.optional)
    );
}

#[test]
fn scan_files_deduplicates_across_files() {
    let api = include_str!("fixtures/api.ts").to_owned();
    let widget = include_str!("fixtures/Widget.svelte").to_owned();
    let files = vec![
        ("src/api.ts".to_owned(), api.clone()),
        ("src/Widget.svelte".to_owned(), widget.clone()),
        ("src/copy.ts".to_owned(), api),
    ];
    let report = scan_files(&files);
    assert_eq!(report.files_scanned, 3);
    assert!(report.verified_items() > 10);
    let user_count = report
        .endpoints
        .iter()
        .filter(|endpoint| endpoint.method == HttpMethod::Get && endpoint.path == "/api/users")
        .count();
    assert_eq!(user_count, 1);
    assert_eq!(
        report.types.iter().filter(|ty| ty.name == "User").count(),
        1
    );
    assert_eq!(report.unresolved.len(), 2);
}

#[test]
fn unsupported_files_produce_empty_reports() {
    let report = scan_source("README.md", "# hello");
    assert!(report.endpoints.is_empty());
    assert!(report.types.is_empty());
    assert_eq!(report.files_scanned, 0);
}
