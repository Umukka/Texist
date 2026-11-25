#!/usr/bin/env bash
set -euo pipefail

repo_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
crate_dir="$repo_dir/texist"
cd "$crate_dir"

output_dir="$repo_dir/benchmarks"
mkdir -p "$output_dir"

bench_targets=(
  --bench editor-session-rope-only
  --bench editor-session-combined
  --bench editor-session-anchor-only
)

printf 'Running timing benchmarks...\n'
cargo bench --locked --manifest-path Cargo.toml "${bench_targets[@]}" \
  -- --color never > "$output_dir/timing-results.txt"

printf 'Running memory profiles...\n'
cargo bench --locked --manifest-path Cargo.toml --features bench-memory \
  "${bench_targets[@]}" -- --profile-memory > "$output_dir/memory-results.txt"

printf 'Done. Results are under %s\n' "$output_dir"
