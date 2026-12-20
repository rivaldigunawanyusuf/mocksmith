# Mocksmith

Turn a SQL schema, a Prisma schema, an OpenAPI document, a UI screenshot, or a public GitHub frontend repo into a live, stateful mock API in seconds. Mocksmith serves real CRUD endpoints with realistic sample data, per-endpoint chaos controls, a live traffic map, an MCP sandbox for AI agents, a contract drift verifier, and one-click handoff exports.

Built for frontend and mobile developers who are blocked on an unfinished backend, and for AI agent builders who need a sandbox API to develop against.

## Feature highlights

- **Three input modes plus presets**
  - Paste SQL DDL, a Prisma schema, an OpenAPI 3.x JSON document, or product notes. Deterministic parsers run first, and optional AI enrichment adds descriptions and seed rows.
  - Drop or paste a UI screenshot for vision-model analysis. Everything inferred is labeled `AI-INFERRED`.
  - Point at a public GitHub repository. A tree-sitter scan extracts `fetch` and `axios` calls and TypeScript types, then optional AI enrichment adds relations, screens, and seed data.
  - Three one-click presets: E-Commerce Storefront, POS Cashier Dashboard, and Sports Court Booking.
- **Stateful mock router**: wildcard `/api/m/{project_id}/{*path}`, JSONB records in PostgreSQL, `page`, `limit`, `search`, `sort`, and typed filters, strict field-level `422` validation, unique and foreign key enforcement, and per-resource and per-project record caps.
- **Mock auth and chaos**: `/auth/register`, `/auth/login`, and `/auth/me` with HS256 JWTs and Argon2id passwords; per-endpoint chaos toggles for require login (`401`), simulated delay (`1.5s` or `3s`), and forced errors (`422` or `500`).
- **Live workspace UI**: visual Flow Map with a live SSE traffic pulse, Data and Tables editor, API and Chaos playground with Test Live and code snippets, Live Inspector with redacted headers and bodies, floating prompt bar for natural language revisions with one-click undo, and a Pro Tools drawer.
- **Pro Tools**: Verify Real Backend drift report (PASS or DRIFT per endpoint and field, SSRF-safe), MCP sandbox endpoint with seven tools, and a deterministic Agent-Readiness Audit scored from 0 to 100.
- **Handoff exports**: OpenAPI 3.1 JSON and YAML, PostgreSQL DDL, Prisma schema, and TypeScript types plus a typed client interface.
- **Single binary**: the Rust server serves the static SvelteKit app, the management API, the mock router, the SSE stream, and the MCP endpoint on one origin.

## Quick start

Requirements: Rust 1.88 or newer, Node 26 with pnpm 12, and Docker (for PostgreSQL 16).

```bash
git clone https://github.com/rivaldigunawanyusuf/mocksmith.git
cd mocksmith

# 1. Start PostgreSQL 16
docker compose up -d

# 2. Configure the environment (copy the template and set a random salt)
cp .env.example .env
# edit .env and set MOCKSMITH_IP_HASH_SALT to the output of: openssl rand -hex 32

# 3. Build the web app
pnpm --dir apps/web install
pnpm --dir apps/web build

# 4. Run the server (serves the API and the built web app)
cargo run --release -p api-server
```

Open http://127.0.0.1:8080, click a preset card, and copy the Base URL to call it from your own app.

```bash
curl http://127.0.0.1:8080/api/m/<project_id>/products
```

AI features are optional. Without `FIREWORKS_API_KEY`, screenshots, product notes, and AI enrichment return a clear `ai_disabled` message, while presets, SQL, Prisma, OpenAPI, and GitHub imports keep working. To enable AI, set `FIREWORKS_API_KEY`, `FIREWORKS_BASE_URL`, `FIREWORKS_MODEL_TEXT`, and `FIREWORKS_MODEL_VISION` in `.env` (see `.env.example`).

For UI development, run `pnpm --dir apps/web dev` (Vite proxies `/api` to `127.0.0.1:8080`).

## Architecture summary

One Rust binary (`api-server`) and one PostgreSQL database. See [docs/architecture.md](docs/architecture.md) for the full design and [docs/api-reference.md](docs/api-reference.md) for every endpoint.

| Crate | Responsibility |
| :--- | :--- |
| `crates/core-types` | Canonical `ProjectBlueprint` schema and validation, provenance, chaos config, SSE payloads, problem+json errors, pure exporters (OpenAPI, SQL, Prisma, TypeScript), and the three presets |
| `crates/storage` | sqlx pool, embedded migrations, repositories for projects, immutable blueprint versions with atomic rollback, mock records, key counters, request logs, and TTL sweeps |
| `crates/mock-router` | Wildcard route matching, chaos pipeline, mock JWT auth, payload validation, stateful CRUD, list query engine, rate limits, redaction, and the SSE broadcast hub |
| `crates/ast-engine` | tree-sitter extraction for TS, TSX, JS, JSX, Svelte, and Vue; deterministic SQL, Prisma, and OpenAPI importers; hardened GitHub tarball fetcher |
| `crates/ai-analyzer` | Fireworks OpenAI-compatible client with JSON schema output, strict parsing, bounded retries, three analysis modes, enrichment, and natural language revisions |
| `crates/drift-verifier` | SSRF-safe contract replay against a real backend with per-endpoint and per-field PASS or DRIFT reporting |
| `crates/mcp-server` | MCP JSON-RPC endpoint with seven sandbox tools and the deterministic Agent-Readiness Audit |
| `crates/api-server` | axum binary and library: config, tracing, management REST, SSE stream, static SPA, MCP route, background maintenance |
| `apps/web` | SvelteKit SPA (Svelte 5 runes, Tailwind CSS v4, `@xyflow/svelte`) |

A mock request flows through: resolve the cached project runtime, rate limit, size checks, route match, chaos (require auth, then delay, then forced error), endpoint auth, validation, action execution against `mock_records`, response headers, synchronous log insert, and SSE broadcast.

## Measured benchmarks versus estimates

Every number in this section comes from a committed script in [`benchmarks/`](benchmarks) and its saved output in [`benchmarks/results/`](benchmarks/results). Full methodology, environment details, and caveats are in [docs/benchmarks.md](docs/benchmarks.md).

Environment: Apple M4, 16 GB memory, macOS 26.7.4, rustc 1.100.1, `oha` 1.17.0, PostgreSQL 16 in Docker, release build of `api-server`, measured on 2026-12-21 02:43 WIB at commit `ec28ce5`. Load tests used `MOCKSMITH_RATE_LIMIT_DISABLED=true` (benchmark profile only), request logging was on, and traffic ran over localhost.

### Measured results

Mock router latency and throughput (`benchmarks/router-latency.sh`, 10 s per scenario, 32 concurrent clients, preset E-Commerce Storefront dataset):

| Scenario | Throughput | Success | End-to-end p50 / p95 / p99 | Server `duration_ms` p50 / p95 / p99 |
| :--- | :--- | :--- | :--- | :--- |
| List `GET /products?limit=20` | 4,528.9 req/s | 45,291 x 200 | 6.86 / 8.61 / 10.58 ms | 2.00 / 3.00 / 4.00 ms |
| Get `GET /products/1` | 5,057.8 req/s | 50,554 x 200 | 5.73 / 7.79 / 18.81 ms | 2.00 / 3.00 / 4.00 ms |
| Update `PATCH /orders/1` | 808.2 req/s | 8,052 x 200 | 35.84 / 71.18 / 90.38 ms | 25.00 / 56.00 / 78.48 ms |
| Validation `POST /orders` invalid body | 6,273.4 req/s | 62,716 x 422 | 4.46 / 6.47 / 22.30 ms | 0.00 / 0.00 / 0.00 ms |

Time to first mock (wall clock with curl, and database timestamps):

| Metric | Measured |
| :--- | :--- |
| Preset click to first `200` | 91.9 ms wall clock; 71 ms from database `created_at` to first `2xx` log row |
| SQL paste to first `200` (no AI enrichment) | 61.6 ms wall clock, including schema parsing and project creation |

AST extraction accuracy (`benchmarks/ast-accuracy.sh`, 6 fixture files covering fetch, axios, axios.create baseURL, template literals, concatenation, env base URLs, TSX, Svelte, Vue, and runtime-built URLs):

| Metric | Measured |
| :--- | :--- |
| Expected call sites | 19 |
| True positives / false positives / false negatives | 19 / 0 / 0 |
| Precision | 1.0000 |
| Recall | 1.0000 |
| Unresolved runtime URLs reported / expected | 2 / 2 |

End-to-end verification (`scripts/e2e-smoke.sh`): 75 checks passed across preset creation, CRUD, JWT auth, 422 validation, chaos 500, SSE delivery, five export formats, drift verification (read-only, identical across two runs), and MCP tool invocation.

Test suite: `cargo test --workspace` passes 156 tests, `pnpm check` reports 0 errors and 0 warnings, and `pnpm build` succeeds.

### Estimates (not measured)

- Hosted latency: a remote deployment adds TLS and network round trips. No hosted instance was measured, so no hosted latency figure is given.
- Browser time-to-first-mock: the numbers above are wall-clock API calls, not browser page-load times.
- AI latency and first-attempt schema validity: not measured in this environment because no live `FIREWORKS_API_KEY` was used for benchmarks. Expect seconds per model call and one corrective retry at most.

## Known limitations

- Single instance: runtime caches, rate limiters, and SSE fan-out live in memory, so there is no horizontal scaling yet.
- Anonymous ownership: projects are owned by an HttpOnly cookie for 72 hours. Clearing cookies loses edit access, and there are no accounts.
- Sandbox data is reachable by anyone who knows the project ID. Do not store real data.
- Request logs are inserted synchronously after each response, not batched; end-to-end latency includes that insert.
- Deterministic SQL, Prisma, and OpenAPI imports leave seed rows empty. Seed rows come from presets or AI enrichment.
- AI modes need `FIREWORKS_API_KEY`. Model output is validated against the full blueprint rules and retried once, then fails visibly.
- GitHub import covers public repositories only, scans at most the 25 highest-priority source files, reports runtime-built URLs as unresolved rather than guessing, and can miss deeply wrapped HTTP clients.
- Screenshot analysis can be wrong. Everything produced from an image is marked `AI-INFERRED`; review before trusting it.
- The drift verifier checks status classes, field presence and types, auth enforcement, and validation behavior, not business logic. Write replay is off by default; when enabled, the run deletes only records it created. Replaying writes against seeded data can race on unique and reference constraints.
- Mock auth exists to test login flows; it is not a production authentication system.
- Nested objects and arrays are stored as JSON fields without nested validation.
- MCP exposes tools only (no resources or prompts) over JSON-RPC at `POST /api/mcp/{project_id}`.
- Update benchmarks (PATCH) are slower than reads because each write performs several database queries, including the request log insert.
- Server `duration_ms` is integer milliseconds, so sub-millisecond validation responses report 0.

## Repository layout

```
crates/            Rust workspace (eight crates)
apps/web/          SvelteKit SPA
benchmarks/        Reproducible benchmark scripts and saved results
scripts/           End-to-end verification script
docs/              Architecture, API reference, and benchmark methodology
docker-compose.yml PostgreSQL 16 for local development
.env.example       Every environment variable with placeholders
```

## Development and verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm --dir apps/web check
pnpm --dir apps/web build

./benchmarks/ast-accuracy.sh
./benchmarks/router-latency.sh
./scripts/e2e-smoke.sh
```

The storage and API integration tests use `#[sqlx::test]` against the Docker PostgreSQL instance and read `DATABASE_URL` from `.env`.

## Acknowledgments and AI tooling disclosure

Mocksmith was built during the Fireworks Ultra-fast Buildathon (build window December 14 to 20, 2026, PST) with AI assistance:

- **Gemini Chat**: initial ideation, contest rule analysis, market synthesis, and product strategy brainstorming. No code.
- **Claude Code CLI connected to Fireworks Nexus (Nexus Auto, open and closed models)**: competitor and UI research, architecture specification, implementation, tests, benchmarks, and debugging.
- **VS Code connected to Fireworks Nexus**: not used. All work ran in Claude Code CLI.

All code in this repository was written during the build window and reviewed and run by the author, who can explain how it works. Measured results are in `benchmarks/results/` and [docs/benchmarks.md](docs/benchmarks.md); any other figure is labeled as an estimate.

Third-party open-source libraries and assets:

- Rust: axum, tokio, tower, tower-http, sqlx, serde, serde_json, schemars, thiserror, anyhow, time, uuid, reqwest, governor, jsonwebtoken, argon2, sha2, base64, subtle, url, dotenvy, tracing, tracing-subscriber, sqlparser, tree-sitter, tree-sitter-typescript, tree-sitter-javascript, flate2, tar, tokio-stream, futures-util, getrandom (MIT, Apache-2.0, or BSD licensed; see `Cargo.lock`).
- Web: Svelte and SvelteKit, Vite, Tailwind CSS, `@xyflow/svelte`, `@lucide/svelte`, `@fontsource-variable/geist` and `@fontsource-variable/geist-mono` (Geist fonts under SIL OFL 1.1), TypeScript.
- Benchmark tooling: `oha` (MIT).

## License

MIT. See [LICENSE](LICENSE).
