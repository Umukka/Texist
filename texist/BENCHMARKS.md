# Texist benchmarks

To reproduce the release report, run all three timing targets, then profile
their memory separately. Run this from the repository root.

```fish
mkdir -p benchmarks && cargo bench --locked --manifest-path texist/Cargo.toml --bench rope-only --bench editor-session-rope --bench editor-session-anchor -- --noplot --color never > benchmarks/timing-results.txt && cargo bench --locked --manifest-path texist/Cargo.toml --features bench-memory --bench rope-only --bench editor-session-rope --bench editor-session-anchor -- --profile-memory > benchmarks/memory-results.txt
```

## Rope storage

The `rope-only` target compares `SumTreeRope`, `RopeBst2D`,
editor-core 0.4.1's rope-backed `LineIndex`, and Ropey 1.6.1 without application
anchors. It measures local edits, distributed edits, 60-row windows, and
owned text range reads on 10,000- and 100,000-line Unicode documents.
All backends use Unicode scalar coordinates. The edit measurements exclude
rope construction, and each workload checks its results against a UTF-8 string.

```bash
mkdir -p benchmarks && cargo bench --locked --manifest-path texist/Cargo.toml --bench rope-only -- --noplot --color never > benchmarks/rope-only-results.txt
```

## Editor sessions

The `editor-session-rope` target replays deterministic editing sessions
over mutable Unicode source files. The `texist_rope_bst` lane uses `RopeBst2D`
and editor-core 0.4.1 uses its rope-backed `LineIndex` and `TextAnchor` values.
The `texist_sumtree_local_apl` lane uses `LeafAplSumTreeRope`, which stores
packed anchors in each text leaf and caps leaves at 2 KiB.
The adapters produce the same text, selections, fold ranges, diagnostics and
viewport positions. The workload measures positional state and viewport
preparation. It supplies editor commands and derived feature positions as
inputs, so parsing, language services, shaping and drawing are outside the
measurement.

The `editor-session-anchor` target uses the same case matrix, actions and
scalar coordinates. The `texist_anchor_bst` lane stores only lengths in
`StructuralAnchorBst1D` and uses sorted anchor creation and its structural
batch edit API.
Editor-core keeps the same sorted `TextAnchor` values and updates the
affected slices. The `texist_chunked_apl` lane initializes
one APL per 1,024 Unicode scalar positions, maintains a Fenwick index over
current chunk lengths, and can reuse resolved feature positions. All three
receive edit lengths and viewport row starts computed before timing. The replay
maintains anchors, tracks selection and fold state, resolves feature endpoints,
and assembles viewport snapshots.
The reference editor validates those results in both suites. Text content
and Unicode index validation apply to the rope suite.

Time either full session matrix from the repository root. Each target has
14 replay configurations.

```bash
mkdir -p benchmarks
cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-rope -- \
  --noplot --color never > benchmarks/editor-session-rope-results.txt
cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-anchor -- \
  --noplot --color never > benchmarks/editor-session-anchor-results.txt
```

Each file contains fixture sizes and Criterion timing measurements.
`TEXIST_SESSION_CASE` selects one named case and `TEXIST_VIEWPORT_LINES`
configures the viewport (default 60). Use the same viewport in runs you want
to compare.

### Focused timing

```fish
env TEXIST_SESSION_CASE=structural_medium cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-rope -- --noplot --color never > benchmarks/editor-session-rope-structural-results.txt
```

Criterion uses 10 samples, a one-second warm-up, and a three-second target
measurement time per case. It writes samples to `texist/target/criterion/`
with Cargo's default target directory.

### Validation and profiling

```bash
cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-rope --bench editor-session-anchor -- --validate

env TEXIST_SESSION_CASE=navigation_large \
  cargo bench --locked --manifest-path texist/Cargo.toml --bench editor-session-rope -- \
  --profile-session > benchmarks/editor-session-rope-navigation-profile.txt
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
They count adapter-level operations through the public APIs. Cache refresh
counts include first fills. Rebase counts track individual edit translations
that change a cached position.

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

With no reuse, layout, selection and diagnostic passes each request their own
viewport geometry. Frame-local reuse shares geometry within one frame.
Persistent reuse keeps the geometry across frames and updates it for edits
that preserve the visible source rows and feature membership. Edits strictly
after the frame and its ranges leave it valid. Edits entirely before it with
the same newline count translate it by the net scalar change. Inline edits
preserve the source row starts' left affinity and the ranges' right affinity.
Structural edits that can change the visible rows or ranges force a refresh.
Scrolling and visible fold changes rebuild geometry. Under persistent reuse,
the BST and chunked APL adapters also retain resolved feature offsets and
translate them through intervening edit transactions when read. Editor-core
reads its maintained scalar offsets directly. All adapters share view-local
scalar caret and selection offsets, which follow edits without creating or
removing anchors.

The BST adapters create initial anchors with sorted subdivision. The
LeafApl adapter creates them in a batch in byte coordinates.
Both Texist rope adapters visit adjacent row starts together and apply
rename transactions through their batch edit APIs.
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

## Memory profiling

Enable memory profiling with `--features bench-memory` and `--profile-memory`.
From the repository root, create the output directory with `mkdir -p benchmarks`.
This command profiles all three targets.

```bash
cargo bench --locked --manifest-path texist/Cargo.toml --features bench-memory --bench rope-only --bench editor-session-rope --bench editor-session-anchor -- --profile-memory > benchmarks/memory-results.txt
```

Each `MEMORY` row reports live bytes at the end of the phase, peak live bytes,
total bytes requested, and successful allocation calls. The operation phase
starts with setup's live bytes and resets the allocation totals. Reallocations
count as a request for the full new size and a release of the old size. These
are requested heap bytes on the benchmark thread. They exclude allocator
overhead, stack memory, and process RSS. Omit the feature for regular timings.

To profile one target, pass only its `--bench` flag. For either editor
session target, use `TEXIST_SESSION_CASE` to select one case.

```fish
env TEXIST_SESSION_CASE=structural_medium cargo bench --locked --manifest-path texist/Cargo.toml --features bench-memory --bench editor-session-rope -- --profile-memory > benchmarks/editor-session-rope-structural-memory.txt
```

## Reading the results

Compare replay times within each suite. The rope suite also maintains text
and line indexing. Criterion's percentage changes compare each backend with
its own previous baseline. [Benchmark results](https://codeberg.org/umukka/Texist/src/branch/main/README.md#benchmarks)
