#!/bin/sh
set -eu

repo_dir=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
crate_dir="$repo_dir/texist"
cd "$crate_dir"

output_dir="$repo_dir/benchmarks"
mkdir -p "$output_dir"

set -- \
  --bench editor-session-rope-only \
  --bench editor-session-combined \
  --bench editor-session-anchor-only

printf 'Running timing benchmarks...\n'
cargo bench --locked --manifest-path Cargo.toml "$@" \
  -- --color never > "$output_dir/timing-results.txt" 2>&1

printf 'Running memory profiles...\n'
cargo bench --locked --manifest-path Cargo.toml \
  "$@" -- --profile-memory > "$output_dir/memory-results.txt" 2>&1

printf 'Done. Results are under %s\n' "$output_dir"
