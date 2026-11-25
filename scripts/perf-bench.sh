#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/perf-bench.sh <bench-target> <backend> <criterion-filter> [criterion options...]

Targets: editor-session-anchor-only, editor-session-combined, editor-session-rope-only
The selected benchmark executable is profiled with Linux perf stat. Results are
saved under benchmarks/perf/. Set PERF_REPEAT to change perf's process
repeats (default: 3). Criterion options may follow the filter.
EOF
}

if [[ ${1:-} == --help ]]; then
  usage
  exit 0
fi
if [[ $# -lt 3 ]]; then
  usage >&2
  exit 2
fi

bench=$1
backend=$2
filter=$3
shift 3
case "$bench" in
  editor-session-anchor-only|editor-session-combined|editor-session-rope-only) ;;
  *) usage >&2; exit 2 ;;
esac

if ! command -v perf >/dev/null 2>&1; then
  echo "Linux perf was not found in PATH" >&2
  exit 1
fi

repo_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
crate_dir="$repo_dir/texist"
manifest="$crate_dir/Cargo.toml"
cd "$crate_dir"
cargo bench --locked --manifest-path "$manifest" --bench "$bench" --no-run

target_dir=$(cargo metadata --locked --manifest-path "$manifest" --no-deps --format-version 1 \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
prefix=${bench//-/_}
exe=$(find "$target_dir/release/deps" -maxdepth 1 -type f -name "$prefix-*" -executable \
  -printf '%T@ %p\n' | sort -nr | sed -n '1s/^[^ ]* //p')
if [[ -z $exe ]]; then
  echo "Could not locate the compiled benchmark executable for $bench" >&2
  exit 1
fi

slug=$(printf '%s' "$filter" | tr -cs '[:alnum:]_.-' '-')
output_dir="$repo_dir/benchmarks/perf"
mkdir -p "$output_dir"
output="$output_dir/$bench-$backend-$slug.txt"
repeat=${PERF_REPEAT:-3}

printf 'Profiling %s / %s (%s)\nResults: %s\n' "$bench" "$backend" "$filter" "$output"
perf stat -r "$repeat" \
  -e cycles,instructions,cache-references,cache-misses,branches,branch-misses \
  -- env TEXIST_PERF_BACKEND="$backend" TEXIST_PERF_FILTER="$filter" \
  "$exe" --bench "$filter" --color never "$@" 2>&1 | tee "$output"
