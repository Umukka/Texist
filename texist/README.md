# Texist

Texist is a collection of Rust text data structures for editor workloads:
standalone ropes, persistent anchor indexes, and models that combine text with
anchors. Its implementations explore different ways to organize text and
positions, including the Boundary Subdivision Tree (BST), adaptive sum trees,
chunked anchor indexes, and leaf-local packed anchors.

`RopeBst2D` combines UTF-8 text and persistent anchors in one BST.
`SumTreeRope` stores text in adaptive chunks, while `LeafAplSumTreeRope`
stores packed anchors alongside text in leaves capped at 2 KiB. Structural BST
and CAPL models track anchors for text stored elsewhere.

Add Texist to your `Cargo.toml`:

```toml
[dependencies]
texist = "0.9.0"
```

## Example

Track a byte position in an existing document without copying the document into
the anchor model. The anchor uses `After` affinity, so it follows text inserted
at its position.

```rust
use texist::{
    anchor::bst::structural::StructuralAnchorBst1D,
    model::{
        AbsolutePosition,
        anchor::{AnchorAffinity, CreateAnchor, DestroyAnchor, PositionResolution},
        unit::ByteUnit,
    },
};

let mut document = StructuralAnchorBst1D::with_size(ByteUnit::size(8));
let position = ByteUnit::position(3);
let anchor = document.create_anchor(position, AnchorAffinity::After);

document.insert(position, ByteUnit::size(2));
let resolved: AbsolutePosition<ByteUnit> = document.resolve_position(anchor);
assert_eq!(resolved.raw, 5);

document.destroy_anchor(anchor);
```

## Choose a model

| API | Use |
| --- | --- |
| `StructuralAnchorBst1D` | Track byte positions and ranges without keeping a text buffer. |
| `anchor::capl::ChunkedApl` | Track byte positions with the Chunked Absolute Position List (CAPL). Local edits visit the intersecting chunks, and a prefix index resolves global offsets. |
| `StructuralAnchorBst2D` | Track byte positions and line information supplied by the caller. |
| `rope::bst::{RopeBst1D, RopeBst2D}` | Store UTF-8 text and anchors together. Rope coordinates support bytes, Unicode scalar values, and UTF-16 code units. The 2D variant also provides line lookup. |
| `rope::sumtree_rope::SumTreeRope` | Store UTF-8 text in adaptive chunks with byte, scalar, UTF-16, and line coordinates. |
| `rope::leaf_apl::LeafAplSumTreeRope` | Store packed anchors in each text leaf. Leaves hold up to 2 KiB, and live anchor handles survive moves between leaves. |
| `Bst<S>` | Define your own segment and summary types or work directly with boundary handles and cursors. |

The `model` module provides typed positions and spans, including absolute
positions, anchor-relative extents, and bounds whose endpoints share one
position type.

### Choosing a rope backend

Choose `RopeBst2D` when positions must remain stable as text changes. It stores
anchors with the text and also supports line lookup:

```rust
use texist::{
    model::{AbsolutePosition, anchor::{AnchorAffinity, CreateAnchor, PositionResolution}, unit::CharUnit},
    rope::bst::RopeBst2D,
};

let mut rope = RopeBst2D::from_text("hello");
let caret = rope.create_anchor(CharUnit::position(5), AnchorAffinity::After);
rope.insert_or_panic::<CharUnit, _>(caret, "!");

let caret_position: AbsolutePosition<CharUnit> = rope.resolve_position(caret);
assert_eq!(caret_position, CharUnit::position(6));
```

Choose `SumTreeRope` when you need editable text and line-aware reads without
retained anchors. Its adaptive chunks keep text storage independent of anchor
management:

```rust
use texist::{
    model::{BoundsSpan, ReadTextSpan, unit::CharUnit},
    rope::sumtree_rope::SumTreeRope,
};

let mut rope = SumTreeRope::from_text("hello");
rope.insert_or_panic(CharUnit::position(5), "!");

let whole_text = BoundsSpan::new(CharUnit::position(0), CharUnit::position(6));
assert_eq!(rope.read_span(whole_text), "hello!");
```

Anchor handles belong to the model that created them. Deleting a nonempty
range destroys anchors strictly inside it, plus anchors at either edge whose
affinity points into the deleted range. If either endpoint of a pair is
deleted, the pair and both of its endpoint anchors are destroyed. Use handles
only while they are live and only with their originating model.

BST shape follows the order and locality of subdivisions and edits. Handles
remain stable as the tree changes.

Create a CAPL with `ChunkedApl::with_size(document_size, initial_chunk_size)`.
Both sizes are `TextSize<ByteUnit>` values.
Each chunk has a stable identity and can grow or shrink with edits. A model
created with zero bytes starts with one chunk. Pair ownership is stored
directly on endpoint entries and can cross chunk boundaries.

## Checked edits

Import `model::EditText` and pass a `TextEdit` to `try_apply_edit` (or a
`TextEditBatch` to `try_apply_batch`). A zero offset inserts at the base
position; an empty replacement deletes the selected text. The plain `apply_*`
methods panic if an edit fails.
`TextEdit` holds a position of any model-supported kind, a signed selection
offset, and replacement content. `TextEditBatch` shares an offset and content
across positions in the original document. Applying either form returns the
text removed by the edit; batch results follow the input position order.
`StructuralEdit` and `StructuralEditBatch` carry the same position and
offset data plus the new size, without content, for anchor-only models. A
`TextEdit` can produce that structural form or be constructed from it and
matching text.
`TextLength` measures the document as a `TextSize<U>`. `TextLineCount` reports
the LF-delimited line count, `TextLineIndex::line_at` maps an absolute position
to its zero-based line, and `VisitTextLines::read_lines_into` reads a line range
into one string with byte ranges for each line.

```rust
use texist::{
    model::{BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::CharUnit},
    rope::sumtree_rope::SumTreeRope,
};

let mut rope = SumTreeRope::from_text("a🙂c");
let edit = TextEdit::new(
    CharUnit::position(1),
    CharUnit::offset(1),
    "β",
);
rope.try_apply_edit(edit).unwrap();
assert_eq!(
    rope.read_span(BoundsSpan::new(
        CharUnit::position(0),
        CharUnit::position(3)
    )),
    "aβc"
);
```

The shared methods return operation-specific errors. For example, editing at
a UTF-16 offset inside a surrogate pair returns an invalid split error.
Concrete methods document their own error types. A checked BST edit that
reaches a storage limit can leave part of the edit applied. If a panic is
caught during a mutation, discard the affected model and its handles.

Use `SpanSliceBatch::new(&spans)` to pass existing spans into a batch edit.
`PositionSliceBatch` does the same for batches of positions.
`SortedAbsolutePositionBatch::try_from_sorted` checks order once at creation.
Its unsafe `from_sorted_unchecked` constructor accepts a slice whose order
and length the caller has already established.

## Edit history

`LinearEditHistory` stores applied edit records and reports records to undo or
redo. It does not mutate the document itself; apply the returned edits through
the model's `EditText` API.

```rust
use texist::{
    edit_history::{linear::LinearEditHistory, record::EditRecordBuilder},
    model::{BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::ByteUnit},
    rope::sumtree_rope::SumTreeRope,
};

let mut rope = SumTreeRope::from_text("abc");
let mut history = LinearEditHistory::new();

let at = ByteUnit::position(1);
let removed = rope
    .try_apply_edit(TextEdit::replace(at, ByteUnit::offset(1), "X"))
    .unwrap();

let mut record = EditRecordBuilder::new();
record.add_edit(1, "X", removed);
history.record(record.freeze());

let record = history.undo().unwrap();
for edit in record.undo_edits() {
    rope.try_apply_edit(edit).unwrap();
}
assert_eq!(
    rope.read_span(BoundsSpan::new(ByteUnit::position(0), ByteUnit::position(3))),
    "abc"
);

let record = history.redo().unwrap();
for edit in record.redo_edits() {
    rope.try_apply_edit(edit).unwrap();
}
assert_eq!(
    rope.read_span(BoundsSpan::new(ByteUnit::position(0), ByteUnit::position(3))),
    "aXc"
);
```

## Benchmarks

The timing and heap results below are from the November 24, 2026 benchmark run
using the 0.9.0 release-candidate code. Timing tables show Criterion point
estimates in milliseconds. Each editor-session replay has 14 cases; the
standalone-rope suite has four edit cases and six query workloads. Replay
timings exclude construction, which is measured separately. The hardware
counter report is from the November 23 run. See
[benchmark workloads and reproduction](BENCHMARKS.md).

### Rope editor sessions

The replay includes edits, anchor maintenance, selections, fold and diagnostic
resolution, and viewport reads. The session uses persistent reuse unless its
case name specifies otherwise. Both combined Texist models are included.

| Case | Rope BST | SumTree Local APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 1.505 | 1.371 | 5.777 |
| Structural medium (10k lines, 10k anchors) | 13.668 | 25.192 | 39.242 |
| Navigation large (100k lines, 100k anchors) | 3.666 | 3.929 | 45.044 |
| Coding medium, persistent reuse | 1.876 | 1.342 | 8.167 |
| Coding medium, no reuse | 8.601 | 9.562 | 71.287 |
| Coding medium, frame-local reuse | 3.250 | 3.542 | 25.679 |
| Frame/edit ratio 1 | 1.224 | 0.889 | 4.710 |
| Frame/edit ratio 2 | 1.257 | 0.999 | 4.639 |
| Frame/edit ratio 5 | 1.225 | 1.048 | 4.629 |
| Frame/edit ratio 10 | 1.383 | 0.955 | 4.531 |
| Frame/edit ratio 30 | 1.512 | 1.133 | 4.540 |
| Navigation, 100 anchors | 2.974 | 3.407 | 31.954 |
| Navigation, 1,000 anchors | 3.824 | 3.604 | 31.156 |
| Navigation, 10,000 anchors | 2.971 | 3.359 | 30.873 |

Rope BST had the lower Texist point estimate in 7 cases; SumTree Local APL
was lower in 7. Rope BST was faster than editor-core in all 14 replay cases.

### Anchor-only sessions

The anchor suite measures anchor maintenance without text storage or line
indexing. Each backend receives the same row starts.

| Case | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 0.431 | 0.405 | 0.594 |
| Structural medium (10k lines, 10k anchors) | 7.600 | 6.321 | 12.118 |
| Navigation large (100k lines, 100k anchors) | 0.523 | 0.390 | 26.258 |
| Coding medium, persistent reuse | 0.310 | 0.250 | 1.165 |
| Coding medium, no reuse | 2.328 | 1.139 | 1.121 |
| Coding medium, frame-local reuse | 0.586 | 0.378 | 0.718 |
| Frame/edit ratio 1 | 0.295 | 0.298 | 0.820 |
| Frame/edit ratio 2 | 0.312 | 0.249 | 0.673 |
| Frame/edit ratio 5 | 0.408 | 0.314 | 0.817 |
| Frame/edit ratio 10 | 0.375 | 0.314 | 0.967 |
| Frame/edit ratio 30 | 0.505 | 0.619 | 0.996 |
| Navigation, 100 anchors | 0.311 | 0.343 | 0.273 |
| Navigation, 1,000 anchors | 0.392 | 0.446 | 0.355 |
| Navigation, 10,000 anchors | 0.330 | 0.346 | 0.948 |

Chunked APL had the lowest point estimate in 9 cases, Anchor BST in 2, and
editor-core in 3. On the 100,000-anchor navigation case, Chunked APL was about
67× faster than editor-core.

### BST boundary cursor

These measurements time 256 nearest-boundary queries using one cursor, with
cursor construction included. Nearby and monotone query sequences are quick;
scattered queries can walk many intervening cuts. The benchmark has no
cursorless comparison, so these numbers characterize the cursor workloads
rather than a speedup over fresh lookups.

| Model and fixture | Local jitter | Monotone | Scattered |
| --- | ---: | ---: | ---: |
| Anchor BST, structural medium | 19.279 µs | 7.481 µs | 11.191 ms |
| Anchor BST, navigation large | 30.240 µs | 8.360 µs | 89.253 ms |
| Rope BST, structural medium | 31.246 µs | 14.966 µs | 20.968 ms |
| Rope BST, navigation large | 53.540 µs | 18.283 µs | 302.350 ms |

### Standalone rope

This suite measures text storage without application anchors. Edit timings
exclude construction. Edit rows replay the shared session's text edits only;
row-start rows issue 32 windows of 60 rows, and range-read rows issue 64 owned
range reads. The Ropey edit adapter also collects and returns removed text,
matching the Texist edit API.

| Workload | Rope BST | SumTree Rope | editor-core LineIndex | Ropey 1.6.1 |
| --- | ---: | ---: | ---: | ---: |
| Coding small — edit replay | 0.459 | 0.278 | 0.472 | 0.333 |
| Coding small — row starts | 0.121 | 0.110 | 1.543 | 0.753 |
| Coding small — range reads | 0.026 | 0.025 | 0.075 | 0.055 |
| Coding medium — edit replay | 0.504 | 0.322 | 0.451 | 0.389 |
| Structural medium — edit replay | 4.206 | 7.238 | 3.589 | 3.155 |
| Structural medium — row starts | 0.110 | 0.136 | 1.832 | 0.695 |
| Structural medium — range reads | 0.038 | 0.041 | 0.068 | 0.061 |
| Navigation large — edit replay | 0.233 | 0.146 | 0.128 | 0.115 |
| Navigation large — row starts | 0.124 | 0.120 | 1.402 | 0.718 |
| Navigation large — range reads | 0.040 | 0.040 | 0.073 | 0.058 |

With removed-text collection included for every backend, Ropey had the lowest
edit median in two cases, SumTree Rope in two. SumTree Rope had the lowest
row-start and range-read medians in two of three fixtures; Rope BST led the
other fixture in each group.

### Heap memory

These selected profiles report requested heap memory on the benchmark thread
in MiB. Setup and operation are measured separately; operation peak is the
peak observed during the operation phase. Operation allocations include the
full new size on reallocations.

| Workload | Backend | Setup live | Operation live | Operation peak | Operation allocations | Allocation calls |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Rope navigation, 100k anchors | Rope BST | 44.19 | 44.20 | 44.20 | 0.012 | 138 |
| Rope navigation, 100k anchors | SumTree Local APL | 11.27 | 11.58 | 11.58 | 0.532 | 478 |
| Rope navigation, 100k anchors | editor-core | 5.08 | 5.11 | 5.11 | 0.034 | 37 |
| Anchor navigation, 100k anchors | Anchor BST | 13.84 | 13.84 | 13.84 | <0.001 | 2 |
| Anchor navigation, 100k anchors | Chunked APL | 7.24 | 7.24 | 7.24 | <0.001 | 2 |
| Anchor navigation, 100k anchors | editor-core | 2.39 | 2.39 | 2.39 | <0.001 | 2 |
| Standalone rope, navigation large | Rope BST | 2.91 | 3.42 | 3.42 | 0.639 | 380 |
| Standalone rope, navigation large | SumTree Rope | 2.48 | 2.69 | 2.70 | 0.571 | 143 |
| Standalone rope, navigation large | editor-core LineIndex | 2.69 | 2.73 | 2.73 | 0.034 | 35 |
| Standalone rope, navigation large | Ropey | 2.69 | 2.73 | 2.73 | 0.034 | 35 |

In 100,000-anchor navigation, SumTree Local APL's operation peak was about
74% lower than Rope BST's. Editor-core used the least heap among combined
rope models. SumTree Rope retained less heap than the other standalone rope
implementations in this fixture.

### Hardware counters

The Linux `perf stat` matrix profiles each operation and applicable model.
The table counts how often each model had the fewest cache misses or branch
misses across the listed workloads.

| Operation group | Workloads | Fewest cache misses | Fewest branch misses |
| --- | ---: | --- | --- |
| Standalone local edits | 2 document sizes | SumTree Rope (1), Ropey (1) | SumTree Rope (1), Ropey (1) |
| Standalone distributed edits | 2 document sizes | SumTree Rope (1), editor-core (1) | SumTree Rope (2) |
| Standalone row starts | 2 document sizes | Rope BST (2) | Rope BST (2) |
| Standalone range reads | 2 document sizes | SumTree Rope (1), Ropey (1) | SumTree Rope (1), Rope BST (1) |
| Combined-session replay | 14 workloads | Rope BST (2), SumTree Local APL (6), editor-core (6) | Rope BST (5), SumTree Local APL (9) |
| Combined-session setup | 3 document sizes | editor-core (3) | editor-core (3) |
| Rope feature resolution | 5 fixtures | editor-core (5) | editor-core (5) |
| Anchor-session replay | 14 workloads | editor-core (11), Chunked APL (2), Anchor BST (1) | Anchor BST (7), editor-core (6), Chunked APL (1) |
| Anchor-session setup | 3 document sizes | editor-core (3) | editor-core (3) |
| Anchor feature resolution | 5 fixtures | editor-core (5) | editor-core (5) |

These are per-Criterion-iteration counts from the November 23 whole-process
`perf stat` run. They include startup, warm-up, harness work, and setup; an
iteration can also contain batches of edits or queries. Compare matching
workloads and interpret the counters with the timing measurements. See the
[benchmark guide](BENCHMARKS.md) for commands and details.

## Long-term goals

Texist aims to grow from text and anchor structures into a broader foundation
for building editors:

- **Structured document trees:** develop an efficient document-tree engine for
  Notion-style editors, where documents contain nested blocks and richer
  structured content.
- **General editor infrastructure:** build reusable components and primitives
  that help power complete editor experiences, beyond text storage and anchors.

## Further reading

- [Boundary Subdivision Tree design](docs/bst.md)
- [Chunked APL design](docs/chunked-apl.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
