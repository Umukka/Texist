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
texist = "0.6.1"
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

Anchor handles belong to the model that created them. Deleting a nonempty
range destroys anchors strictly inside it, plus anchors at either edge whose
affinity points into the deleted range. If either endpoint of a pair is
deleted, the pair and both of its endpoint anchors are destroyed. Use handles
only while they are live and only with their originating model.

Call `rebalance_tree()` to repack the whole tree while keeping existing
handles. Between passes, tree shape and memory use depend on the order and
locality of subdivisions.

Create a CAPL with `ChunkedApl::with_size(document_size, initial_chunk_size)`.
Both sizes are `TextSize<ByteUnit>` values.
Each chunk has a stable identity and can grow or shrink with edits. A model
created with zero bytes starts with one chunk. Pair ownership is stored
directly on endpoint entries and can cross chunk boundaries.

## Checked edits

Import `model::EditText` for checked rope methods such as `try_insert`,
`try_replace`, and `try_apply_edit`. The plain names panic on invalid input.
`TextEdit`
holds a base position, signed selection offset, and replacement text.
`TextEditBatch` shares one offset and replacement across positions in the
original document. Use `replace` or `batch_replace` for explicit bounds.
`TextLength` measures
the document as a `TextSize<U>`, and `VisitRowStarts` visits consecutive
LF-delimited row starts on models that support line lookup.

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

## Benchmarks

These results are from the November 21, 2026 run for Texist 0.6.1. Timing
tables show Criterion point estimates in milliseconds. Each editor-session
suite has 14 cases; the editor-session-rope-only suite has eight workloads. Replay timings
exclude construction, which is measured separately. See
[benchmark workloads and reproduction](BENCHMARKS.md).

### Rope editor sessions

The replay includes edits, anchor maintenance, selections, fold and diagnostic
resolution, and viewport reads. The session uses persistent reuse unless its
case name specifies otherwise.
The coding-medium variants and frame/edit sweeps use 10,000 lines and 1,000
anchors; navigation density cases use 100,000 lines and the retained-anchor
count shown.

| Case | Rope BST | Leaf APL rope | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 1.392 | 1.708 | 7.555 |
| Structural medium (10k lines, 10k anchors) | 14.995 | 19.377 | 32.673 |
| Navigation large (100k lines, 100k anchors) | 3.079 | 4.464 | 31.356 |
| Coding medium, persistent reuse | 1.563 | 1.124 | 7.404 |
| Coding medium, no reuse | 7.380 | 10.698 | 75.134 |
| Coding medium, frame-local reuse | 3.860 | 3.774 | 21.723 |
| Frame/edit ratio 1 | 1.404 | 1.092 | 4.526 |
| Frame/edit ratio 2 | 1.245 | 0.831 | 4.321 |
| Frame/edit ratio 5 | 1.376 | 1.175 | 5.023 |
| Frame/edit ratio 10 | 1.412 | 1.172 | 4.807 |
| Frame/edit ratio 30 | 1.599 | 1.505 | 4.370 |
| Navigation, 100 anchors | 3.270 | 4.463 | 35.007 |
| Navigation, 1,000 anchors | 4.364 | 4.395 | 26.783 |
| Navigation, 10,000 anchors | 3.210 | 4.448 | 30.979 |

Rope BST and Leaf APL rope each had the lowest point estimate in 7 of 14
cases. Across these cases, editor-core took 2.18–10.71× as long as Rope BST
and 1.69–7.84× as long as Leaf APL rope.

### Anchor-only sessions

The anchor suite measures anchor maintenance without text storage or line
indexing. Each backend receives the same row starts.

| Case | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 0.476 | 0.349 | 0.477 |
| Structural medium (10k lines, 10k anchors) | 6.671 | 5.673 | 19.325 |
| Navigation large (100k lines, 100k anchors) | 0.422 | 0.382 | 18.071 |
| Coding medium, persistent reuse | 0.297 | 0.424 | 0.706 |
| Coding medium, no reuse | 1.410 | 0.942 | 1.116 |
| Coding medium, frame-local reuse | 0.705 | 0.566 | 0.809 |
| Frame/edit ratio 1 | 0.324 | 0.293 | 0.898 |
| Frame/edit ratio 2 | 0.339 | 0.265 | 0.819 |
| Frame/edit ratio 5 | 0.310 | 0.272 | 0.676 |
| Frame/edit ratio 10 | 0.346 | 0.325 | 0.930 |
| Frame/edit ratio 30 | 0.564 | 0.402 | 0.935 |
| Navigation, 100 anchors | 0.422 | 0.347 | 0.309 |
| Navigation, 1,000 anchors | 0.400 | 0.351 | 0.392 |
| Navigation, 10,000 anchors | 0.358 | 0.356 | 2.228 |

Chunked APL had the lowest point estimate in 12 of 14 cases. Anchor BST and
editor-core each led one. On the 100,000-anchor navigation case, Chunked APL
was 47.3× faster than editor-core.

### Standalone rope

This suite measures text storage without application anchors. Edit timings
exclude construction.

| Workload | Lines | Rope BST | SumTreeRope | editor-core LineIndex | Ropey 1.6.1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Local edits | 10,000 | 0.202 | 0.130 | 0.126 | 0.127 |
| Distributed edits | 10,000 | 0.526 | 0.197 | 0.294 | 0.339 |
| Row starts | 10,000 | 0.159 | 0.147 | 1.424 | 0.622 |
| Range reads | 10,000 | 0.043 | 0.034 | 0.069 | 0.055 |
| Local edits | 100,000 | 0.248 | 0.109 | 0.150 | 0.135 |
| Distributed edits | 100,000 | 0.626 | 0.437 | 0.488 | 0.462 |
| Row starts | 100,000 | 0.123 | 0.139 | 1.374 | 0.647 |
| Range reads | 100,000 | 0.044 | 0.038 | 0.063 | 0.049 |

SumTreeRope led 6 of 8 workloads by point estimate. Editor-core LineIndex led
10,000-line local edits, and Rope BST led 100,000-line row starts.

### Heap memory

These selected profiles report requested heap memory on the benchmark thread
in MiB. Operation peak includes memory retained from setup. Operation
allocations include the full new size on reallocations.

| Workload | Backend | Setup peak | Operation peak | Operation allocations | Allocation calls |
| --- | --- | ---: | ---: | ---: | ---: |
| Rope navigation, 100k anchors | Rope BST | 53.849 | 44.221 | 0.012 | 138 |
| Rope navigation, 100k anchors | Leaf APL rope | 19.741 | 11.581 | 0.532 | 478 |
| Rope navigation, 100k anchors | editor-core | 5.078 | 5.113 | 0.034 | 37 |
| Anchor navigation, 100k anchors | Anchor BST | 16.632 | 13.843 | <0.001 | 2 |
| Anchor navigation, 100k anchors | Chunked APL | 9.843 | 7.244 | <0.001 | 2 |
| Anchor navigation, 100k anchors | editor-core | 2.386 | 2.386 | <0.001 | 2 |
| Distributed rope edits, 100k lines | Rope BST | 10.837 | 6.916 | 1.478 | 1,096 |
| Distributed rope edits, 100k lines | SumTreeRope | 9.718 | 5.358 | 1.421 | 693 |
| Distributed rope edits, 100k lines | editor-core LineIndex | 5.499 | 5.634 | 0.135 | 138 |
| Distributed rope edits, 100k lines | Ropey | 5.499 | 5.634 | 0.135 | 138 |

In 100,000-anchor rope navigation, Leaf APL rope's operation peak was about
74% lower than Rope BST's. Editor-core used the least heap in both navigation
cases.

### Hardware counters

The Linux `perf stat` matrix profiles each operation and applicable model.
The table counts how often each model had the fewest cache misses or branch
misses across the listed workloads.

| Operation group | Workloads | Fewest cache misses | Fewest branch misses |
| --- | ---: | --- | --- |
| Standalone local edits | 2 document sizes | SumTreeRope (2) | SumTreeRope (1), editor-core (1) |
| Standalone distributed edits | 2 document sizes | SumTreeRope (1), editor-core (1) | SumTreeRope (2) |
| Standalone row starts | 2 document sizes | Rope BST (2) | Rope BST (2) |
| Standalone range reads | 2 document sizes | Rope BST (1), Ropey (1) | Rope BST (2) |
| Rope-session replay | 14 workloads | editor-core (9), Leaf APL (4), Rope BST (1) | Leaf APL (9), Rope BST (5) |
| Rope-session setup | 3 document sizes | editor-core (3) | editor-core (3) |
| Rope feature resolution | 5 fixtures | editor-core (5) | editor-core (5) |
| Anchor-session replay | 14 workloads | editor-core (9), Chunked APL (4), Anchor BST (1) | editor-core (8), Anchor BST (5), Chunked APL (1) |
| Anchor-session setup | 3 document sizes | editor-core (3) | editor-core (3) |
| Anchor feature resolution | 5 fixtures | editor-core (5) | editor-core (5) |

These are per-Criterion-iteration counts from whole-process `perf stat` totals.
They include startup, warm-up, harness work, and setup; an iteration can also
contain batches of edits or queries. Compare matching workloads and interpret
the counters with the timing measurements. See the
[benchmark guide](BENCHMARKS.md) for commands and details.

## Further reading

- [Boundary Subdivision Tree design](docs/bst.md)
- [Chunked APL design](docs/chunked-apl.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
