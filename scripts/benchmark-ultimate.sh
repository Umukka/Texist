#!/bin/sh
set -eu

repo_dir=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
crate_dir="$repo_dir/texist"
cd "$crate_dir"

output_dir="$repo_dir/benchmarks"
mkdir -p "$output_dir"

run_logged() {
  log_file=$1
  shift
  fifo_dir=$(mktemp -d "${TMPDIR:-/tmp}/texist-bench.XXXXXX")
  fifo_path="$fifo_dir/output"
  mkfifo "$fifo_path"

  "$@" > "$fifo_path" 2>&1 &
  command_pid=$!
  tee_status=0
  tee "$log_file" < "$fifo_path" || tee_status=$?
  command_status=0
  wait "$command_pid" || command_status=$?

  rm -f "$fifo_path"
  rmdir "$fifo_dir"
  [ "$tee_status" -eq 0 ] || return "$tee_status"
  return "$command_status"
}

set -- \
  --bench editor-session-rope-only \
  --bench editor-session-combined \
  --bench editor-session-anchor-only

printf 'Running timing benchmarks...\n'
cargo bench --locked --manifest-path Cargo.toml --no-run "$@"
run_logged "$output_dir/timing-results.txt" \
  cargo bench --quiet --locked --manifest-path Cargo.toml "$@" -- --color never

printf 'Running memory profiles...\n'
run_logged "$output_dir/memory-results.txt" \
  cargo bench --quiet --locked --manifest-path Cargo.toml "$@" -- --profile-memory

printf 'Running tail latency profiles...\n'
{
  printf 'suite,fixture,backend,action,samples,p50_us,p90_us,p95_us,p99_us,p99_sparse\n'
  cargo bench --quiet --locked --manifest-path Cargo.toml \
    --bench editor-session-combined --bench editor-session-anchor-only -- \
    --profile-latency --latency-no-header
} > "$output_dir/latency.csv"

printf 'Done. Results are under %s\n' "$output_dir"
