# Benchmarks

Every figure on this page was produced by a committed script in [`benchmarks/`](../benchmarks) or [`scripts/`](../scripts), and the exact output is saved in [`benchmarks/results/`](../benchmarks/results). Figures that are not measured are labeled as estimates.

## How to reproduce

```bash
docker compose up -d

# AST extraction precision and recall (K5)
./benchmarks/ast-accuracy.sh

# Mock router latency, throughput, and time to first mock (K1, K2, K3, K4)
./benchmarks/router-latency.sh

# End-to-end functional verification (75 checks)
./scripts/e2e-smoke.sh

# Test suite (K9)
cargo test --workspace
pnpm --dir apps/web check
```

Both benchmark scripts create `.env` from `.env.example` with a random salt if it is missing, start PostgreSQL 16 through Docker Compose, and build a release `api-server`.

## Environment

Captured by the scripts on 2026-12-21 02:43 WIB at commit `ec28ce5`:

| Item | Value |
| :--- | :--- |
| CPU | Apple M4 |
| Memory | 16 GB (17,179,869,184 bytes) |
| OS | macOS 26.7.4 |
| Rust | rustc 1.100.1 |
| Load generator | oha 1.17.0 |
| Database | PostgreSQL 16 in Docker (local) |
| Server | `target/release/api-server` (`cargo build --release -p api-server`) |
| Rate limits | disabled for the benchmark profile only (`MOCKSMITH_RATE_LIMIT_DISABLED=true`) |
| Request logging | on (synchronous insert after the response is built) |
| Traffic | localhost loopback |

## Mock router latency and throughput

Command: `benchmarks/router-latency.sh`. Each scenario resets the seed, then runs `oha` for 10 seconds with 32 concurrent clients and keep-alive enabled against the E-Commerce Storefront preset (5 tables, 12 products, 10 orders). End-to-end numbers come from the `oha` JSON output in `benchmarks/results/raw/`. Server-side numbers are `duration_ms` percentiles read from `request_logs` for the same window (`simulated_delay_ms = 0`).

| Scenario | Throughput | Responses | End-to-end p50 | End-to-end p95 | End-to-end p99 | Server p50 | Server p95 | Server p99 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| List `GET /products?limit=20` | 4,528.9 req/s | 45,291 x 200 | 6.86 ms | 8.61 ms | 10.58 ms | 2.00 ms | 3.00 ms | 4.00 ms |
| Get `GET /products/1` | 5,057.8 req/s | 50,554 x 200 | 5.73 ms | 7.79 ms | 18.81 ms | 2.00 ms | 3.00 ms | 4.00 ms |
| Update `PATCH /orders/1` | 808.2 req/s | 8,052 x 200 | 35.84 ms | 71.18 ms | 90.38 ms | 25.00 ms | 56.00 ms | 78.48 ms |
| Validation `POST /orders` invalid body | 6,273.4 req/s | 62,716 x 422 | 4.46 ms | 6.47 ms | 22.30 ms | 0.00 ms | 0.00 ms | 0.00 ms |

Notes:

- Success rate was 100% in every scenario (expected status code in all responses; zero unexpected statuses).
- `duration_ms` is integer milliseconds, so sub-millisecond validation responses record `0`.
- Reads serve from the in-memory runtime cache and issue one `mock_records` query. Updates issue several database queries (read, update, log insert) and are bound by PostgreSQL write throughput and the 10-connection pool, which explains the lower throughput.
- Request logging is synchronous and included in the end-to-end numbers. It is excluded from `duration_ms`, which stops when the response is ready.
- Rate limiting was disabled for this benchmark profile only. Normal defaults are 30 req/s with burst 60 per client IP hash per project and 300 req/s per project.

## Time to first mock

Measured inside `benchmarks/router-latency.sh` with wall-clock `curl` calls and with database timestamps.

| Metric | Measured | Method |
| :--- | :--- | :--- |
| Preset click to first `200` (K3) | 91.9 ms wall clock | `POST /api/projects/preset/ecommerce` then `GET /products`, timed together with Python `time.time()` |
| Preset project creation to first `2xx` log row (K3, server side) | 71 ms | `min(request_logs.received_at) - projects.created_at` in PostgreSQL |
| SQL paste to first `200` (K4) | 61.6 ms wall clock | `POST /api/projects` with a one-table SQL schema (`ai_enrich: false`) then `GET /invoices` |

K3 and K4 are wall-clock API measurements. They do not include browser page load or rendering time.

## AST extraction accuracy

Command: `benchmarks/ast-accuracy.sh` (runs `cargo test -p ast-engine --test accuracy -- --nocapture`).

Fixture set: `crates/ast-engine/tests/fixtures/accuracy`, six files (`storefront.ts`, `checkout.tsx`, `cart.svelte`, `profile.vue`, `legacy.js`, `env-process.ts`) with 19 hand-labeled API call sites and 2 runtime-built URLs that must be reported as unresolved. Matching rule: same file, same HTTP method, same normalized path template (parameter names normalized to `{}`, trailing slash removed). Patterns covered: `fetch` with string, template literal, and concatenation; `axios.get/post/put/patch/delete`; `axios({ method, url })`; `axios.create({ baseURL })`; env base URLs (`import.meta.env`, `process.env`); TSX; Svelte and Vue script blocks.

| Metric | Measured |
| :--- | :--- |
| Expected call sites | 19 |
| True positives | 19 |
| False positives | 0 |
| False negatives | 0 |
| Precision | 1.0000 |
| Recall | 1.0000 |
| Unresolved runtime URLs expected / reported / matched | 2 / 2 / 2 |
| Unresolved recall | 1.0000 |
| Unexpected unresolved reports | 0 |

These numbers are measured on this curated fixture set. They are not a claim about arbitrary real-world codebases, which can contain patterns the extractor does not cover.

## End-to-end verification

Command: `scripts/e2e-smoke.sh`. Saved output: `benchmarks/results/e2e-smoke.txt`.

Result: 75 checks passed. The script starts a release `api-server` against PostgreSQL with `MOCKSMITH_ALLOW_PRIVATE_TARGETS=true` (local self-host profile so the drift verifier can reach localhost) and verifies:

- Health check and preset creation (owner cookie, import report, 12 seeded products).
- Stateful CRUD: create, get, patch, delete, and `404` after delete.
- Validation: `422 validation_failed` with all four field errors reported.
- Chaos: force `500` with `chaos: true`, then clear and confirm `200`.
- SSE: `hello` and `request` events received with endpoint id and status.
- Mock auth on the POS preset: `401` with `WWW-Authenticate: Bearer`, register, login, `auth/me`, authenticated write, and owner test-token.
- Exports: OpenAPI JSON, OpenAPI YAML, SQL, Prisma, and TypeScript, with content checks.
- Drift verification against the project's own mock API, read-only: 10 endpoints pass, 20 write endpoints skipped, zero drift, zero errors, and identical endpoint reports across two runs.
- MCP: tool listing (7 tools), `describe_api`, `list_records`, `create_record`, `reset_sandbox`, and an unknown-tool JSON-RPC error.

Write replay in the drift verifier is exercised by the in-process fixture backend in `crates/drift-verifier/tests/verify.rs` (pass, drift, info, skip, auth, validation, and cleanup checks) rather than against the mock's own seeded records, because replaying writes against shared seed rows can race on unique and reference constraints.

## Test suite

| Check | Result |
| :--- | :--- |
| `cargo test --workspace` | 156 tests passed |
| `pnpm --dir apps/web check` | 0 errors, 0 warnings |
| `pnpm --dir apps/web build` | success |
| `cargo clippy --workspace --all-targets -- -D warnings` | no issues |

## Not measured

- **AI output quality and latency (K7)**: no live `FIREWORKS_API_KEY` was used for these benchmarks. Model calls, first-attempt schema validity, retry rate, and provider latency are not measured here. The analyzer is tested against a mock provider.
- **SQL importer fidelity (K6)**: covered by deterministic importer tests (tables, columns, types, primary keys, foreign keys, enums, defaults, check constraints) rather than a separate scored benchmark.
- **Hosted deployment latency**: no hosted instance was measured. A remote deployment adds TLS and network round trips.
- **Browser time-to-first-mock**: measured only as API wall-clock time.
