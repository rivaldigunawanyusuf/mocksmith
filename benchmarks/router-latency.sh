#!/usr/bin/env bash
# Reproducible mock router latency benchmark (K1, K2, K3, K4).
#
# Measures end-to-end HTTP latency and throughput with oha against a release build of
# api-server backed by Postgres in Docker, then reads server-side duration_ms percentiles
# from request_logs. Request logging is ON (it is part of the end-to-end latency).
# Rate limiting is disabled for the benchmark profile only (MOCKSMITH_RATE_LIMIT_DISABLED=true).
#
# Usage: benchmarks/router-latency.sh
# Output: benchmarks/results/router-latency.txt and raw oha JSON files in benchmarks/results/raw/

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PORT="${PORT:-8080}"
BASE="http://127.0.0.1:${PORT}"
RESULTS_DIR="$ROOT/benchmarks/results"
RAW_DIR="$RESULTS_DIR/raw"
OUTPUT="$RESULTS_DIR/router-latency.txt"
TMP_DIR="$(mktemp -d)"
COOKIE_JAR="$TMP_DIR/cookies.txt"
SERVER_LOG="$TMP_DIR/server.log"
SERVER_PID=""

mkdir -p "$RAW_DIR"

cleanup() {
  if [ -n "$SERVER_PID" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

fail() {
  echo "benchmark failed: $*" >&2
  exit 1
}

command -v oha >/dev/null 2>&1 || fail "oha is required (brew install oha)"
command -v curl >/dev/null 2>&1 || fail "curl is required"
command -v python3 >/dev/null 2>&1 || fail "python3 is required"

json_get() {
  # json_get <file-or-'-'> <python expression using variable d>
  python3 -c '
import json, sys
data = sys.stdin.read() if sys.argv[1] == "-" else open(sys.argv[1]).read()
d = json.loads(data)
print(eval(sys.argv[2], {"d": d, "json": json, "round": round}))
' "$1" "$2"
}

# 1. Local environment and dependencies.
if [ ! -f .env ]; then
  cp .env.example .env
  python3 - "$ROOT/.env" <<'PY'
import secrets, sys
path = sys.argv[1]
text = open(path).read()
text = text.replace("MOCKSMITH_IP_HASH_SALT=replace-with-openssl-rand-hex-32", f"MOCKSMITH_IP_HASH_SALT={secrets.token_hex(32)}")
open(path, "w").write(text)
PY
fi

docker compose up -d postgres >/dev/null
for _ in $(seq 1 30); do
  status="$(docker inspect --format '{{.State.Health.Status}}' "$(docker compose ps -q postgres)" 2>/dev/null || true)"
  [ "$status" = "healthy" ] && break
  sleep 1
done
[ "${status:-}" = "healthy" ] || fail "Postgres container is not healthy"

echo "Building release api-server..." >&2
cargo build --release -p api-server >/dev/null

# 2. Start the server with the benchmark profile.
MOCKSMITH_RATE_LIMIT_DISABLED=true \
MOCKSMITH_BIND="127.0.0.1:${PORT}" \
MOCKSMITH_PUBLIC_ORIGIN="$BASE" \
RUST_LOG=warn \
  "$ROOT/target/release/api-server" >"$SERVER_LOG" 2>&1 &
SERVER_PID=$!

for _ in $(seq 1 60); do
  if curl -sf "$BASE/healthz" >/dev/null 2>&1; then break; fi
  sleep 0.5
done
curl -sf "$BASE/healthz" >/dev/null || { cat "$SERVER_LOG" >&2; fail "api-server did not become healthy"; }

# 3. Create a preset project and time preset click to first 200 (K3).
K3_START="$(python3 -c 'import time; print(time.time())')"
PRESET_JSON="$(curl -sf -c "$COOKIE_JAR" -X POST "$BASE/api/projects/preset/ecommerce")"
PROJECT_ID="$(printf '%s' "$PRESET_JSON" | json_get - 'd["project"]["id"]')"
BASE_URL="$(printf '%s' "$PRESET_JSON" | json_get - 'd["urls"]["base_url"]')"
FIRST_GET_STATUS="$(curl -s -o /dev/null -w '%{http_code}' "$BASE_URL/products")"
K3_END="$(python3 -c 'import time; print(time.time())')"
K3_MS="$(python3 -c "print(round((${K3_END} - ${K3_START}) * 1000, 1))")"
[ "$FIRST_GET_STATUS" = "200" ] || fail "first preset request returned $FIRST_GET_STATUS"

# Server-side time to first mock from database timestamps.
K3_DB_MS="$(docker compose exec -T postgres psql -U mocksmith -d mocksmith -tAc "
  select coalesce(round(extract(epoch from (min(r.received_at) - p.created_at)) * 1000)::text, 'n/a')
  from projects p join request_logs r on r.project_id = p.id
  where p.id = '$PROJECT_ID' and r.status between 200 and 299
  group by p.id, p.created_at;")"

# 4. Time SQL paste to first 200 (K4).
SQL_SCHEMA="CREATE TABLE invoices (id SERIAL PRIMARY KEY, number VARCHAR(32) NOT NULL UNIQUE, amount NUMERIC(10, 2) NOT NULL, status VARCHAR(16) NOT NULL CHECK (status IN ('draft', 'sent', 'paid')));"
K4_START="$(python3 -c 'import time; print(time.time())')"
SQL_JSON="$(python3 -c 'import json,sys; print(json.dumps({"source": {"kind": "sql", "text": sys.argv[1]}}))' "$SQL_SCHEMA")"
SQL_CREATED="$(curl -sf -X POST "$BASE/api/projects" -H 'content-type: application/json' -d "$SQL_JSON")"
SQL_PROJECT_ID="$(printf '%s' "$SQL_CREATED" | json_get - 'd["project"]["id"]')"
SQL_FIRST_STATUS="$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/m/$SQL_PROJECT_ID/invoices")"
K4_END="$(python3 -c 'import time; print(time.time())')"
K4_MS="$(python3 -c "print(round((${K4_END} - ${K4_START}) * 1000, 1))")"
[ "$SQL_FIRST_STATUS" = "200" ] || fail "first SQL request returned $SQL_FIRST_STATUS"

# 5. Load scenarios. Each resets the seed first so state is deterministic.
reset_seed() {
  curl -sf -b "$COOKIE_JAR" -X POST "$BASE/api/projects/$PROJECT_ID/reset-seed" -H "origin: $BASE" >/dev/null
}

now_utc() {
  python3 -c 'import datetime; print(datetime.datetime.now(datetime.timezone.utc).isoformat())'
}

server_percentiles() {
  # server_percentiles <endpoint_id> <status> <since_iso>
  docker compose exec -T postgres psql -U mocksmith -d mocksmith -tAc "
    select round(percentile_cont(0.5) within group (order by duration_ms)::numeric, 2) || '|' ||
           round(percentile_cont(0.95) within group (order by duration_ms)::numeric, 2) || '|' ||
           round(percentile_cont(0.99) within group (order by duration_ms)::numeric, 2) || '|' ||
           count(*)
    from request_logs
    where project_id = '$PROJECT_ID' and endpoint_id = '$1' and status = $2
      and simulated_delay_ms = 0 and received_at >= '$3';"
}

SUMMARY_LINES=()

run_scenario() {
  # run_scenario <name> <endpoint_id> <expected_status> <oha args...>
  local name="$1" endpoint="$2" expected_status="$3"
  shift 3
  reset_seed
  local since raw oha_metrics server_metrics rps p50 p95 p99 ok_rate codes sp50 sp95 sp99 spcount
  since="$(now_utc)"
  raw="$RAW_DIR/router-latency-${name}.json"
  oha -z 10s --no-tui --output-format json -o "$raw" "$@" >/dev/null
  oha_metrics="$(json_get "$raw" 'json.dumps({"rps": d["summary"]["requestsPerSec"], "p50": d["latencyPercentiles"]["p50"], "p95": d["latencyPercentiles"]["p95"], "p99": d["latencyPercentiles"]["p99"], "ok": d["summary"]["successRate"], "codes": d["statusCodeDistribution"]})')"
  rps="$(printf '%s' "$oha_metrics" | json_get - 'round(d["rps"], 1)')"
  p50="$(printf '%s' "$oha_metrics" | json_get - 'round(d["p50"] * 1000, 2)')"
  p95="$(printf '%s' "$oha_metrics" | json_get - 'round(d["p95"] * 1000, 2)')"
  p99="$(printf '%s' "$oha_metrics" | json_get - 'round(d["p99"] * 1000, 2)')"
  ok_rate="$(printf '%s' "$oha_metrics" | json_get - 'round(d["ok"] * 100, 2)')"
  codes="$(printf '%s' "$oha_metrics" | json_get - 'json.dumps(d["codes"], sort_keys=True)')"
  server_metrics="$(server_percentiles "$endpoint" "$expected_status" "$since")"
  IFS='|' read -r sp50 sp95 sp99 spcount <<<"$server_metrics"
  SUMMARY_LINES+=("scenario=${name} endpoint=${endpoint} expected_status=${expected_status} oha_requests_per_sec=${rps} oha_success_rate_pct=${ok_rate} oha_status_codes=${codes} e2e_p50_ms=${p50} e2e_p95_ms=${p95} e2e_p99_ms=${p99} server_p50_ms=${sp50} server_p95_ms=${sp95} server_p99_ms=${sp99} server_samples=${spcount}")
  echo "  ${name}: ${rps} req/s, e2e p50 ${p50} ms p95 ${p95} ms p99 ${p99} ms, server p50 ${sp50} ms p95 ${sp95} ms p99 ${sp99} ms, statuses ${codes}" >&2
}

MS="$BASE_URL"
run_scenario list products.list 200 -c 32 "$MS/products?limit=20"
run_scenario get products.get 200 -c 32 "$MS/products/1"
run_scenario update orders.update 200 -c 32 -m PATCH -T application/json -d '{"status":"paid"}' "$MS/orders/1"
run_scenario validation orders.create 422 -c 32 -m POST -T application/json -d '{"total":"free"}' "$MS/orders"

# 6. Write the results file.
{
  echo "Mocksmith router latency benchmark"
  echo "measured_at=$(date '+%Y-%m-%d %H:%M:%S %Z')"
  echo "git_commit=$(git rev-parse --short HEAD)"
  echo "cpu=$(sysctl -n machdep.cpu.brand_string)"
  echo "memory_bytes=$(sysctl -n hw.memsize)"
  echo "os_version=$(sw_vers -productVersion)"
  echo "rustc=$(rustc --version)"
  echo "oha=$(oha --version 2>&1 | head -1)"
  echo "postgres_image=$(docker inspect --format '{{.Config.Image}}' "$(docker compose ps -q postgres)")"
  echo "server_binary=target/release/api-server (cargo build --release -p api-server)"
  echo "profile=MOCKSMITH_RATE_LIMIT_DISABLED=true (rate limiting disabled for the benchmark profile only)"
  echo "request_logging=on (synchronous insert after the response is built; included in end-to-end latency, excluded from duration_ms)"
  echo "dataset=preset ecommerce (5 tables, 12 products, 10 orders); seed reset before each scenario"
  echo "load_duration=10s per scenario; concurrency=32; oha keep-alive on"
  echo "k3_preset_to_first_200_wall_clock_ms=${K3_MS}"
  echo "k3_preset_to_first_200_db_ms=${K3_DB_MS}"
  echo "k4_sql_to_first_200_wall_clock_ms=${K4_MS}"
  echo "k4_sql_to_first_200_wall_clock_note=includes server-side schema parse and project creation; no AI enrichment"
  for line in "${SUMMARY_LINES[@]}"; do
    echo "$line"
  done
} >"$OUTPUT"

echo "Wrote $OUTPUT"
cat "$OUTPUT"
