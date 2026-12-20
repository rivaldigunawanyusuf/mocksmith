# API reference

Base URL for local development: `http://127.0.0.1:8080`.

## Conventions

- JSON uses `snake_case`. Timestamps are RFC 3339 UTC.
- Project ids are 12-character base36 strings. Treat a project id as a capability for sandbox data only.
- Errors use `application/problem+json`:

```json
{
  "type": "about:blank",
  "title": "Validation failed",
  "status": 422,
  "code": "validation_failed",
  "detail": "2 fields are invalid",
  "errors": [
    { "field": "price", "code": "type", "message": "expected number" },
    { "field": "name", "code": "required", "message": "is required" }
  ]
}
```

Stable `code` values: `validation_failed`, `unauthorized`, `invalid_credentials`, `forbidden`, `project_not_found`, `route_not_found`, `record_not_found`, `method_not_allowed`, `unique_violation`, `reference_not_found`, `referenced_by`, `record_limit_reached`, `rate_limited`, `payload_too_large`, `unsupported_media_type`, `input_unparseable`, `upstream_failed`, `upstream_timeout`, `ai_disabled`, `chaos_forced_error`, `chaos_forced_validation`, `internal_error`, `uri_too_long`, `auth_disabled`.

### Owner cookie

Creating a project sets `ms_owner_<project_id>=<token>; HttpOnly; SameSite=Strict; Path=/api/projects/<project_id>; Max-Age=<ttl seconds>` (plus `Secure` when the public origin is https). Only the SHA-256 of the token is stored. Management routes require this cookie. State-changing management requests also require `Origin: <MOCKSMITH_PUBLIC_ORIGIN>` and JSON requests require `Content-Type: application/json`.

## Public routes

| Method and path | Description |
| :--- | :--- |
| `GET /healthz` | `{ status: "ok", db: "ok", version }` or `503` when the database is unreachable |
| `GET /api/presets` | `{ presets: [{ slug, name, description, resources, endpoints }] }` |
| `POST /api/projects/preset/{slug}` | Create a project from a preset. Slugs: `ecommerce`, `pos`, `booking` (aliases `ecommerce-storefront`, `pos-cashier`, `court-booking`). Returns `201` with the create response and `Set-Cookie`. |
| `POST /api/projects` | Create a project from any input source (below). Returns `201` and `Set-Cookie`. |
| `POST /api/mcp/{project_id}` | MCP JSON-RPC endpoint. `GET` returns `405`. |

Project creation is limited to 30 per hour per IP hash.

### Create project body

```json
{ "source": { "kind": "preset", "slug": "ecommerce" } }
{ "source": { "kind": "sql", "text": "CREATE TABLE products (...);", "ai_enrich": false } }
{ "source": { "kind": "prisma", "text": "model Product { ... }", "ai_enrich": false } }
{ "source": { "kind": "openapi", "text": "{ \"openapi\": \"3.1.0\", ... }", "ai_enrich": false } }
{ "source": { "kind": "notes", "text": "PRD markdown" } }
{ "source": { "kind": "github_repo", "url": "https://github.com/owner/repo", "ai_enrich": false } }
```

Images use `multipart/form-data` with fields `kind=image` and `file` (PNG, JPEG, or WebP verified by magic bytes, max 5 MB).

Success response:

```json
{
  "project": { "id": "k3v9x2m0q7ab", "name": "E-Commerce Storefront", "current_version": 1,
               "created_at": "2026-12-21T03:00:00Z", "expires_at": "2026-12-24T03:00:00Z" },
  "urls": { "base_url": "http://127.0.0.1:8080/api/m/k3v9x2m0q7ab",
            "mcp_url": "http://127.0.0.1:8080/api/mcp/k3v9x2m0q7ab" },
  "import_report": { "kind": "sql", "verified_items": 42, "inferred_items": 0,
                     "unresolved": [ { "file": null, "line": null, "reason": "URL built at runtime" } ],
                     "warnings": [], "ai_model": null, "ai_latency_ms": null }
}
```

AI-only sources (`notes`, `image`) and `ai_enrich: true` return `503 ai_disabled` when `FIREWORKS_API_KEY` is not configured.

## Management REST (owner cookie required)

| Method and path | Body | Success |
| :--- | :--- | :--- |
| `GET /api/projects/{id}` | | `200 { project, urls, blueprint, chaos }` |
| `PATCH /api/projects/{id}` | `{ name }` | `200 { project }` |
| `GET /api/projects/{id}/versions` | | `200 { versions: [{ version, parent_version, created_by, change_summary, created_at }] }` newest first |
| `GET /api/projects/{id}/versions/{v}` | | `200 { version, blueprint }` |
| `POST /api/projects/{id}/rollback` | `{ to_version }` | `201 { version }` (new version copying the target) |
| `POST /api/projects/{id}/versions/{version}/rollback` | | `201 { version }` |
| `PUT /api/projects/{id}/chaos/{endpoint_id}` | `{ require_auth, delay_ms, force_status }` | `200 { endpoint_id, chaos }` |
| `DELETE /api/projects/{id}/chaos` | | `204`, clears all toggles |
| `POST /api/projects/{id}/reset-seed` (alias `/reset`) | | `200 { resources: { <name>: <count> } }` |
| `POST /api/projects/{id}/revise` | `{ prompt }` | `201 { version, summary, diff, ai_model, ai_latency_ms }` |
| `POST /api/projects/{id}/test-token` | | `200 { token, expires_at, user }`; `400 auth_disabled` when auth is off |
| `GET /api/projects/{id}/export/{format}` | | `200` file with `Content-Disposition` |
| `POST /api/projects/{id}/verify` (alias `/verify-backend`) | `{ target_base_url, include_writes?, auth_header? }` | `200 DriftReport` |
| `GET /api/projects/{id}/agent-readiness` | | `200 AuditReport` |
| `GET /api/projects/{id}/events` | | `200 text/event-stream` |
| `GET /api/projects/{id}/logs?limit=100&before_id=` | | `200 { logs: [RequestLogSummary] }` |
| `GET /api/projects/{id}/logs/{log_id}` | | `200 RequestLog` |
| `GET /api/projects/{id}/data/{resource}` | list query params | `200` list envelope (bypasses chaos and auth) |
| `POST /api/projects/{id}/data/{resource}` | record | `201` record |
| `PATCH /api/projects/{id}/data/{resource}/{key}` | partial record | `200` record |
| `DELETE /api/projects/{id}/data/{resource}/{key}` | | `204` |

`delay_ms` must be 0, 1500, or 3000. `force_status` must be null, 422, or 500. An inactive chaos toggle removes the entry.

### Revise

`POST /api/projects/{id}/revise` asks the model for the complete updated blueprint, validates it (one corrective retry), marks added or changed elements `ai_inferred`, and appends a new version with `created_by = ai_revision`. Records are untouched. The response contains a deterministic `diff` with `added`, `removed`, and `changed` lists so the change can be undone with one rollback.

### Export formats

`openapi-json` (`openapi.json`), `openapi-yaml` (`openapi.yaml`), `sql` (`schema.sql`), `prisma` (`schema.prisma`), and `typescript` (`types.ts`). File-style names (`openapi.json`, `schema.sql`, `schema.prisma`, `types.ts`) are accepted as aliases.

### Drift report

```json
{ "target_base_url": "https://staging.example.com", "blueprint_version": 1,
  "started_at": "2026-12-21T03:20:00Z", "duration_ms": 4210,
  "summary": { "pass": 10, "drift": 1, "skip": 20, "error": 0 },
  "endpoints": [
    { "endpoint_id": "orders.list", "method": "GET", "path": "/orders", "result": "drift",
      "checks": [
        { "check": "status_class", "expected": "2xx", "actual": "200", "result": "pass" },
        { "check": "field_type", "field": "total", "expected": "number", "actual": "string", "result": "drift" }
      ] }
  ] }
```

Endpoint results are `pass`, `drift`, `skip`, or `error`. Check results are `pass`, `drift`, `skip`, `info`, or `error`. Write endpoints are skipped unless `include_writes` is true. Runs are limited to 3 per project per hour.

### Agent-Readiness Audit

`GET /api/projects/{id}/agent-readiness` returns `{ score, checks: [{ id, weight, points, passed, total, findings: [{ target, message, fix }] }] }` with ten checks totaling 100 points.

## Universal mock router

Route: `ANY /api/m/{project_id}/{*path}`. See [architecture.md](architecture.md) for the pipeline order.

Every response carries `Access-Control-Allow-Origin: *`, `Cache-Control: no-store`, and `X-Content-Type-Options: nosniff`. Mock responses add `Server-Timing: app;dur=<ms>`, `X-Mocksmith-Endpoint`, `X-Mocksmith-Version`, and `X-Mocksmith-Simulated-Delay-Ms` when a delay was applied.

### Actions

- **List** (`GET /<resource>`): `?page=1&limit=20&search=latte&sort=-price,name&status=active`. `limit` is clamped to 1 to 100. `search` is a case-insensitive substring over string fields. `sort` takes up to three fields, prefix `-` for descending. Any other query key is an exact typed filter on a field. Envelope: `{ data, meta: { page, limit, total, total_pages } }`. Every list sends `X-Total-Count`. Bare-array endpoints return just the array.
- **Get** (`GET /<resource>/{id}`): `200` record or `404 record_not_found`.
- **Create** (`POST /<resource>`): `201` with `Location`. The server assigns the key (per-resource counter or UUIDv7), ignores read-only input, and fills read-only datetime fields such as `created_at`, `updated_at`, `placed_at`, and `sold_at` unless the schema gives them a default.
- **Replace** (`PUT /<resource>/{id}`): full validation. **Update** (`PATCH /<resource>/{id}`): partial validation.
- **Delete** (`DELETE /<resource>/{id}`): `204`; `409 referenced_by` when other records still reference the record.
- **Custom** endpoints return `custom_response` (default `{ "ok": true }`) with `200` after auth and chaos checks.

Errors: `409 unique_violation`, `422 reference_not_found`, `409 record_limit_reached` (1,000 per resource, 5,000 per project), `422 validation_failed` with every field error.

### Mock auth routes (only when `auth.enabled`)

| Route | Body | Success |
| :--- | :--- | :--- |
| `POST /auth/register` | `{ email, password, name? }` | `201 { user, token }`; `409` when the email exists; password minimum 8 characters |
| `POST /auth/login` | `{ email, password }` | `200 { user, token }`; `401 invalid_credentials` |
| `GET /auth/me` | bearer token | `200 user`; `401 unauthorized` |

Tokens are HS256 JWTs with `sub` (user key), `iat`, `exp`, `iss = "mocksmith"`, and `aud = <project_id>`. Auth routes are limited to 10 requests per minute per IP hash per project.

## SSE: `GET /api/projects/{id}/events`

Owner cookie required. `text/event-stream` with a keep-alive comment every 15 seconds.

| Event | Data |
| :--- | :--- |
| `hello` | `{ project_id, version, server_time }` |
| `request` | `{ log_id, received_at, method, path, endpoint_id, status, duration_ms, simulated_delay_ms, chaos, origin, resource?, screen_ids?, request_headers?, request_body_preview?, response_body_preview?, response_size_bytes? }` |
| `records_changed` | `{ resource, op, key, origin }` |
| `blueprint_version` | `{ version, created_by, change_summary }` |
| `chaos_changed` | `{ endpoint_id, chaos }` |
| `seed_reset` | `{ resources }` |
| `verify_progress` | `{ done, total, current_endpoint_id }` |
| `lagged` | `{ missed }` (refetch logs) |

`RequestLog` from `GET /api/projects/{id}/logs/{log_id}` adds `query`, `client_ip_hash`, redacted `request_headers`, `request_body`, `response_body` (truncated to 16 KB), and `response_size_bytes`.

## MCP: `POST /api/mcp/{project_id}`

JSON-RPC 2.0 over HTTP. Methods: `initialize`, `server/discover`, `ping`, `tools/list`, `tools/call`. Notifications return `202`. Requests with a browser `Origin` other than `MOCKSMITH_PUBLIC_ORIGIN` get `403`. Tool errors return `isError: true` with the problem JSON as text; unknown tools return JSON-RPC error `-32602`.

| Tool | Arguments | Annotations |
| :--- | :--- | :--- |
| `describe_api` | `{}` | read-only |
| `list_records` | `{ resource, page?, limit?, search?, sort?, filters? }` | read-only |
| `get_record` | `{ resource, id }` | read-only |
| `create_record` | `{ resource, data }` | writes sandbox |
| `update_record` | `{ resource, id, data }` | writes sandbox |
| `delete_record` | `{ resource, id }` | destructive |
| `reset_sandbox` | `{}` | destructive, idempotent |

All tools set `openWorldHint: false`. Tool calls are logged with origin `mcp` and broadcast over SSE.

Client configuration:

```json
{ "mcpServers": { "mocksmith-<project_id>": { "type": "http", "url": "http://127.0.0.1:8080/api/mcp/<project_id>" } } }
```
