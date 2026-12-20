mod common;

use common::{valid_blueprint, valid_blueprint_json};
use core_types::{
    ExportFormat, ProjectBlueprint, openapi_json, openapi_yaml, postgres_ddl, prisma_schema,
    to_yaml, typescript,
};
use serde_json::{Value, json};

fn auth_blueprint() -> ProjectBlueprint {
    let mut value = valid_blueprint_json();
    value["auth"]["enabled"] = json!(true);
    value["endpoints"][0]["auth_required"] = json!(true);
    serde_json::from_value(value).expect("auth blueprint")
}

#[test]
fn openapi_json_describes_operations_and_components() {
    let blueprint = valid_blueprint();
    let spec = openapi_json(&blueprint);
    assert_eq!(spec["openapi"], json!("3.1.0"));
    assert_eq!(spec["info"]["title"], json!("Shop API"));
    assert_eq!(spec["info"]["version"], json!("1.0.0"));

    let paths = spec["paths"].as_object().expect("paths");
    assert!(paths.contains_key("/customers"));
    assert!(paths.contains_key("/customers/{id}"));
    assert!(paths.contains_key("/orders/{id}"));
    assert!(paths.contains_key("/health"));

    let list = &paths["/orders"]["get"];
    assert_eq!(list["operationId"], json!("orders.list"));
    assert!(
        list["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["data"]
            .is_object()
    );
    let params = list["parameters"].as_array().expect("parameters");
    assert!(
        params
            .iter()
            .any(|param| param["name"] == "page" && param["in"] == "query")
    );
    assert!(params.iter().any(|param| param["name"] == "sort"));

    let create = &paths["/orders"]["post"];
    assert_eq!(create["operationId"], json!("orders.create"));
    assert_eq!(
        create["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        json!("#/components/schemas/OrdersCreate")
    );
    assert!(create["responses"]["201"]["headers"]["Location"].is_object());
    assert!(
        create["responses"]["422"]["content"]["application/problem+json"]["schema"]["$ref"]
            .is_string()
    );

    let get = &paths["/orders/{id}"]["get"];
    let id_param = get["parameters"]
        .as_array()
        .expect("parameters")
        .iter()
        .find(|param| param["name"] == "id")
        .expect("id parameter");
    assert_eq!(id_param["in"], json!("path"));
    assert_eq!(id_param["schema"]["type"], json!("integer"));

    let delete = &paths["/orders/{id}"]["delete"];
    assert_eq!(delete["responses"]["204"]["description"], json!("Deleted"));
    assert!(delete["responses"]["409"].is_object());

    let schemas = spec["components"]["schemas"].as_object().expect("schemas");
    for name in [
        "Customers",
        "CustomersCreate",
        "CustomersUpdate",
        "Orders",
        "OrdersCreate",
        "OrdersUpdate",
        "ListEnvelope",
        "ListMeta",
        "Problem",
    ] {
        assert!(schemas.contains_key(name), "missing schema {name}");
    }
    let orders = &schemas["Orders"];
    assert_eq!(
        orders["properties"]["status"]["enum"],
        json!(["pending", "paid", "shipped"])
    );
    assert_eq!(orders["properties"]["total"]["minimum"], json!(0.0));
    assert_eq!(
        orders["properties"]["notes"]["type"],
        json!(["string", "null"])
    );
    assert_eq!(orders["properties"]["id"]["readOnly"], json!(true));
    assert_eq!(
        orders["required"],
        json!(["id", "customer_id", "status", "total"])
    );
    assert!(schemas["OrdersCreate"]["properties"].get("id").is_none());
    assert!(schemas["OrdersUpdate"].get("required").is_none());
    assert!(spec["components"].get("securitySchemes").is_none());
}

#[test]
fn openapi_json_adds_bearer_security_when_auth_enabled() {
    let blueprint = auth_blueprint();
    let spec = openapi_json(&blueprint);
    assert_eq!(
        spec["components"]["securitySchemes"]["bearerAuth"]["scheme"],
        json!("bearer")
    );
    let paths = spec["paths"].as_object().expect("paths");
    assert_eq!(
        paths["/customers"]["get"]["security"],
        json!([{ "bearerAuth": [] }])
    );
    assert_eq!(paths["/orders"]["get"]["security"], json!([]));
    assert!(paths["/customers"]["get"]["responses"]["401"].is_object());
}

#[test]
fn openapi_yaml_is_deterministic_block_yaml() {
    let blueprint = valid_blueprint();
    let yaml = openapi_yaml(&blueprint);
    assert_eq!(yaml, openapi_yaml(&blueprint));
    assert!(yaml.starts_with("openapi: 3.1.0\n"), "{yaml:.200}");
    assert!(yaml.contains("\ninfo:\n  title: Shop API\n  version: 1.0.0\n"));
    assert!(yaml.contains("\npaths:\n"));
    assert!(yaml.contains("  /customers:\n"));
    assert!(yaml.contains("\"200\":\n"));
    assert!(yaml.contains("$ref: \"#/components/schemas/Orders\""));
    assert!(yaml.contains("application/json:\n"));
    assert!(yaml.contains("application/problem+json:\n"));
    assert!(yaml.contains("- name: page\n"));
    assert!(!yaml.contains('\t'));
}

#[test]
fn yaml_serializer_handles_scalars_and_empty_containers() {
    let value = json!({
        "plain": "hello world",
        "quoted": "yes",
        "numeric_string": "200",
        "with_colon": "a: b",
        "empty_object": {},
        "empty_array": [],
        "flag": true,
        "nothing": null,
        "count": 3,
        "list": [1, "two", { "nested": [true] }]
    });
    let yaml = to_yaml(&value);
    assert!(yaml.contains("plain: hello world\n"));
    assert!(yaml.contains("quoted: \"yes\"\n"));
    assert!(yaml.contains("numeric_string: \"200\"\n"));
    assert!(yaml.contains("with_colon: \"a: b\"\n"));
    assert!(yaml.contains("empty_object: {}\n"));
    assert!(yaml.contains("empty_array: []\n"));
    assert!(yaml.contains("flag: true\n"));
    assert!(yaml.contains("nothing: null\n"));
    assert!(yaml.contains("count: 3\n"));
    assert!(yaml.contains("list:\n  - 1\n  - two\n  - nested:\n      - true\n"));
}

#[test]
fn postgres_ddl_emits_tables_in_dependency_order_with_constraints() {
    let blueprint = valid_blueprint();
    let ddl = postgres_ddl(&blueprint);
    let customers_at = ddl.find("CREATE TABLE customers").expect("customers table");
    let orders_at = ddl.find("CREATE TABLE orders").expect("orders table");
    assert!(customers_at < orders_at, "{ddl}");
    assert!(ddl.contains("id INTEGER GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY"));
    assert!(ddl.contains("name VARCHAR(80) NOT NULL"));
    assert!(ddl.contains("email VARCHAR(320) NOT NULL UNIQUE"));
    assert!(ddl.contains("created_at TIMESTAMPTZ"));
    assert!(ddl.contains("customer_id INTEGER NOT NULL REFERENCES customers(id)"));
    assert!(ddl.contains("status TEXT NOT NULL CHECK (status IN ('pending', 'paid', 'shipped'))"));
    assert!(ddl.contains("total DOUBLE PRECISION NOT NULL CHECK (total >= 0)"));
    assert!(ddl.contains("notes TEXT"));
}

#[test]
fn postgres_ddl_reorders_resources_for_foreign_keys() {
    let mut value = valid_blueprint_json();
    value["resources"]
        .as_array_mut()
        .expect("resources")
        .reverse();
    let blueprint: ProjectBlueprint = serde_json::from_value(value).expect("deserializes");
    let ddl = postgres_ddl(&blueprint);
    let customers_at = ddl.find("CREATE TABLE customers").expect("customers table");
    let orders_at = ddl.find("CREATE TABLE orders").expect("orders table");
    assert!(customers_at < orders_at, "{ddl}");
}

#[test]
fn prisma_schema_has_models_enums_and_relations() {
    let blueprint = valid_blueprint();
    let schema = prisma_schema(&blueprint);
    assert!(schema.contains("datasource db {\n  provider = \"postgresql\""));
    assert!(schema.contains("model Customers {"));
    assert!(schema.contains("model Orders {"));
    assert!(schema.contains("enum OrdersStatus {\n  pending\n  paid\n  shipped\n}"));
    assert!(schema.contains("id Int @id @default(autoincrement())"));
    assert!(schema.contains("name String @db.VarChar(80)"));
    assert!(schema.contains("email String @unique"));
    assert!(schema.contains("createdAt DateTime? @map(\"created_at\")"));
    assert!(schema.contains("customerId Int @map(\"customer_id\")"));
    assert!(schema.contains(
        "customer Customers @relation(\"customer_id\", fields: [customerId], references: [id])"
    ));
    assert!(schema.contains("ordersCustomerId Orders[] @relation(\"customer_id\")"));
    assert!(schema.contains("status OrdersStatus"));
    assert!(schema.contains("notes String?"));
    assert!(schema.contains("@@map(\"customers\")"));
    assert!(schema.contains("@@map(\"orders\")"));
}

#[test]
fn typescript_export_has_interfaces_and_client_signatures() {
    let blueprint = valid_blueprint();
    let ts = typescript(&blueprint);
    assert!(ts.contains("export interface Customers {\n  id: number;\n  name: string;\n  email: string;\n  created_at: string;\n}"));
    assert!(ts.contains("export interface Orders {\n  id: number;\n  customer_id: number;\n  status: \"pending\" | \"paid\" | \"shipped\";\n  total: number;\n  notes: string | null;\n}"));
    assert!(ts.contains("export interface OrdersCreate {\n  customer_id: number;\n  status: \"pending\" | \"paid\" | \"shipped\";\n  total: number;\n  notes?: string | null;\n}"));
    assert!(ts.contains("export interface OrdersUpdate {\n  customer_id?: number;\n  status?: \"pending\" | \"paid\" | \"shipped\";\n  total?: number;\n  notes?: string | null;\n}"));
    assert!(ts.contains("export interface ListResponse<T>"));
    assert!(ts.contains("export interface Problem"));
    assert!(ts.contains("export interface ListQuery"));
    assert!(ts.contains("ordersList(query?: ListQuery): Promise<ListResponse<Orders>>;"));
    assert!(ts.contains("ordersGet(id: number): Promise<Orders>;"));
    assert!(ts.contains("ordersCreate(body: OrdersCreate): Promise<Orders>;"));
    assert!(ts.contains("ordersReplace(id: number, body: OrdersCreate): Promise<Orders>;"));
    assert!(ts.contains("ordersUpdate(id: number, body: OrdersUpdate): Promise<Orders>;"));
    assert!(ts.contains("ordersDelete(id: number): Promise<void>;"));
    assert!(ts.contains("customHealth(): Promise<unknown>;"));
    assert!(!ts.contains("id: number;\n  id:"));
}

#[test]
fn export_format_slugs_map_to_filenames_and_content() {
    let blueprint = valid_blueprint();
    let cases = [
        ("openapi-json", "openapi.json"),
        ("openapi.json", "openapi.json"),
        ("openapi-yaml", "openapi.yaml"),
        ("openapi.yaml", "openapi.yaml"),
        ("sql", "schema.sql"),
        ("schema.sql", "schema.sql"),
        ("prisma", "schema.prisma"),
        ("schema.prisma", "schema.prisma"),
        ("typescript", "types.ts"),
        ("types.ts", "types.ts"),
    ];
    for (slug, filename) in cases {
        let format = ExportFormat::from_slug(slug).unwrap_or_else(|| panic!("slug {slug}"));
        assert_eq!(format.filename(), filename);
        assert!(!format.render(&blueprint).is_empty());
        assert!(!format.content_type().is_empty());
    }
    assert_eq!(ExportFormat::from_slug("xml"), None);
}

#[test]
fn openapi_json_is_valid_json_for_auth_blueprint() {
    let spec: Value = serde_json::from_str(&ExportFormat::OpenapiJson.render(&auth_blueprint()))
        .expect("valid JSON");
    assert_eq!(spec["openapi"], json!("3.1.0"));
}
