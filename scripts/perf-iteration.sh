#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/perf-iteration.sh <bench-target> <backend> <exact-criterion-id>

Targets: editor-session-anchor-only, editor-session-combined, editor-session-rope-only
Runs one exact Criterion case under Linux perf and reports counters per measured
Criterion iteration. Results are saved under benchmarks/per-iteration/.
Set PERF_MEASUREMENT_TIME (default: 10 seconds) and PERF_SAMPLE_SIZE (default: 10).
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
criterion_id=$3
shift 3
case "$bench" in
  editor-session-anchor-only|editor-session-combined|editor-session-rope-only) ;;
  *) usage >&2; exit 2 ;;
esac

if [[ $criterion_id != */"$backend" ]]; then
  echo "Criterion ID must end with the selected backend: $backend" >&2
  exit 2
fi
if ! command -v perf >/dev/null 2>&1; then
  echo "Linux perf was not found in PATH" >&2
  exit 1
fi

repo_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
crate_dir="$repo_dir/texist"
cd "$crate_dir"
if [[ ${PERF_SKIP_BUILD:-0} != 1 ]]; then
  cargo bench --locked --manifest-path Cargo.toml --bench "$bench" --no-run
fi

target_dir=$(cargo metadata --locked --manifest-path Cargo.toml --no-deps --format-version 1 \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
prefix=${bench//-/_}
exe=$(find "$target_dir/release/deps" -maxdepth 1 -type f -name "$prefix-*" -executable \
  -printf '%T@ %p\n' | sort -nr | sed -n '1s/^[^ ]* //p')
if [[ -z $exe ]]; then
  echo "Could not locate the compiled benchmark executable for $bench" >&2
  exit 1
fi

slug=$(printf '%s' "$criterion_id" | tr -cs '[:alnum:]_.-' '-')
case_label=${PERF_CASE_LABEL:-}
if [[ -n $case_label ]]; then
  slug="$slug-$case_label"
fi
output_dir="$repo_dir/benchmarks/per-iteration"
mkdir -p "$output_dir"
run_output="$output_dir/$bench-$backend-$slug-run.txt"
report="$output_dir/$bench-$backend-$slug.txt"
measurement_time=${PERF_MEASUREMENT_TIME:-10}
sample_size=${PERF_SAMPLE_SIZE:-10}

env_args=(TEXIST_PERF_BACKEND="$backend" TEXIST_PERF_FILTER="$criterion_id")
if [[ $bench == editor-session-anchor-only || $bench == editor-session-combined ]]; then
  session_case=${PERF_SESSION_CASE:-${criterion_id#*/}}
  session_case=${session_case%/*}
  env_args+=(TEXIST_SESSION_CASE="$session_case")
fi

printf 'Profiling exact case %s\nRaw Criterion/perf output: %s\n' "$criterion_id" "$run_output"
LC_ALL=C perf stat \
  -e cycles,instructions,cache-references,cache-misses,branches,branch-misses \
  -- env "${env_args[@]}" "$exe" --bench "$criterion_id" --exact \
  --warm-up-time 0.01 --measurement-time "$measurement_time" --sample-size "$sample_size" \
  --noplot --color never "$@" > "$run_output" 2>&1

python3 - "$target_dir/criterion" "$criterion_id" "$run_output" "$report" "$case_label" <<'PY'
import json
import re
import sys
from pathlib import Path

criterion_root = Path(sys.argv[1])
criterion_id, run_output, report, case_label = sys.argv[2:]
matches = []
for metadata_path in criterion_root.rglob("benchmark.json"):
    if metadata_path.parent.name != "new":
        continue
    metadata = json.loads(metadata_path.read_text())
    if metadata.get("full_id") == criterion_id:
        sample_path = metadata_path.with_name("sample.json")
        if sample_path.is_file():
            matches.append(sample_path)

if not matches:
    raise SystemExit(f"Could not find a Criterion sample for {criterion_id!r}")

# Criterion appends numbered directories when the same ID is registered for
# several selected fixtures. The just-completed exact run owns the newest one.
sample_path = max(matches, key=lambda path: path.stat().st_mtime_ns)
sample = json.loads(sample_path.read_text())
iterations = round(sum(sample["iters"]))
if iterations <= 0:
    raise SystemExit("Criterion reported no measured iterations")

events = {
    "cycles": 0,
    "instructions": 0,
    "cache-references": 0,
    "cache-misses": 0,
    "branches": 0,
    "branch-misses": 0,
}
pattern = re.compile(r"^\s*([\d,]+)\s+([a-z-]+)(?::[a-z]+)?\s*$")
for line in Path(run_output).read_text(errors="replace").splitlines():
    match = pattern.match(line)
    if match:
        event = match.group(2)
        if event in events:
            events[event] = int(match.group(1).replace(",", ""))

missing = [event for event, count in events.items() if count == 0]
if missing:
    raise SystemExit(f"Could not read perf counts for: {', '.join(missing)}")

lines = [
    f"Criterion case: {criterion_id}",
    *([f"Workload case: {case_label}"] if case_label else []),
    f"Measured Criterion iterations: {iterations}",
    "Counters per measured Criterion iteration:",
]
lines.extend(f"  {event}: {count / iterations:.2f}" for event, count in events.items())
lines.extend([
    "",
    "These are whole-process perf totals divided by Criterion's measured iteration",
    "count. They include process startup, Criterion overhead, the short warm-up",
    "iteration, and per-iteration setup used by batched benchmarks.",
    "Treat them as per-iteration estimates, not counters isolated to the timed",
    "benchmark closure or to each edit inside a batch.",
])
Path(report).write_text("\n".join(lines) + "\n")
print("\n".join(lines))
print(f"Report: {report}")
PY
