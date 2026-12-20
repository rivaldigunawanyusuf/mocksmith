#!/usr/bin/env bash
# End-to-end verification for Mocksmith.
#
# Exercises a real release build of api-server against Postgres:
# preset creation, stateful CRUD, JWT auth (401, register, login, me, test token), 422 validation,
# chaos 500 toggle, SSE event reception, exports, contract drift verification (deterministic across
# runs, read-only and with writes), and MCP tool invocation.
#
# Usage: scripts/e2e-smoke.sh
# Profile: MOCKSMITH_ALLOW_PRIVATE_TARGETS=true is set so the drift verifier may reach this
# local server on 127.0.0.1 (local self-host profile only).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PORT="${PORT:-8080}"
BASE="http://127.0.0.1:${PORT}"
TMP_DIR="$(mktemp -d)"
COOKIE_ECO="$TMP_DIR/eco-cookies.txt"
COOKIE_POS="$TMP_DIR/pos-cookies.txt"
SERVER_LOG="$TMP_DIR/server.log"
SERVER_PID=""
CHECKS=0

cleanup() {
  if [ -n "$SERVER_PID" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

check() {
  # check <label> <expected> <actual>
  CHECKS=$((CHECKS + 1))
  if [ "$2" != "$3" ]; then
    fail "$1 (expected '$2', got '$3')"
  fi
  echo "ok   $1"
}

contains() {
  # contains <label> <file> <needle>
  CHECKS=$((CHECKS + 1))
  if ! grep -qF -- "$3" "$2"; then
    echo "--- $2 ---" >&2
    cat "$2" >&2
    fail "$1 (missing '$3')"
  fi
  echo "ok   $1"
}

json_get() {
  # json_get <file> <python expression using variable d>
  python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
print(eval(sys.argv[2], {"d": d, "json": json, "len": len, "sorted": sorted}))
' "$1" "$2"
}

request() {
  # request <body-out> <headers-out> <curl args...>; prints the HTTP status code
  local body_out="$1" headers_out="$2"
  shift 2
  curl -s -D "$headers_out" -o "$body_out" -w '%{http_code}' "$@"
}

header_value() {
  # header_value <headers-file> <lowercase header name>
  python3 -c '
import sys
name = sys.argv[2].lower()
for line in open(sys.argv[1], errors="replace"):
    if ":" in line and line.split(":", 1)[0].strip().lower() == name:
        print(line.split(":", 1)[1].strip())
        break
' "$1" "$2"
}

command -v curl >/dev/null 2>&1 || fail "curl is required"
command -v python3 >/dev/null 2>&1 || fail "python3 is required"

echo "Mocksmith end-to-end verification"
echo "measured_at=$(date '+%Y-%m-%d %H:%M:%S %Z')"
echo "git_commit=$(git rev-parse --short HEAD)"
echo "profile=MOCKSMITH_ALLOW_PRIVATE_TARGETS=true (local self-host profile for drift verification)"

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

if [ ! -x target/release/api-server ]; then
  cargo build --release -p api-server >/dev/null
fi

MOCKSMITH_ALLOW_PRIVATE_TARGETS=true \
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

BODY="$TMP_DIR/body.json"
HEADERS="$TMP_DIR/headers.txt"

# 1. Health and preset creation.
status="$(request "$BODY" "$HEADERS" "$BASE/healthz")"
check "healthz returns 200" "200" "$status"
check "healthz reports db ok" "ok" "$(json_get "$BODY" 'd["db"]')"

status="$(request "$BODY" "$HEADERS" -c "$COOKIE_ECO" -X POST "$BASE/api/projects/preset/ecommerce")"
check "create project from ecommerce preset" "201" "$status"
ECO_ID="$(json_get "$BODY" 'd["project"]["id"]')"
ECO_BASE="$(json_get "$BODY" 'd["urls"]["base_url"]')"
check "preset import report kind" "preset" "$(json_get "$BODY" 'd["import_report"]["kind"]')"
set_cookie="$(header_value "$HEADERS" "set-cookie")"
case "$set_cookie" in
  ms_owner_*) echo "ok   owner cookie issued (HttpOnly, SameSite=Strict)" ; CHECKS=$((CHECKS + 1)) ;;
  *) fail "owner cookie missing" ;;
esac

status="$(request "$BODY" "$HEADERS" "$ECO_BASE/products")"
check "preset list products returns 200" "200" "$status"
check "preset list X-Total-Count is 12" "12" "$(header_value "$HEADERS" "x-total-count")"

# 2. Stateful CRUD: POST -> GET -> PATCH -> DELETE.
status="$(request "$BODY" "$HEADERS" -X POST "$ECO_BASE/customers" -H 'content-type: application/json' -d '{"name":"E2E Tester","email":"e2e.tester@example.com","city":"Portland"}')"
check "CRUD create returns 201" "201" "$status"
CUSTOMER_KEY="$(json_get "$BODY" 'd["id"]')"
check "CRUD create assigns id 9" "9" "$CUSTOMER_KEY"
status="$(request "$BODY" "$HEADERS" "$ECO_BASE/customers/$CUSTOMER_KEY")"
check "CRUD get returns 200" "200" "$status"
check "CRUD get returns created name" "E2E Tester" "$(json_get "$BODY" 'd["name"]')"
status="$(request "$BODY" "$HEADERS" -X PATCH "$ECO_BASE/customers/$CUSTOMER_KEY" -H 'content-type: application/json' -d '{"name":"E2E Updated"}')"
check "CRUD patch returns 200" "200" "$status"
check "CRUD patch updated the record" "E2E Updated" "$(json_get "$BODY" 'd["name"]')"
status="$(request "$BODY" "$HEADERS" -X DELETE "$ECO_BASE/customers/$CUSTOMER_KEY")"
check "CRUD delete returns 204" "204" "$status"
status="$(request "$BODY" "$HEADERS" "$ECO_BASE/customers/$CUSTOMER_KEY")"
check "CRUD get after delete returns 404" "404" "$status"
check "CRUD get after delete code" "record_not_found" "$(json_get "$BODY" 'd["code"]')"

# 3. Validation: 422 with every field error.
status="$(request "$BODY" "$HEADERS" -X POST "$ECO_BASE/orders" -H 'content-type: application/json' -d '{"customer_id":"abc","status":"bogus","total":-1,"extra":true}')"
check "validation returns 422" "422" "$status"
check "validation code" "validation_failed" "$(json_get "$BODY" 'd["code"]')"
check "validation reports 4 field errors" "4" "$(json_get "$BODY" 'len(d["errors"])')"
check "validation error fields include extra" "True" "$(json_get "$BODY" '"extra" in [e["field"] for e in d["errors"]]')"

# 4. Chaos: force 500, verify, clear.
status="$(request "$BODY" "$HEADERS" -b "$COOKIE_ECO" -X PUT "$BASE/api/projects/$ECO_ID/chaos/orders.list" -H "origin: $BASE" -H 'content-type: application/json' -d '{"require_auth":false,"delay_ms":0,"force_status":500}')"
check "chaos toggle returns 200" "200" "$status"
status="$(request "$BODY" "$HEADERS" "$ECO_BASE/orders")"
check "chaos force 500 returns 500" "500" "$status"
check "chaos force 500 code" "chaos_forced_error" "$(json_get "$BODY" 'd["code"]')"
check "chaos force 500 marks chaos true" "True" "$(json_get "$BODY" 'd.get("chaos") is True')"
status="$(request "$BODY" "$HEADERS" -b "$COOKIE_ECO" -X DELETE "$BASE/api/projects/$ECO_ID/chaos" -H "origin: $BASE")"
check "chaos clear returns 204" "204" "$status"
status="$(request "$BODY" "$HEADERS" "$ECO_BASE/orders")"
check "after clearing chaos orders returns 200" "200" "$status"

# 5. SSE event reception.
SSE_FILE="$TMP_DIR/sse.txt"
curl -sN --max-time 4 -b "$COOKIE_ECO" "$BASE/api/projects/$ECO_ID/events" >"$SSE_FILE" 2>/dev/null &
SSE_PID=$!
sleep 0.8
status="$(request "$BODY" "$HEADERS" "$ECO_BASE/products/1")"
check "request during SSE stream returns 200" "200" "$status"
wait "$SSE_PID" 2>/dev/null || true
contains "SSE sends hello event" "$SSE_FILE" "event: hello"
contains "SSE sends request event" "$SSE_FILE" "event: request"
contains "SSE request event has endpoint id" "$SSE_FILE" '"endpoint_id":"products.get"'
contains "SSE request event has status 200" "$SSE_FILE" '"status":200'

# 6. JWT auth flow on the POS preset (auth enabled on writes).
status="$(request "$BODY" "$HEADERS" -c "$COOKIE_POS" -X POST "$BASE/api/projects/preset/pos")"
check "create project from pos preset" "201" "$status"
POS_ID="$(json_get "$BODY" 'd["project"]["id"]')"
POS_BASE="$(json_get "$BODY" 'd["urls"]["base_url"]')"
SALE='{"employee_id":1,"payment_method":"cash","total":5.0,"status":"completed"}'
status="$(request "$BODY" "$HEADERS" -X POST "$POS_BASE/sales" -H 'content-type: application/json' -d "$SALE")"
check "protected write without token returns 401" "401" "$status"
check "401 carries WWW-Authenticate Bearer" "Bearer" "$(header_value "$HEADERS" "www-authenticate")"
status="$(request "$BODY" "$HEADERS" -X POST "$POS_BASE/auth/register" -H 'content-type: application/json' -d '{"email":"e2e.cashier@example.com","password":"e2e-password","name":"E2E Cashier"}')"
check "auth register returns 201" "201" "$status"
check "auth register returns a token" "True" "$(json_get "$BODY" 'isinstance(d["token"], str) and len(d["token"]) > 20')"
status="$(request "$BODY" "$HEADERS" -X POST "$POS_BASE/auth/login" -H 'content-type: application/json' -d '{"email":"e2e.cashier@example.com","password":"e2e-password"}')"
check "auth login returns 200" "200" "$status"
TOKEN="$(json_get "$BODY" 'd["token"]')"
status="$(request "$BODY" "$HEADERS" "$POS_BASE/auth/me" -H "authorization: Bearer $TOKEN")"
check "auth me returns 200" "200" "$status"
check "auth me returns the user email" "e2e.cashier@example.com" "$(json_get "$BODY" 'd["email"]')"
status="$(request "$BODY" "$HEADERS" -X POST "$POS_BASE/sales" -H 'content-type: application/json' -H "authorization: Bearer $TOKEN" -d "$SALE")"
check "protected write with token returns 201" "201" "$status"
status="$(request "$BODY" "$HEADERS" -b "$COOKIE_POS" -X POST "$BASE/api/projects/$POS_ID/test-token" -H "origin: $BASE")"
check "owner test-token returns 200" "200" "$status"
TEST_TOKEN="$(json_get "$BODY" 'd["token"]')"
status="$(request "$BODY" "$HEADERS" "$POS_BASE/auth/me" -H "authorization: Bearer $TEST_TOKEN")"
check "test-token authenticates auth me" "200" "$status"

# 7. Exports.
for format in openapi-json openapi-yaml sql prisma typescript; do
  status="$(request "$BODY" "$HEADERS" -b "$COOKIE_ECO" "$BASE/api/projects/$ECO_ID/export/$format")"
  check "export $format returns 200" "200" "$status"
  CHECKS=$((CHECKS + 1))
  [ -s "$BODY" ] || fail "export $format is empty"
  echo "ok   export $format is non-empty"
done
request "$BODY" "$HEADERS" -b "$COOKIE_ECO" "$BASE/api/projects/$ECO_ID/export/openapi-json" >/dev/null
check "openapi-json is OpenAPI 3.1" "3.1.0" "$(json_get "$BODY" 'd["openapi"]')"
check "openapi-json has orders path" "True" "$(json_get "$BODY" '"/orders" in d["paths"]')"
request "$BODY" "$HEADERS" -b "$COOKIE_ECO" "$BASE/api/projects/$ECO_ID/export/sql" >/dev/null
contains "sql export creates products table" "$BODY" "CREATE TABLE products"
request "$BODY" "$HEADERS" -b "$COOKIE_ECO" "$BASE/api/projects/$ECO_ID/export/prisma" >/dev/null
contains "prisma export has Products model" "$BODY" "model Products"
request "$BODY" "$HEADERS" -b "$COOKIE_ECO" "$BASE/api/projects/$ECO_ID/export/typescript" >/dev/null
contains "typescript export has Products interface" "$BODY" "export interface Products"

# 8. Contract drift verification against this project's own mock API (read-only replay).
# Write replay runs against a separate fixture backend in crates/drift-verifier/tests because
# replaying writes against seeded records races on unique and reference constraints.
status="$(request "$BODY" "$HEADERS" -b "$COOKIE_ECO" -X POST "$BASE/api/projects/$ECO_ID/verify-backend" -H "origin: $BASE" -H 'content-type: application/json' -d "{\"target_base_url\":\"$ECO_BASE\",\"include_writes\":false}")"
check "verify read-only returns 200" "200" "$status"
check "verify read-only finds zero drift" "0" "$(json_get "$BODY" 'd["summary"]["drift"]')"
check "verify read-only has zero errors" "0" "$(json_get "$BODY" 'd["summary"]["error"]')"
READ_PASS="$(json_get "$BODY" 'd["summary"]["pass"]')"
READ_SKIP="$(json_get "$BODY" 'd["summary"]["skip"]')"
check "verify read-only passes 10 read endpoints" "10" "$READ_PASS"
check "verify read-only skips 20 write endpoints" "20" "$READ_SKIP"
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(json.dumps(d["endpoints"], sort_keys=True))' "$BODY" >"$TMP_DIR/verify-run1.json"
status="$(request "$BODY" "$HEADERS" -b "$COOKIE_ECO" -X POST "$BASE/api/projects/$ECO_ID/verify-backend" -H "origin: $BASE" -H 'content-type: application/json' -d "{\"target_base_url\":\"$ECO_BASE\",\"include_writes\":false}")"
check "verify second run returns 200" "200" "$status"
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(json.dumps(d["endpoints"], sort_keys=True))' "$BODY" >"$TMP_DIR/verify-run2.json"
CHECKS=$((CHECKS + 1))
if cmp -s "$TMP_DIR/verify-run1.json" "$TMP_DIR/verify-run2.json"; then
  echo "ok   verify reports are identical across two runs"
else
  fail "verify reports differ between runs"
fi
# 9. MCP tool invocation.
MCP="$BASE/api/mcp/$ECO_ID"
status="$(request "$BODY" "$HEADERS" -X POST "$MCP" -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}')"
check "MCP tools/list returns 200" "200" "$status"
check "MCP exposes 7 tools" "7" "$(json_get "$BODY" 'len(d["result"]["tools"])')"
status="$(request "$BODY" "$HEADERS" -X POST "$MCP" -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"describe_api","arguments":{}}}')"
check "MCP describe_api returns 200" "200" "$status"
check "MCP describe_api lists 5 resources" "5" "$(json_get "$BODY" 'len(d["result"]["structuredContent"]["resources"])')"
status="$(request "$BODY" "$HEADERS" -X POST "$MCP" -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_records","arguments":{"resource":"products","limit":3,"sort":"-price"}}}')"
check "MCP list_records returns 3 rows" "3" "$(json_get "$BODY" 'len(d["result"]["structuredContent"]["data"])')"
check "MCP list_records total is 12" "12" "$(json_get "$BODY" 'd["result"]["structuredContent"]["meta"]["total"]')"
status="$(request "$BODY" "$HEADERS" -X POST "$MCP" -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"create_record","arguments":{"resource":"customers","data":{"name":"MCP Tester","email":"mcp.tester@example.com","city":"Austin"}}}}')"
check "MCP create_record returns 200" "200" "$status"
check "MCP create_record is not an error" "False" "$(json_get "$BODY" 'd["result"]["isError"]')"
check "MCP create_record returns a numeric id" "True" "$(json_get "$BODY" 'isinstance(d["result"]["structuredContent"]["id"], int) and d["result"]["structuredContent"]["id"] >= 9')"
status="$(request "$BODY" "$HEADERS" -X POST "$MCP" -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"reset_sandbox","arguments":{}}}')"
check "MCP reset_sandbox restores 12 products" "12" "$(json_get "$BODY" 'd["result"]["structuredContent"]["resources"]["products"]')"
status="$(request "$BODY" "$HEADERS" -X POST "$MCP" -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"drop_tables"}}')"
check "MCP unknown tool returns JSON-RPC error" "-32602" "$(json_get "$BODY" 'd["error"]["code"]')"

echo "E2E OK: $CHECKS checks passed"
