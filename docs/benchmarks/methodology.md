# Benchmark methodology

To run timing and memory for all three suites, launch the script from the
repository root:

```sh
./scripts/benchmark-ultimate.sh
```

On Unix, the executable selects `/bin/sh` and can be launched from Bash,
Zsh, Fish, Nushell, and other shells. You can also run
`sh scripts/benchmark-ultimate.sh` directly.

The runner first builds the benchmarks with diagnostics on the terminal, then
streams Criterion output to the terminal and saves it in timing and memory logs
under the repository-level `benchmarks/`. It changes into the crate directory
before invoking Cargo.
Criterion writes samples, SVG plots, and HTML reports to its default
`texist/target/criterion/` unless the target directory is configured.

Use `fish scripts/benchmark-ultimate.fish` from Fish, or
`.\scripts\benchmark-ultimate.ps1` from PowerShell. From Windows Command
Prompt, run `.\scripts\benchmark-ultimate.bat`. Hardware-counter profiling is
available separately through the Bash `perf-*` scripts on Linux.

## Rope storage

The `editor-session-rope-only` target compares four 2D Texist ropes with
editor-core 0.4.1's rope-backed `LineIndex`, Ropey 1.6.1, and Crop 0.4.3. It runs without application anchors. Its five edit workloads
use the same initial documents and text edit transactions as representative
editor-session cases, while excluding
anchor maintenance and editor replay. The coding-medium workload uses the
`coding_medium_persistent` fixture; reuse, frame-ratio, and anchor-density
variants are omitted because their rope text and edits are identical. It also
measures 60-row windows and owned text range reads on the `coding_small`,
`structural_medium`, and `navigation_large` documents. Crop
receives native UTF-8 byte coordinates. The other backends receive Unicode
scalar coordinates. On consecutive single edits at the same moving caret,
including steady-state typing and backspacing, the Texist ropes open a
mutation cursor using a scalar position and reuse it with signed byte offsets.
The harness prepares equivalent positions outside the
timed loop and validates row offsets in each backend's unit. Comparisons
with Crop therefore include a difference in coordinate work.
Edit measurements exclude rope construction, and each workload checks its
results against a UTF-8 string.

The rope-only suite also has a `text_queries` group over 4,096 repeated UTF-8
lines. Each Texist rope collects exact matches for `needle🙂` across
the full document, finds the rightmost exact match, and finds the first
whole-word match. Match counts for the exact pattern are checked before
timing. Pass `--all-features` to Cargo to include case-folded counting and
repeated regex search. A `snapshots` case
measures capturing a text snapshot, replacing `alpha` with same-length `bravo`
in the live rope, then reading three retained spans into a reused buffer.
Snapshot setup is outside the timed region. These cases cover the BST,
Adaptive SumTree, Fixed SumTree, and Fenwick Texist ropes, which expose the
query and snapshot APIs.

```bash
mkdir -p benchmarks && cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-rope-only -- --noplot --color never > benchmarks/editor-session-rope-only-results.txt
```

## Editor sessions

The `editor-session-combined` target replays deterministic editing sessions
over mutable Unicode source files using 2D Texist models. Editor-core 0.4.1
uses its rope-backed `LineIndex` and `TextAnchor` values. The adaptive
anchored SumTree packs anchors into text leaves capped at 2 KiB. The fixed
SumTree and Fenwick ropes both initialize 4 KiB slots and split UTF-8 text
pieces within those slots.
The adapters produce the same text, selections, fold ranges, diagnostics and
viewport positions. The workload measures positional state and viewport
preparation. It supplies editor commands and derived feature positions as
inputs, so parsing, language services, shaping and drawing are outside the
measurement.

The `editor-session-anchor-only` target uses the same case matrix, actions and
scalar coordinates. All Texist lanes use 1D models. The BST uses sorted
anchor creation and its structural batch edit API. The adaptive SumTree
starts with leaves of up to 2,048 scalar positions. The fixed SumTree and
Fenwick initialize slots of 1,024 scalar positions. `AnchorPool1D` stores
absolute positions in a pool and scans its live anchors on structural edits.
Editor-core keeps sorted `TextAnchor` values and updates affected slices. All
lanes receive edit lengths and precomputed viewport row starts.
The replay keeps a line count from the trace and its edit deltas. The replay
maintains anchors, tracks selection and fold state, resolves feature endpoints,
and assembles viewport snapshots.
The reference editor validates those results in both suites. Text content
and Unicode index validation apply to the rope suite.
Both session targets include focused BST boundary-navigation workloads on the
`structural_medium` and `navigation_large` fixtures. Each workload uses one
boundary cursor for 256 local-jitter, monotone, or scattered offsets; cursor
construction is included in the timing. SumTree's ordinary multi-chunk range
reads also use its moving coordinate cursor to locate the end leaf from the
start leaf, so the existing `range_reads` suite measures that path in context.

```fish
env TEXIST_SESSION_CASE=structural_medium cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-anchor-only -- 'boundary_navigation/structural_medium'
env TEXIST_SESSION_CASE=structural_medium cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-combined -- 'boundary_navigation/structural_medium'
```

Time either full session matrix from the repository root. Each target has
14 replay configurations.


```bash
mkdir -p benchmarks
cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-combined -- \
  --noplot --color never > benchmarks/editor-session-combined-results.txt
cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-anchor-only -- \
  --noplot --color never > benchmarks/editor-session-anchor-only-results.txt
```

Each file contains fixture sizes and Criterion timing measurements.
`TEXIST_SESSION_CASE` selects one named case and `TEXIST_VIEWPORT_LINES`
configures the viewport (default 60). Use the same viewport in runs you want
to compare.

### Focused timing

```fish
mkdir -p benchmarks
env TEXIST_SESSION_CASE=structural_medium cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-combined -- --noplot --color never > benchmarks/editor-session-combined-structural-results.txt
```

Criterion uses 10 samples, a one-second warm-up, and a three-second target
measurement time per case. Criterion samples use its default
`texist/target/criterion/` directory relative to the benchmark process's working
directory. The all-suite runner changes into the crate directory before running.

### Validation and profiling

```bash
cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-combined --bench editor-session-anchor-only -- --validate

env TEXIST_SESSION_CASE=navigation_large \
  cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-combined -- \
  --profile-session > benchmarks/editor-session-combined-navigation-profile.txt
```

Omit `TEXIST_SESSION_CASE` to profile every case. Profiling runs collect
latency samples and counters with instrumentation enabled. Use Criterion
for uninstrumented replay comparisons. The profile prints total and mean
latency, p50, p95 and p99 by action and for all actions combined. It also
reports frame preparation, individual read passes, and complete frames
split by whether their geometry was rebuilt or reused. A frame classified
as reused can still update selection state or run a scheduled point query.
Counters distinguish native anchor reads, Texist handle lookups, row
positions requested, position cache activity and viewport cache activity.
Row requests in the anchor suite read the supplied viewport input.
They count adapter-level operations through the public APIs. Position cache
hits reuse a value from the current document revision. Refresh counts include
first fills and backend lookups for positions cached before an edit.

### Hardware performance counters

On Linux, `scripts/perf-bench.sh` runs one existing Criterion benchmark under
`perf stat`, repeating the process three times by default. It records cycles,
instructions, cache references and misses, branches, and branch misses in
`benchmarks/perf/`. The launcher changes into `texist/` before running Cargo, so Criterion samples and HTML reports use `texist/target/criterion/`. Pass the script's backend name and a Criterion filter to profile one
implementation and workload. In editor-session suites, setting the selected
backend skips reference validation and avoids constructing other models, so
their setup does not swamp the hardware counters. Normal benchmark runs still
validate every backend. These commands profile feature-position resolution
with 10,000 retained marks on the 10,000-line structural fixture for the
anchor BST, AnchorFenwick, and editor-core. Select `navigation_large` for the
100,000-line, 100,000-mark case, or a `density_*` case to vary mark density:

```fish
env TEXIST_SESSION_CASE=structural_medium scripts/perf-bench.sh editor-session-anchor-only texist_anchor_bst 'uncached_feature_resolution/texist_anchor_bst'
env TEXIST_SESSION_CASE=structural_medium scripts/perf-bench.sh editor-session-anchor-only texist_anchor_fenwick 'uncached_feature_resolution/texist_anchor_fenwick'
env TEXIST_SESSION_CASE=structural_medium scripts/perf-bench.sh editor-session-anchor-only editor_core 'uncached_feature_resolution/editor_core'
```

Use these backend IDs with `TEXIST_PERF_BACKEND` and the perf scripts.

| Suite | Backend ID | Model |
| --- | --- | --- |
| Anchor-only | `texist_anchor_bst` | `StructuralAnchorBst1D` |
| Anchor-only | `texist_anchor_fenwick` | `AnchorFenwick1D` |
| Anchor-only | `texist_adaptive_sumtree_anchor` | `AdaptiveSumTreeAnchor1D` |
| Anchor-only | `texist_fixed_sumtree_anchor` | `FixedSumTreeAnchor1D` |
| Anchor-only | `texist_anchor_pool` | `AnchorPool1D` |
| Anchor-only | `editor_core` | editor-core anchors |
| Rope-only | `texist_rope_bst` | `RopeBst2D` |
| Rope-only | `texist_rope_fenwick` | `RopeFenwick2D` |
| Rope-only | `texist_adaptive_sumtree_rope` | `AdaptiveSumTreeRope2D` |
| Rope-only | `texist_fixed_sumtree_rope` | `FixedSumTreeRope2D` |
| Rope-only | `editor_core_line_index` | editor-core line index |
| Rope-only | `ropey` | Ropey |
| Rope-only | `crop` | Crop |
| Combined | `texist_rope_bst` | `RopeBst2D` |
| Combined | `texist_anchored_rope_fenwick` | `AnchoredRopeFenwick2D` |
| Combined | `texist_anchored_adaptive_sumtree_rope` | `AnchoredAdaptiveSumTreeRope2D` |
| Combined | `texist_anchored_fixed_sumtree_rope` | `AnchoredFixedSumTreeRope2D` |
| Combined | `editor_core` | editor-core line index and anchors |

For example, use `editor-session-rope-only` with backend
`texist_fixed_sumtree_rope` and filter
`editor-session-rope-only/row_starts/coding_small/texist_fixed_sumtree_rope`.

Counters cover the selected benchmark process, including trace construction,
selected-model setup, and Criterion's warm-up and timed samples. For session
replay benchmarks, per-iteration replay setup is also counted, reflecting the
full replay cost even though Criterion reports setup separately. Use matching
filters and environments when comparing implementations. The timing tables
remain the source for latency comparisons; use counters to see changes in CPU,
cache, and branch behavior. Set `PERF_REPEAT=1` to avoid process repeats, or
pass Criterion options after the filter to change sample and measurement times.
`perf` must be installed and permitted to access the requested hardware events.

### Per-iteration counters for one case

Use `perf-all-operations.sh` to profile the replay, setup,
feature-resolution, and standalone query workloads across all three suites.
The Criterion timing suite also includes BST cursor workloads. Run the
hardware-counter matrix from the repository root.

```fish
scripts/perf-all-operations.sh
```

It runs 338 exact model/operation cases by default, using a one-second target
measurement time per case. Set `PERF_MEASUREMENT_TIME` and `PERF_SAMPLE_SIZE`
to change the Criterion run. To run one suite, pass `editor-session-rope-only`,
`editor-session-combined`, or `editor-session-anchor-only`. The reports and raw output
go under `benchmarks/per-iteration/`.

Each report divides whole-process perf totals by Criterion's measured iteration
count. Counts include process startup, Criterion overhead, warm-up, and batch
setup. Some benchmark iterations contain multiple operations: rope edit cases
replay the selected session's text edits, row-start cases query 32 windows,
range-read cases read 64 ranges, and editor-session cases replay the full
session. Thus these measure a benchmark iteration, not one individual
edit/query. Compare the same exact operation and workload across backends; use
the timing estimates alongside these counters.

To profile a single case instead, use `perf-iteration.sh` with its exact
Criterion ID, for example:

```fish
scripts/perf-iteration.sh editor-session-rope-only texist_rope_bst 'editor-session-rope-only/coding_small/texist_rope_bst'
```

| Default session | Initial bytes | Initial lines | Retained marks | Actions |
| --- | ---: | ---: | ---: | --- |
| `coding_small` | 19,666 | 801 | 400 | 1,000 logical coding commands plus viewport events and ten viewport relocations |
| `structural_medium` | 247,537 | 10,000 | 10,000 | 500 edit transactions plus selection, scrolling, fold and viewport events |
| `navigation_large` | 2,487,511 | 100,000 | 100,000 | 1,000 navigation and viewing steps, with additional commands for jumps and viewport events |

Each case starts with a view-local caret, separate from the retained marks. Line counts include the final
empty row. Fixtures contain Unicode identifiers, strings with supplementary
characters, variable line lengths and nested Rust-like scopes. Coding bursts
include forward deletes, backspaces, completions and selection changes.
Structural edits rename across multiple functions, insert blocks, delete
whole functions and retire covered marks. Navigation visits 20 symbol sites
in a fixed seeded order, scrolls in small increments, and edits both near
and far from the viewport. Collapsing a fold hides its interior source rows.
The viewport walks far enough to fill the requested number of visible rows
or reach the end of the file.

| Sweep | Cases | Control |
| --- | --- | --- |
| Cache policy | `coding_medium_no_reuse`, `coding_medium_frame_local`, `coding_medium_persistent` | Same 10,000-line document, 1,000 retained marks and command schedule |
| Frames per edit | `ratio_01`, `ratio_02`, `ratio_05`, `ratio_10`, `ratio_30` | Same coding commands and 650 edit transactions. Only the render schedule varies. These rates are sensitivity tests. |
| Retained marks | `density_100`, `density_1000`, `density_10000`, `navigation_large` | Same 100,000-line document, 20 queried symbols with fold and diagnostic ranges, and exact action sequence. Extra marks exercise retained position maintenance. |

`steady_state` starts with 10,000 lines and 10,000 retained anchors.
It alternates one-character insertions and deletions in 32 nearby functions.
Each sampled frame scrolls to the active function.

The rope-only `paste_tail_reads` group measures 64 short reads near the end
of a large UTF-8 insertion. It compares constructing a rope from the final
text with inserting that text into a rope initialized with two brackets.
Construction and insertion happen before timing. Both variants read the same
character ranges.

With no reuse, layout, selection and diagnostic passes each request their own
viewport geometry. Frame-local reuse shares geometry within one frame.
Persistent reuse keeps the geometry across frames and updates it for edits
that preserve the visible source rows and feature membership. Edits strictly
after the frame and its ranges leave it valid. Edits entirely before it with
the same newline count translate it by the net scalar change. Inline edits
preserve the source row starts' left affinity and the ranges' right affinity.
Structural edits that can change the visible rows or ranges force a refresh.
Scrolling and visible fold changes rebuild geometry. Under persistent reuse,
the Texist anchor adapters also retain resolved feature offsets for the
current document revision and resolve stale entries on demand. Editor-core
reads its maintained scalar offsets directly. All adapters share view-local
scalar caret and selection offsets, which follow edits without creating or
removing anchors.

The BST adapters create initial anchors with sorted subdivision. The
anchored SumTree and Fenwick adapters create them in a batch in byte
coordinates. The Texist rope adapters visit adjacent row starts together
and apply rename transactions through their batch edit APIs.
Editor-core retains its `LineIndex` through all edits and updates sorted
native anchor offsets by shifted slices. Its public line index applies the
individual text replacements in reverse snapshot order. This workload uses
right-biased ranges whose surviving endpoints are outside replaced text.
Whole function deletion retires the corresponding positions in each adapter. This
gives the editor behavior required by the trace while respecting Texist's
deletion semantics and editor-core's native clamping semantics.

All selected traces are validated before timing. The validator checks each
adapter against an independent UTF-8 string and scalar reference model. It
checks lengths, line counts, and selections at every step, compares prepared
and retained frames with authoritative queries, and verifies every retained
anchor at checkpoints. The rope adapters also check the edited text, full
document contents, and scalar and UTF-16 coordinates.

Timed replay starts from freshly prepared state and includes edit application,
cache updates, deferred resolution, and viewport reads. Criterion reports
whole-session time and scheduled action throughput. Setup is measured
separately for the three default sessions. Each target's
`_uncached_feature_resolution` group reads the symbol, fold, and diagnostic
endpoints of the 20 large-file navigation features directly through each
backend. Each iteration reads 100 endpoints with the application position
cache bypassed.

## Tail latency

The full runner writes `benchmarks/latency.csv` for the combined and
anchor-only suites. For each fixture and backend, the profiler replays the
trace 10 times from fresh state by default. It pools individual action and
frame durations before computing nearest-rank p50, p90, p95, and p99 in
microseconds. Setup is outside the timed actions. Rebuilt and reused frames
have separate rows. The sample count is reported, and `p99_sparse` marks
groups with fewer than 100 samples. Empty groups are omitted.

To reproduce one fixture, run from the repository root:

```sh
env TEXIST_SESSION_CASE=structural_medium TEXIST_LATENCY_RUNS=20 \
  cargo bench --quiet --locked --manifest-path texist/Cargo.toml \
  --bench editor-session-combined -- --profile-latency > benchmarks/latency-structural.csv
```

## Memory profiling

Benchmark binaries install the counting allocator. Pass `--profile-memory`
to record allocation counts instead of timings.
The all-suite command above profiles memory for all three targets and stores the
report in `benchmarks/memory-results.txt`.

Each `MEMORY` row reports live bytes at the end of the phase, peak live bytes,
total bytes requested, and successful allocation calls. The operation phase
starts with setup's live bytes and resets the allocation totals. Reallocations
count as a request for the full new size and a release of the old size. These
are requested heap bytes on the benchmark thread. They exclude allocator
overhead, stack memory, and process RSS. During regular timing runs,
the allocator forwards requests to the system allocator with recording disabled.

To profile one target, pass only its `--bench` flag. For either editor
session target, use `TEXIST_SESSION_CASE` to select one case.

```fish
mkdir -p benchmarks
env TEXIST_SESSION_CASE=structural_medium cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-combined -- --profile-memory > benchmarks/editor-session-combined-structural-memory.txt
```

## Reading the results

Compare replay times within each suite. The rope suite also maintains text
and line indexing. Criterion's percentage changes compare each backend with
its own previous baseline. [Benchmark results](results/README.md)
