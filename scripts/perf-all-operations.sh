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
crate_dir=$(cd "$script_dir/../texist" && pwd)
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
    coding_small coding_medium_persistent structural_medium steady_state navigation_large
  )
  rope_backends=(texist_rope_bst texist_adaptive_sumtree_rope texist_fixed_sumtree_rope texist_rope_fenwick editor_core_line_index ropey crop xi_rope)
  for case in "${rope_cases[@]}"; do
    for backend in "${rope_backends[@]}"; do
      run_case editor-session-rope-only "$backend" "editor-session-rope-only/$case/$backend"
    done
  done
  for case in coding_small structural_medium navigation_large; do
    for operation in row_starts range_reads; do
      for backend in "${rope_backends[@]}"; do
        run_case editor-session-rope-only "$backend" "editor-session-rope-only/$operation/$case/$backend"
      done
    done
  done
  query_backends=(texist_rope_bst texist_adaptive_sumtree_rope texist_fixed_sumtree_rope texist_rope_fenwick)
  for operation in text_queries snapshots; do
    for backend in "${query_backends[@]}"; do
      run_case editor-session-rope-only "$backend" "editor-session-rope-only/$operation/$backend"
    done
  done
fi

session_cases=(
  coding_small structural_medium steady_state navigation_large
  coding_medium_persistent coding_medium_no_reuse coding_medium_frame_local
  ratio_01 ratio_02 ratio_05 ratio_10 ratio_30
  density_100 density_1000 density_10000
)
standard_cases=(coding_small structural_medium navigation_large)
resolution_cases=(structural_medium navigation_large density_100 density_1000 density_10000)

run_session_suite() {
  local suite=$1 case_name backend
  shift

  cargo bench --locked --manifest-path Cargo.toml --bench "$suite" --no-run
  for case_name in "${session_cases[@]}"; do
    for backend in "$@"; do
      run_case "$suite" "$backend" "$suite/$case_name/$backend" "$case_name"
    done
  done
  for case_name in "${standard_cases[@]}"; do
    for backend in "$@"; do
      run_case "$suite" "$backend" "${suite}_setup/$case_name/$backend" "$case_name"
    done
  done
  for case_name in "${resolution_cases[@]}"; do
    for backend in "$@"; do
      run_case "$suite" "$backend" \
        "${suite}_uncached_feature_resolution/$backend" "$case_name" "$case_name"
    done
  done
}

if [[ $selection == all || $selection == editor-session-combined ]]; then
  run_session_suite editor-session-combined texist_rope_bst texist_anchored_adaptive_sumtree_rope \
    texist_anchored_fixed_sumtree_rope texist_anchored_rope_fenwick editor_core
fi

if [[ $selection == all || $selection == editor-session-anchor-only ]]; then
  run_session_suite editor-session-anchor-only texist_anchor_bst texist_anchor_fenwick \
    texist_adaptive_sumtree_anchor texist_fixed_sumtree_anchor texist_anchor_pool editor_core
fi
