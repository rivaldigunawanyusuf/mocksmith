#!/usr/bin/env bash
# Reproducible AST extraction accuracy benchmark (K5).
#
# Runs the labeled fixture suite in crates/ast-engine/tests/fixtures/accuracy through
# crates/ast-engine and prints precision and recall for endpoint extraction plus unresolved
# call reporting. Matching rule: same file, same HTTP method, same normalized path template
# (parameter names normalized to {}, trailing slash removed).
#
# Usage: benchmarks/ast-accuracy.sh
# Output: benchmarks/results/ast-accuracy.txt

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

RESULTS_DIR="$ROOT/benchmarks/results"
OUTPUT="$RESULTS_DIR/ast-accuracy.txt"
mkdir -p "$RESULTS_DIR"

RAW="$(mktemp)"
trap 'rm -f "$RAW"' EXIT

cargo test -q -p ast-engine --test accuracy -- --nocapture >"$RAW" 2>&1 || {
  cat "$RAW" >&2
  exit 1
}

{
  echo "Mocksmith AST extraction accuracy benchmark"
  echo "measured_at=$(date '+%Y-%m-%d %H:%M:%S %Z')"
  echo "git_commit=$(git rev-parse --short HEAD)"
  echo "command=cargo test -p ast-engine --test accuracy -- --nocapture"
  echo "fixture_dir=crates/ast-engine/tests/fixtures/accuracy"
  echo "matching_rule=same file, same HTTP method, same normalized path template"
  grep -E "^(fixtures:|expected call sites:|TP:|Precision:|Recall:|Unresolved)" "$RAW"
} >"$OUTPUT"

echo "Wrote $OUTPUT"
cat "$OUTPUT"
