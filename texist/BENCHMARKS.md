# Texist benchmarks

The `anchor_comparison` target replays editor actions using Texist and
editor-core 0.4.1. It reports the cost of an entire action, such as accepting a
completion or updating an outline after a rename.

Run from the repository root:

```bash
mkdir -p benchmarks
cargo bench --locked --manifest-path texist/Cargo.toml --bench anchor_comparison -- \
  --color never > benchmarks/anchor-comparison-full-results.txt
```

The results go to `benchmarks/anchor-comparison-full-results.txt`. That directory
is ignored by Git. Cargo compilation messages and Criterion progress stay in
the terminal. The [crate README](README.md#benchmarks) summarizes the results.

Pass a group or case name to run a subset:

```bash
cargo bench --locked --manifest-path texist/Cargo.toml --bench anchor_comparison -- typing_with_outline --color never > typing-results.txt
```

The benchmark checks fixture results before registering their timing cases.
To run only those checks without starting Criterion:

```bash
cargo bench --locked --manifest-path texist/Cargo.toml --bench anchor_comparison -- --validate
```

Criterion uses the optimized bench profile, 30 samples, a one-second warm-up,
and a three-second target measurement time per case. It writes estimates and
samples to `texist/target/criterion/` with Cargo's default target directory.
The HTML report is in `report/index.html` under that directory. Keep
`Cargo.lock`, the command, and the machine and compiler details with published
measurements.

## Editor workflows

The two deterministic ASCII fixtures contain short Rust-like functions. One
outline range per function supplies two retained endpoints. Spaces, identifiers
and function boundaries come from the fixture text. The fixtures have equal byte
and Unicode scalar offsets.

| Source fixture | Text | Lines with content or separators | Outline endpoints | Rename sites | Selection boundaries |
| --- | ---: | ---: | ---: | ---: | ---: |
| `module` | 9,431 bytes | 498 | 160 | 7 | 3,220 |
| `large_file` | 95,790 bytes | 4,978 | 1,600 | 60 | 32,180 |

| Criterion group | One measured iteration | Implementation paths |
| --- | --- | --- |
| `typing_with_outline` | 14 consecutive keystrokes, including one backspace, at a retained caret. Four repaints read the endpoints for seven nearby functions and the caret. | Texist calls the anchor-based `StructuralEdit::apply_edit`. Editor-core applies each `TextDelta` to the sorted suffix beginning at the caret. |
| `rename_with_outline` | Replace every call of one helper in a file with a longer name, then repaint the seven visible outline ranges. | Texist sends original coordinates to `StructuralEdit::batch_apply_edit`, which plans these within-leaf edits together and refreshes affected prefixes once. The editor-core adapter walks sorted `TextAnchor` values and completed delta edits once, since the rename doesn't touch an outline endpoint. The fixture checks the result against native `TextAnchor::apply_delta` too. |
| `rename_with_retained_caret` | Repeat the file-wide rename while a left-biased caret sits at the start of one replacement. | The caret stays before the replacement, so Texist keeps it in the fast leaf batch. The caret participates in the same affinity and snapshot checks as the native delta. |
| `rename_same_length` | Rename the same helper to an identifier of equal length, then repaint the outline. | Texist can retain cached prefixes whose complete summaries remain equal. |
| `snap_selection_drag` | Ten drag positions around the active function name, with a change of direction. Each snaps to the nearest whitespace-delimited token edge. | Texist starts a moving `BstBoundaryCursor` at the focused cut and reuses its current bracket. Editor-core keeps its sorted offset index and walks from the last hit as the pointer moves. |
| `accept_completion` | Insert one completion and register two tab stops and the final caret. Existing outline positions follow the insertion. | Texist resolves and inserts at the retained caret through a `BstSessionMut`, then creates all five known cuts with sorted batch subdivision. Editor-core updates the affected anchors with its native delta and registers fields through `SnippetSession::new`. |
| `clip_unicode_diagnostics` | Clip 24 visible placeholder diagnostics to wrapped line segments in a 480-row, 23,690-byte localization file with 40 section bookmarks. The fixture includes BMP characters and supplementary characters. | Texist measures individual point-bound clipping, building and using a row window, and reusing a row window prepared before timing. The editor-core lanes are labeled `editor_core_line_index` for scalar row origins and `editor_core_cached_row_starts` for UTF-16. The UTF-16 lane uses a caller-owned row-start array built before timing. |
| `paint_outline_viewport` | Lay out seven visible outline ranges, clip them to the viewport, and measure their overlap with the selection. | Texist measures resolving per pass, preparing one snapshot for the current paint, and reusing a snapshot prepared before timing. Editor-core reads its retained offsets directly. |
| `query_visible_folds` | Read wholly visible folds across five neighboring viewports. | Texist finds candidate pairs through existing cut groups. Editor-core uses `IntervalTree::query_range` and filters for full containment. |
| `delete_folded_functions` | Delete four complete functions and query the surviving visible folds. | Both models discard folds fully inside the deleted text and shift surviving ones. The deletion edges are in gaps, so no fold straddles either edge. |
| `clustered_cut_growth` | Discover 12 successive cuts near one function. Compare incremental insertion with an explicit whole-tree repack after the first six cuts. | Both lanes use the raw BST. The repack cost is included in the second lane. |

The edit traces read the visible outline window, and the drag trace walks
nearby boundaries. The structural edit cases
time anchor maintenance and viewport reads. The source text, text deltas,
template parsing, initial indexes, and output capacity for caller-owned
buffers are prepared outside the measured action. The fixtures start compact.
The public anchor model and raw trees use sorted shared-descent subdivision.
Each measured edit trace starts with fresh state and carries its changes
through to the final action in that trace.

Sorted subdivision splits the completion leaf around median field boundaries.
Creating those same boundaries in source order one at a time would deepen a
single branch and grow the implicit tree storage.

The editor-core rename adapter relies on the invariant that all replacements
are in function bodies and all outline endpoints are outside those ranges.
The typing and rename traces preserve the retained anchors. The fold-deletion
fixture compares pairs and intervals wholly inside or outside the deleted
block, where the two removal policies agree.

## Position and span algebra

The `viewport_positions` and `viewport_spans` groups exercise typed algebra
over 16 consecutive function entries. The sequence of requests is fixed, and
each request consumes its own operands and emits one result. Fixture checks
also exercise every operation on every operand pair before timing. The
editor-core side uses `TextAnchor`, `LineIndex` and scalar operations on the
corresponding coordinates. Same-row and same-base operations can stay relative
until an absolute coordinate is needed.

| API | Representations exercised | Operations |
| --- | --- | --- |
| Positions | Anchor, absolute position, extent from an anchor or absolute offset, line start, line end, point | Resolve, compare, and the six comparison predicates |
| Spans | Anchor bounds, absolute bounds, retained pair, extent and offset span from an anchor or absolute offset, bounds of either extent form, row, point prefix, line-start bounds, line-end bounds, point bounds | Resolve endpoints, resolve size, intersect, measure intersection, form a contiguous union, measure union |

The byte-coordinate lanes cover each public operation and representation family.
The Unicode workflow also measures scalar and UTF-16 point-bound intersection
on the rope. The suite reports timing for these traces. Memory, parser and
text mutation throughput, and tree shape after long editing histories are
outside its scope. The clustered-cut case measures occupancy-related growth
through elapsed time and includes the explicit repack where used.
