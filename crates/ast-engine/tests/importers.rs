use ast_engine::importers::ImportError;
use ast_engine::importers::openapi::import_openapi;
use ast_engine::importers::prisma::import_prisma;
use ast_engine::importers::sql::import_sql;
use core_types::{Action, FieldType, HttpMethod, IdStrategy};
use serde_json::json;

const SQL_SCHEMA: &str = r#"
CREATE TYPE order_status AS ENUM ('pending', 'paid', 'shipped', 'cancelled');

CREATE TABLE customers (
    id SERIAL PRIMARY KEY,
    name VARCHAR(80) NOT NULL,
    email VARCHAR(320) NOT NULL UNIQUE,
    tier VARCHAR(20) DEFAULT 'standard',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE products (
    id BIGSERIAL PRIMARY KEY,
    sku VARCHAR(32) NOT NULL UNIQUE,
    name TEXT NOT NULL,
    price NUMERIC(10, 2) NOT NULL,
    stock INTEGER NOT NULL DEFAULT 0,
    active BOOLEAN NOT NULL DEFAULT true
);

CREATE TABLE orders (
    id BIGSERIAL PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    status order_status NOT NULL DEFAULT 'pending',
    total NUMERIC(10, 2) NOT NULL,
    notes TEXT,
    created_at TIMESTAMP NOT NULL DEFAULT now(),
    CONSTRAINT orders_status_check CHECK (status IN ('pending', 'paid', 'shipped', 'cancelled'))
);

CREATE TABLE order_items (
    id BIGSERIAL PRIMARY KEY,
    order_id BIGINT NOT NULL,
    product_id BIGINT NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    unit_price NUMERIC(10, 2) NOT NULL,
    FOREIGN KEY (order_id) REFERENCES orders(id),
    FOREIGN KEY (product_id) REFERENCES products(id)
);

CREATE TABLE _internal_migrations (id INTEGER PRIMARY KEY);
"#;

#[test]
fn sql_import_maps_tables_columns_and_constraints() {
    let result = import_sql(SQL_SCHEMA).expect("sql imports");
    let blueprint = result.blueprint;
    blueprint.validate().expect("valid blueprint");
    let names: Vec<&str> = blueprint
        .resources
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["customers", "products", "orders", "order_items"]
    );
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("_internal_migrations"))
    );

    let customers = blueprint.resource("customers").expect("customers");
    assert_eq!(customers.id_strategy, IdStrategy::Increment);
    let id = customers.field("id").expect("id");
    assert!(id.read_only && id.unique && id.ty == FieldType::Integer);
    let name = customers.field("name").expect("name");
    assert_eq!(name.ty, FieldType::String);
    assert_eq!(name.max_length, Some(80));
    assert!(name.required);
    let email = customers.field("email").expect("email");
    assert!(email.unique && email.required);
    let tier = customers.field("tier").expect("tier");
    assert_eq!(tier.default, Some(json!("standard")));
    assert!(!tier.required);
    let created_at = customers.field("created_at").expect("created_at");
    assert_eq!(created_at.ty, FieldType::Datetime);
    assert!(created_at.read_only);

    let products = blueprint.resource("products").expect("products");
    assert_eq!(
        products.field("price").expect("price").ty,
        FieldType::Number
    );
    assert_eq!(
        products.field("active").expect("active").ty,
        FieldType::Boolean
    );
    assert_eq!(
        products.field("active").expect("active").default,
        Some(json!(true))
    );

    let orders = blueprint.resource("orders").expect("orders");
    let status = orders.field("status").expect("status");
    assert_eq!(status.ty, FieldType::Enum);
    assert_eq!(
        status.enum_values,
        vec!["pending", "paid", "shipped", "cancelled"]
    );
    let customer_id = orders.field("customer_id").expect("customer_id");
    let reference = customer_id.references.as_ref().expect("fk");
    assert_eq!(reference.resource, "customers");
    assert_eq!(reference.field, "id");
    assert!(orders.field("notes").expect("notes").nullable);

    let order_items = blueprint.resource("order_items").expect("order_items");
    assert_eq!(
        order_items
            .field("order_id")
            .expect("order_id")
            .references
            .as_ref()
            .expect("fk")
            .resource,
        "orders"
    );
    assert_eq!(
        order_items
            .field("product_id")
            .expect("product_id")
            .references
            .as_ref()
            .expect("fk")
            .resource,
        "products"
    );

    assert_eq!(blueprint.endpoints.len(), 4 * 6);
    let list = blueprint.endpoint("orders.list").expect("orders.list");
    assert_eq!(list.method, HttpMethod::Get);
    assert_eq!(list.path, "/orders");
    let get = blueprint.endpoint("orders.get").expect("orders.get");
    assert_eq!(get.path, "/orders/{id}");
    assert!(result.verified_items > 40);
}

#[test]
fn sql_import_reports_parse_and_empty_errors() {
    let error = import_sql("CREATE TABLE broken (id INTEGER").expect_err("parse error");
    assert!(matches!(error, ImportError::Parse { .. }), "{error:?}");
    let error = import_sql("   ").expect_err("empty");
    assert!(matches!(error, ImportError::Empty(_)));
    let error = import_sql("SELECT 1;").expect_err("no tables");
    assert!(matches!(error, ImportError::Empty(_)));
}

const PRISMA_SCHEMA: &str = r#"
generator client {
  provider = "prisma-client-js"
}

datasource db {
  provider = "postgresql"
  url      = env("DATABASE_URL")
}

enum Role {
  ADMIN
  MEMBER
  GUEST
}

model User {
  id        Int      @id @default(autoincrement())
  email     String    @unique
  fullName  String
  role      Role      @default(MEMBER)
  createdAt DateTime  @default(now())
  orders    Order[]
}

model Category {
  id       Int       @id @default(autoincrement())
  name     String
  products Product[]
}

model Product {
  id         String    @id @default(uuid())
  name       String
  price      Float
  inStock    Boolean   @default(true)
  categoryId Int       @map("category_id")
  category   Category  @relation(fields: [categoryId], references: [id])
}

model Order {
  id        Int       @id @default(autoincrement())
  userId    Int
  user      User      @relation(fields: [userId], references: [id])
  status    String    @default("pending")
  total     Decimal
  notes     String?
  placedAt  DateTime  @default(now())
  items     OrderItem[]
}

model OrderItem {
  id        Int     @id @default(autoincrement())
  orderId   Int
  order     Order   @relation(fields: [orderId], references: [id])
  productId String
  quantity  Int
  unitPrice Float

  @@index([orderId])
}
"#;

#[test]
fn prisma_import_maps_models_enums_and_relations() {
    let result = import_prisma(PRISMA_SCHEMA).expect("prisma imports");
    let blueprint = result.blueprint;
    blueprint.validate().expect("valid blueprint");
    let names: Vec<&str> = blueprint
        .resources
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["users", "categories", "products", "orders", "order_items"]
    );

    let users = blueprint.resource("users").expect("users");
    let id = users.field("id").expect("id");
    assert!(id.read_only && id.unique && id.ty == FieldType::Integer);
    assert!(users.field("email").expect("email").unique);
    let role = users.field("role").expect("role");
    assert_eq!(role.ty, FieldType::Enum);
    assert_eq!(role.enum_values, vec!["ADMIN", "MEMBER", "GUEST"]);
    assert_eq!(role.default, Some(json!("MEMBER")));
    assert!(users.field("created_at").expect("created_at").read_only);
    assert!(users.field("full_name").is_some());

    let products = blueprint.resource("products").expect("products");
    assert_eq!(products.id_strategy, IdStrategy::Uuid);
    assert_eq!(products.field("id").expect("id").ty, FieldType::Uuid);
    let category_id = products.field("category_id").expect("category_id");
    assert_eq!(
        category_id.references.as_ref().expect("fk").resource,
        "categories"
    );
    assert_eq!(
        products.field("in_stock").expect("in_stock").default,
        Some(json!(true))
    );

    let orders = blueprint.resource("orders").expect("orders");
    assert_eq!(
        orders
            .field("user_id")
            .expect("user_id")
            .references
            .as_ref()
            .expect("fk")
            .resource,
        "users"
    );
    assert!(orders.field("notes").expect("notes").nullable);
    assert_eq!(
        orders.field("status").expect("status").ty,
        FieldType::String
    );

    let items = blueprint.resource("order_items").expect("order_items");
    assert_eq!(
        items
            .field("order_id")
            .expect("order_id")
            .references
            .as_ref()
            .expect("fk")
            .resource,
        "orders"
    );
    assert_eq!(blueprint.endpoints.len(), 5 * 6);
}

#[test]
fn prisma_import_rejects_empty_and_unclosed_input() {
    assert!(matches!(import_prisma(""), Err(ImportError::Empty(_))));
    assert!(matches!(
        import_prisma("model A { id Int @id"),
        Err(ImportError::Parse { .. })
    ));
    assert!(matches!(
        import_prisma("datasource db { provider = \"postgresql\" }"),
        Err(ImportError::Empty(_))
    ));
}

fn openapi_document() -> String {
    json!({
        "openapi": "3.1.0",
        "info": { "title": "Pets API", "description": "Pet store contract" },
        "components": {
            "schemas": {
                "Pet": {
                    "type": "object",
                    "description": "A pet in the store",
                    "required": ["id", "name", "species"],
                    "properties": {
                        "id": { "type": "integer", "readOnly": true },
                        "name": { "type": "string", "maxLength": 60 },
                        "species": { "type": "string", "enum": ["dog", "cat", "bird"] },
                        "price": { "type": ["number", "null"], "minimum": 0 },
                        "contactEmail": { "type": "string", "format": "email" },
                        "adopted": { "type": "boolean", "default": false },
                        "created_at": { "type": "string", "format": "date-time", "readOnly": true }
                    }
                },
                "Order": {
                    "type": "object",
                    "required": ["pet_id"],
                    "properties": {
                        "pet_id": { "type": "integer" },
                        "quantity": { "type": "integer" },
                        "note": { "type": "string" }
                    }
                }
            }
        },
        "paths": {
            "/pets": {
                "get": { "summary": "List pets", "operationId": "listPets" },
                "post": { "summary": "Create pet", "operationId": "createPet", "security": [{ "bearerAuth": [] }] }
            },
            "/pets/{petId}": {
                "get": { "summary": "Get pet" },
                "patch": { "summary": "Update pet" },
                "delete": { "summary": "Delete pet" }
            },
            "/orders": {
                "get": { "operationId": "listOrders" },
                "post": { "operationId": "createOrder" }
            },
            "/reports/summary": {
                "get": { "summary": "Store summary", "operationId": "getSummary" }
            }
        }
    })
    .to_string()
}

#[test]
fn openapi_import_builds_resources_and_endpoints() {
    let result = import_openapi(&openapi_document()).expect("openapi imports");
    let blueprint = result.blueprint;
    blueprint.validate().expect("valid blueprint");
    assert_eq!(blueprint.name, "Pets API");
    assert_eq!(blueprint.description.as_deref(), Some("Pet store contract"));
    assert!(blueprint.auth.enabled);
    let names: Vec<&str> = blueprint
        .resources
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(names, vec!["pets", "orders"]);

    let pets = blueprint.resource("pets").expect("pets");
    assert_eq!(pets.field("id").expect("id").ty, FieldType::Integer);
    assert!(pets.field("id").expect("id").read_only);
    assert_eq!(pets.field("name").expect("name").max_length, Some(60));
    assert_eq!(pets.field("species").expect("species").ty, FieldType::Enum);
    assert_eq!(
        pets.field("species").expect("species").enum_values,
        vec!["dog", "cat", "bird"]
    );
    let price = pets.field("price").expect("price");
    assert_eq!(price.ty, FieldType::Number);
    assert!(price.nullable);
    assert_eq!(price.min, Some(0.0));
    assert_eq!(
        pets.field("contact_email").expect("email").ty,
        FieldType::Email
    );
    assert_eq!(
        pets.field("adopted").expect("adopted").default,
        Some(json!(false))
    );
    assert_eq!(
        pets.field("created_at").expect("created_at").ty,
        FieldType::Datetime
    );
    assert!(pets.field("created_at").expect("created_at").read_only);

    // Orders had no `id` property, so a synthetic primary key is added.
    let orders = blueprint.resource("orders").expect("orders");
    let id = orders.field("id").expect("synthetic id");
    assert!(id.read_only && id.unique);
    assert_eq!(id.ty, FieldType::Integer);

    let pets_list = blueprint.endpoint("pets.list").expect("pets.list");
    assert_eq!(pets_list.method, HttpMethod::Get);
    assert_eq!(pets_list.path, "/pets");
    assert!(!pets_list.auth_required);
    let pets_create = blueprint.endpoint("pets.create").expect("pets.create");
    assert_eq!(pets_create.method, HttpMethod::Post);
    assert!(pets_create.auth_required);
    assert_eq!(pets_create.summary, "Create pet");
    let pets_get = blueprint.endpoint("pets.get").expect("pets.get");
    assert_eq!(pets_get.path, "/pets/{id}");
    assert_eq!(pets_get.summary, "Get pet");
    assert!(blueprint.endpoint("pets.update").is_some());
    assert!(blueprint.endpoint("pets.delete").is_some());
    let summary = blueprint
        .endpoints
        .iter()
        .find(|endpoint| endpoint.action == Action::Custom)
        .expect("custom endpoint");
    assert_eq!(summary.id, "custom.get_summary");
    assert_eq!(summary.path, "/reports/summary");
    assert_eq!(summary.summary, "Store summary");
}

#[test]
fn openapi_import_rejects_non_openapi_input() {
    assert!(matches!(
        import_openapi("{bad"),
        Err(ImportError::Parse { .. })
    ));
    assert!(matches!(
        import_openapi(&json!({ "swagger": "2.0" }).to_string()),
        Err(ImportError::Unsupported(_))
    ));
    assert!(matches!(
        import_openapi(&json!({ "openapi": "3.1.0", "paths": {} }).to_string()),
        Err(ImportError::Empty(_))
    ));
}
