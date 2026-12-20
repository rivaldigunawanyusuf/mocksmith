# Architecture

## Overview

Mocksmith is one Rust binary (`api-server`) and one PostgreSQL database. The binary serves the static SvelteKit app, the owner management API, the public mock router, the SSE event stream, and the MCP endpoint on the same origin, so the owner cookie can be `HttpOnly; SameSite=Strict` and no CORS is needed for management calls.

```
Browser (SvelteKit SPA)  ---+
Frontend or mobile app   ---+-- HTTP --> api-server (axum, tokio)
AI agent (MCP client)    ---+              |- /                      static build, SPA fallback
                                           |- /api/projects/...      management REST + SSE
                                           |- /api/m/{id}/{*path}    universal mock router
                                           |- /api/mcp/{id}          MCP JSON-RPC endpoint
                                           |- /healthz
                                                  |
                                                  |- PostgreSQL 16 (JSONB)
                                                  |- Fireworks inference API (optional, AI only)
                                                  |- api.github.com and codeload.github.com (public tarballs only)
```

## Crate map

Dependencies point inward toward `core-types`.

| Crate | Owns |
| :--- | :--- |
| `core-types` | `ProjectBlueprint` and nested types, validation, provenance, `ChaosConfig`, SSE payloads, `ApiError` and problem details, pure exporters, presets. No IO, no async, no database or HTTP types. |
| `storage` | sqlx pool, embedded migrations, repositories for projects, blueprint versions, records, counters, logs, seed reset, TTL sweep. Knows nothing about HTTP. |
| `mock-router` | Route matching, list query engine, payload validation, CRUD rules, mock JWT auth, chaos pipeline, rate limits, redaction, SSE broadcast hub. |
| `ast-engine` | tree-sitter extraction, deterministic SQL, Prisma, and OpenAPI importers, hardened GitHub tarball fetcher. |
| `ai-analyzer` | Fireworks client, draft schemas, image, spec, notes, and repo modes, enrichment, natural language revisions and diffing. |
| `drift-verifier` | SSRF guard, pinned HTTP client, contract replay, report types. |
| `mcp-server` | JSON-RPC handler for the MCP endpoint, sandbox tools, Agent-Readiness Audit. |
| `api-server` | Config, tracing, router assembly, management REST, SSE stream, owner cookie, security headers, static SPA, background maintenance. |
| `apps/web` | SvelteKit SPA (Svelte 5 runes, Tailwind CSS v4, `@xyflow/svelte`). |

## Mock request pipeline

The order is part of the contract:

1. Resolve the project runtime from the in-memory cache or load it from Postgres. Missing or expired projects return `404 project_not_found`.
2. `OPTIONS` preflight returns `204` with CORS headers. It is never logged and never subject to chaos.
3. Rate limit: per client IP hash and project, and per project.
4. Size checks: request body (`413`), path and query length (`414`), content type (`415`), JSON parse (`400`).
5. Match `(method, path)` against the compiled route table. Auth routes are handled first when mock auth is enabled. Unknown paths return `404 route_not_found` with a closest-path hint; wrong methods return `405` with `Allow`.
6. Chaos for the matched endpoint, in order: require auth (`401`), delay (sleep `1500` or `3000` ms), forced error (`422` or `500` with `"chaos": true`).
7. Endpoint `auth_required` check (`401` with `WWW-Authenticate: Bearer`).
8. Validate the query and body against the current blueprint version. Every field error is returned in one `422`.
9. Execute the action against `mock_records`.
10. Respond with `Server-Timing: app;dur=<ms>`, `X-Mocksmith-Endpoint`, `X-Mocksmith-Version`, and `X-Mocksmith-Simulated-Delay-Ms` when delayed. Insert the redacted request log, then broadcast the SSE `request` event.

`duration_ms` is measured from step 1 to response ready, minus simulated delay. It is stored as integer milliseconds, so sub-millisecond responses report `0`.

## Data model

| Table | Purpose |
| :--- | :--- |
| `projects` | Project id (12-char base36), name, `current_version`, `chaos` JSONB, `owner_token_hash`, `jwt_secret`, timestamps, `expires_at` |
| `blueprint_versions` | Immutable snapshots keyed by `(project_id, version)` with `parent_version`, `created_by` (`import`, `user_edit`, `ai_revision`, `rollback`), `change_summary`, `blueprint` JSONB. A trigger rejects updates. |
| `resource_counters` | Next integer key per `(project_id, resource_name)` |
| `mock_records` | Surrogate `id`, `project_id`, `resource_name`, `record_key` (the resource primary key as text), `data` JSONB, timestamps, unique on `(project_id, resource_name, record_key)` |
| `request_logs` | Method, path, query, endpoint id, status, `duration_ms`, `simulated_delay_ms`, chaos effects, origin, client IP hash, redacted headers, truncated bodies, response size |

Blueprint versions are append-only. A revision inserts version N+1. A rollback to version K inserts N+1 with `parent_version = K` and `created_by = rollback`. Records are never rewritten by a version change; reads project stored JSON through the current schema (unknown keys hidden, missing fields filled with default or null), and writes validate against the current schema.

## Blueprint contract

`ProjectBlueprint` contains `schema_version` (1), name, description, source info, auth config, resources, endpoints, and screens. All structs reject unknown fields.

- Resources are plural snake_case, at most 30. Each has a primary key that is `read_only`, `unique`, and either `integer` (increment) or `uuid`.
- Fields are at most 60 per resource, with type, required, nullable, read-only, unique, enum values, min, max, max length, default, references, description, and provenance.
- Relations live only in `Field.references` and point at another resource's primary key. The derived relation list is computed from fields.
- Endpoints are at most 150. CRUD endpoints use the standard ids and paths; custom endpoints use `custom.<slug>`.
- Seed rows are type-checked against the schema, must include required fields, have unique primary keys, and every foreign key value must exist in the referenced seed.
- Limits: 50 screens, 50 seed rows per resource, JSON depth 8, 512 KB serialized size.

Provenance is recorded per resource, field, endpoint, and screen: `schema_verified` for deterministic extraction, `ai_inferred` for anything a model created or changed, and `user_edited` for owner edits.

## Auth and chaos

Mock auth is off by default. When `auth.enabled` is true, `/auth/register`, `/auth/login`, and `/auth/me` are served on the mock router. Users are stored in the reserved `_users` resource with Argon2id password hashes. Tokens are HS256 JWTs signed with a per-project secret, with issuer `mocksmith`, audience set to the project id, expiry bounded by `auth.token_ttl_secs`, and 30 seconds of leeway. The owner-only test-token endpoint issues a token for the first demo user.

Chaos is mutable project state (`projects.chaos`), not part of versioned blueprints. Each endpoint can require auth, add a delay of 0, 1500, or 3000 ms, and force status 422 or 500. An inactive toggle removes the entry.

## Guardrails

- Mock rate limits: 30 req/s sustained with burst 60 per client IP hash per project, and 300 req/s per project. Auth routes: 10 per minute per IP hash per project. Project creation: 10 per hour per IP hash. Drift runs: 3 per project per hour.
- Mock body cap 256 KB, path 512 characters, query 2 KB. Log bodies are redacted and truncated to 16 KB.
- Record caps: 1,000 per resource and 5,000 per project.
- Request logs keep the latest 500 rows per project. A background task prunes logs every minute and deletes expired projects every ten minutes.
- Sensitive headers and JSON keys are redacted before storage. Client IPs are stored only as a salted SHA-256 prefix.

## AI analyzer

The client calls an OpenAI-compatible `/chat/completions` endpoint with a `json_schema` response format, strict JSON parsing, one retry for transient failures, one corrective retry on validation failure, and connect and total timeouts. Errors map to problem details (`ai_disabled`, `upstream_failed`, `upstream_timeout`, `validation_failed`).

- Image mode sends the screenshot to the vision model and forces every element to `ai_inferred` and every seed to `ai_generated`.
- SQL, Prisma, and OpenAPI modes run the deterministic importer first. With `ai_enrich`, the model adds descriptions and 6 to 12 seed rows per resource, validated against the full rules.
- Notes mode turns freeform product notes into a blueprint, all `ai_inferred`.
- GitHub mode builds the blueprint from the tree-sitter scan, then optionally asks the model for field references, screens, descriptions, and seed rows. Verified endpoints stay `schema_verified`.
- Revisions send the current blueprint and an instruction, receive the complete updated blueprint, mark added or changed elements `ai_inferred`, and produce a deterministic diff used as the version change summary.

## AST engine and GitHub fetcher

tree-sitter grammars cover TypeScript, TSX, JavaScript, and JSX. Svelte and Vue `<script>` blocks are extracted by scanning and parsed with line offsets. Extraction covers `fetch`, `axios` method calls, `axios({ method, url })`, `axios.create({ baseURL })` bindings, template literals, string concatenation, env-based base URLs, and interfaces and object type aliases with optional, nullable, enum, email, and URL inference. Runtime-built URLs are reported as unresolved.

The GitHub fetcher accepts only `https://github.com/<owner>/<repo>` with an optional `/tree/<ref>`, builds the API tarball URL on `api.github.com`, allows at most two redirects to an allowlist (`api.github.com`, `codeload.github.com`, `raw.githubusercontent.com`), caps the compressed stream at 25 MB, 3,000 entries, 512 KB per file, and 100 MB total, extracts in memory, skips build directories and secret files, and keeps the 25 highest-priority source files.

## Drift verifier

The verifier accepts https targets (http only when `MOCKSMITH_ALLOW_PRIVATE_TARGETS=true`), rejects userinfo and unusual ports, resolves DNS, and rejects private, loopback, link-local, metadata, documentation, multicast, mapped, and NAT64 addresses. The HTTP client is pinned to the vetted addresses, redirects are disabled, proxies are disabled, and cookies are never forwarded.

Replay runs with concurrency 4, a 200-request budget, a 1 MB response cap, and a 120-second timeout. Checks: `status_class`, `envelope_shape`, `field_presence`, `field_type`, `extra_field` (info), `auth_enforced`, `validation_enforced` (a `400` is reported as drift with a note), and `cleanup` for records created by the run. Progress is published over SSE as `verify_progress`.

## MCP and Agent-Readiness Audit

`POST /api/mcp/{project_id}` is a JSON-RPC 2.0 handler for `initialize`, `server/discover`, `ping`, `tools/list`, and `tools/call`. Notifications return `202`, `GET` returns `405`, and browser origins other than `MOCKSMITH_PUBLIC_ORIGIN` get `403`. Tools: `describe_api`, `list_records`, `get_record`, `create_record`, `update_record`, `delete_record`, and `reset_sandbox`. They reuse the mock router validation rules, log with origin `mcp`, and emit `records_changed` and `request` events.

The audit scores ten weighted checks: endpoint summaries, field descriptions, typed fields, write required flags, enums enumerated, auth declared, list pagination, consistent naming, examples present, and safe methods. Points per check are `weight * passed / total`; checks with no applicable items earn full weight.

## Exporters

Pure functions in `core-types::export` produce OpenAPI 3.1 JSON (with read, create, and update schemas, list envelope, problem, and bearer security), OpenAPI YAML through a deterministic JSON-to-YAML writer, PostgreSQL DDL in foreign key dependency order, Prisma models with enums and named relations, and TypeScript interfaces plus a typed `ApiClient` interface.

## SSE events

`GET /api/projects/{id}/events` streams `hello`, `request`, `records_changed`, `blueprint_version`, `chaos_changed`, `seed_reset`, `verify_progress`, and `lagged` events with a keep-alive comment every 15 seconds. Each open project has a bounded 1024-event broadcast channel; slow subscribers receive `lagged` and refetch logs.

## Frontend

`apps/web` is a static SvelteKit SPA (`ssr = false`, adapter-static with `index.html` fallback) served by `api-server`. All HTTP goes through `lib/api/client.ts`, and one `EventSource` per open project lives in `WorkspaceState`. The Flow Map uses `@xyflow/svelte` with deterministic three-column layout, dependency-chain highlighting, and a live pulse with 250 ms coalescing, a 12-edge animation cap, and a reduced-motion fallback. The interface follows a two-layer progressive disclosure model: core surfaces first, and Pro Tools (drift verifier, MCP, audit, version history) one click away.

## Configuration

| Variable | Default | Purpose |
| :--- | :--- | :--- |
| `DATABASE_URL` | `postgres://mocksmith:mocksmith@127.0.0.1:5432/mocksmith` | PostgreSQL connection |
| `MOCKSMITH_BIND` | `127.0.0.1:8080` | Listen address |
| `MOCKSMITH_PUBLIC_ORIGIN` | `http://127.0.0.1:8080` | Public origin used for URLs, cookies, and origin checks |
| `MOCKSMITH_WEB_DIR` | `apps/web/build` | Static SPA directory |
| `MOCKSMITH_IP_HASH_SALT` | required | Salt for hashing client IPs |
| `MOCKSMITH_PROJECT_TTL_HOURS` | `72` | Anonymous project lifetime |
| `MOCKSMITH_ALLOW_PRIVATE_TARGETS` | `false` | Allow http and private targets for the drift verifier (local self-host) |
| `MOCKSMITH_RATE_LIMIT_DISABLED` | `false` | Benchmark profile only |
| `MOCKSMITH_AI_DAILY_CALL_CAP` | `500` | Global daily AI call cap |
| `FIREWORKS_API_KEY` | empty | Enables AI features when set |
| `FIREWORKS_BASE_URL` | `https://api.fireworks.ai/inference/v1` | OpenAI-compatible endpoint |
| `FIREWORKS_MODEL_TEXT` | `accounts/fireworks/models/glm-5p3-flash` | Text model |
| `FIREWORKS_MODEL_VISION` | `accounts/fireworks/models/kimi-k3` | Vision model |
| `GITHUB_TOKEN` | empty | Optional GitHub API token, never logged |
| `RUST_LOG` | `info` | Tracing filter |
