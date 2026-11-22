#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/perf-all-operations.sh [all|editor-session-rope-only|editor-session-combined|editor-session-anchor-only]

Profiles every Criterion operation for every backend in the selected suite(s).
Results are written individually under benchmarks/per-iteration/.
Set PERF_MEASUREMENT_TIME (default: 1 second per case) and
PERF_SAMPLE_SIZE (default: 10). The full matrix can take several minutes.
EOF
}

if [[ ${1:-} == --help ]]; then
  usage
  exit 0
fi

selection=${1:-all}
case "$selection" in
  all|editor-session-rope-only|editor-session-combined|editor-session-anchor-only) ;;
  *) usage >&2; exit 2 ;;
esac

script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
crate_dir=$(cd "$script_dir/.." && pwd)
cd "$crate_dir"

if ! command -v perf >/dev/null 2>&1; then
  echo "Linux perf was not found in PATH" >&2
  exit 1
fi

run_case() {
  local bench=$1 backend=$2 criterion_id=$3 session_case=${4:-} case_label=${5:-}
  printf '\n=== %s | %s ===\n' "$bench" "$criterion_id"
  PERF_SKIP_BUILD=1 \
  PERF_MEASUREMENT_TIME=${PERF_MEASUREMENT_TIME:-1} \
  PERF_SAMPLE_SIZE=${PERF_SAMPLE_SIZE:-10} \
  PERF_SESSION_CASE="$session_case" \
  PERF_CASE_LABEL="$case_label" \
    "$script_dir/perf-iteration.sh" "$bench" "$backend" "$criterion_id"
}

if [[ $selection == all || $selection == editor-session-rope-only ]]; then
  cargo bench --locked --manifest-path Cargo.toml --bench editor-session-rope-only --no-run
  rope_cases=(
    coding_small coding_medium_persistent structural_medium navigation_large
  )
  for case in "${rope_cases[@]}"; do
    for backend in texist_rope_bst texist_sumtree editor_core_line_index ropey; do
      run_case editor-session-rope-only "$backend" "editor-session-rope-only/$case/$backend"
    done
  done
  for case in coding_small structural_medium navigation_large; do
    for operation in row_starts range_reads; do
      for backend in texist_rope_bst texist_sumtree editor_core_line_index ropey; do
        run_case editor-session-rope-only "$backend" "editor-session-rope-only/$operation/$case/$backend"
      done
    done
  done
fi

session_cases=(
  coding_small structural_medium navigation_large
  coding_medium_persistent coding_medium_no_reuse coding_medium_frame_local
  ratio_01 ratio_02 ratio_05 ratio_10 ratio_30
  density_100 density_1000 density_10000
)
standard_cases=(coding_small structural_medium navigation_large)
resolution_cases=(structural_medium navigation_large density_100 density_1000 density_10000)

if [[ $selection == all || $selection == editor-session-combined ]]; then
  cargo bench --locked --manifest-path Cargo.toml --bench editor-session-combined --no-run
  backends=(texist_rope_bst texist_sumtree_local_apl editor_core)
  for case_name in "${session_cases[@]}"; do
    for backend in "${backends[@]}"; do
      run_case editor-session-combined "$backend" "editor-session-combined/$case_name/$backend" "$case_name"
    done
  done
  for case_name in "${standard_cases[@]}"; do
    for backend in "${backends[@]}"; do
      run_case editor-session-combined "$backend" "editor-session-combined_setup/$case_name/$backend" "$case_name"
    done
  done
  for case_name in "${resolution_cases[@]}"; do
    for backend in "${backends[@]}"; do
      run_case editor-session-combined "$backend" \
        "editor-session-combined_uncached_feature_resolution/$backend" "$case_name" "$case_name"
    done
  done
fi

if [[ $selection == all || $selection == editor-session-anchor-only ]]; then
  cargo bench --locked --manifest-path Cargo.toml --bench editor-session-anchor-only --no-run
  backends=(texist_anchor_bst texist_chunked_apl editor_core)
  for case_name in "${session_cases[@]}"; do
    for backend in "${backends[@]}"; do
      run_case editor-session-anchor-only "$backend" "editor-session-anchor-only/$case_name/$backend" "$case_name"
    done
  done
  for case_name in "${standard_cases[@]}"; do
    for backend in "${backends[@]}"; do
      run_case editor-session-anchor-only "$backend" "editor-session-anchor-only_setup/$case_name/$backend" "$case_name"
    done
  done
  for case_name in "${resolution_cases[@]}"; do
    for backend in "${backends[@]}"; do
      run_case editor-session-anchor-only "$backend" \
        "editor-session-anchor-only_uncached_feature_resolution/$backend" "$case_name" "$case_name"
    done
  done
fi
