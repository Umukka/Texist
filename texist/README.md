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
texist = "0.7.2"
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

The editor-session and anchor-only results below are from the November 22,
2026 run against shipped Texist 0.7.0 commit `4c5d609`. The standalone-rope
table uses the latest aligned 10-workload run on shipped Texist 0.7.2.
Timing tables show Criterion point estimates in milliseconds. Each editor-session
suite has 14 replay cases; the rope-only suite has four distinct edit cases
and six query workloads. Replay timings exclude construction, which is
measured separately. See [benchmark workloads and reproduction](BENCHMARKS.md).

### Rope editor sessions

The replay includes edits, anchor maintenance, selections, fold and diagnostic
resolution, and viewport reads. The session uses persistent reuse unless its
case name specifies otherwise.
The coding-medium variants and frame/edit sweeps use 10,000 lines and 1,000
anchors; navigation density cases use 100,000 lines and the retained-anchor
count shown.

| Case | Rope BST | Leaf APL rope | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 0.745 | 1.251 | 7.450 |
| Structural medium (10k lines, 10k anchors) | 7.445 | 13.349 | 55.019 |
| Navigation large (100k lines, 100k anchors) | 3.038 | 2.597 | 54.889 |
| Coding medium, persistent reuse | 1.413 | 0.925 | 6.707 |
| Coding medium, no reuse | 6.828 | 6.369 | 59.705 |
| Coding medium, frame-local reuse | 2.392 | 3.123 | 17.813 |
| Frame/edit ratio 1 | 0.958 | 0.763 | 3.437 |
| Frame/edit ratio 2 | 1.083 | 0.856 | 4.424 |
| Frame/edit ratio 5 | 1.267 | 0.859 | 4.027 |
| Frame/edit ratio 10 | 1.169 | 0.887 | 4.418 |
| Frame/edit ratio 30 | 1.245 | 1.059 | 5.015 |
| Navigation, 100 anchors | 3.556 | 4.186 | 31.204 |
| Navigation, 1,000 anchors | 2.840 | 4.511 | 23.571 |
| Navigation, 10,000 anchors | 3.254 | 4.205 | 34.455 |

Rope BST had the lowest point estimate in 6 cases and Leaf APL rope in 8.
Editor-core was slower in all 14 cases: 3.18–18.07× Rope BST's time and
4.12–21.14× Leaf APL rope's time.

### Anchor-only sessions

The anchor suite measures anchor maintenance without text storage or line
indexing. Each backend receives the same row starts.

| Case | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 0.290 | 0.228 | 0.296 |
| Structural medium (10k lines, 10k anchors) | 7.003 | 3.725 | 3.400 |
| Navigation large (100k lines, 100k anchors) | 0.493 | 0.354 | 6.581 |
| Coding medium, persistent reuse | 0.222 | 0.159 | 0.595 |
| Coding medium, no reuse | 1.008 | 1.264 | 1.028 |
| Coding medium, frame-local reuse | 0.467 | 0.386 | 0.598 |
| Frame/edit ratio 1 | 0.196 | 0.150 | 0.435 |
| Frame/edit ratio 2 | 0.245 | 0.150 | 0.622 |
| Frame/edit ratio 5 | 0.257 | 0.345 | 0.425 |
| Frame/edit ratio 10 | 0.266 | 0.308 | 0.661 |
| Frame/edit ratio 30 | 0.505 | 0.522 | 0.670 |
| Navigation, 100 anchors | 0.302 | 0.222 | 0.225 |
| Navigation, 1,000 anchors | 0.322 | 0.200 | 0.581 |
| Navigation, 10,000 anchors | 0.405 | 0.217 | 1.399 |

Chunked APL had the lowest point estimate in 9 cases, Anchor BST in 4, and
editor-core in 1. On the 100,000-anchor navigation case, Chunked APL was
18.6× faster than editor-core.

### BST boundary cursor

These measurements time 256 nearest-boundary queries using one cursor, with
cursor construction included. Nearby and monotone query sequences are quick;
scattered queries can walk many intervening cuts. The benchmark has no
cursorless comparison, so these numbers characterize the cursor workloads
rather than a speedup over fresh lookups.

| Model and fixture | Local jitter | Monotone | Scattered |
| --- | ---: | ---: | ---: |
| Anchor BST, structural medium | 11.464 µs | 9.853 µs | 5.501 ms |
| Anchor BST, navigation large | 13.633 µs | 6.663 µs | 53.474 ms |
| Rope BST, structural medium | 21.439 µs | 10.452 µs | 12.672 ms |
| Rope BST, navigation large | 51.276 µs | 14.906 µs | 290.360 ms |

### Standalone rope

This suite measures text storage without application anchors. Edit timings
exclude construction. Edit rows replay the shared session's text edits only;
row-start rows issue 32 windows of 60 rows, and range-read rows issue 64 owned
range reads.

| Workload | Rope BST | SumTreeRope | editor-core LineIndex | Ropey 1.6.1 |
| --- | ---: | ---: | ---: | ---: |
| Coding small — edit replay | 0.380 | 0.236 | 0.214 | 0.176 |
| Coding small — row starts | 0.171 | 0.186 | 1.779 | 0.600 |
| Coding small — range reads | 0.029 | 0.030 | 0.077 | 0.058 |
| Coding medium — edit replay | 0.432 | 0.234 | 0.242 | 0.202 |
| Structural medium — edit replay | 3.173 | 7.490 | 2.214 | 1.893 |
| Structural medium — row starts | 0.152 | 0.165 | 1.726 | 0.927 |
| Structural medium — range reads | 0.034 | 0.033 | 0.060 | 0.049 |
| Navigation large — edit replay | 0.299 | 0.141 | 0.093 | 0.103 |
| Navigation large — row starts | 0.115 | 0.141 | 2.402 | 1.199 |
| Navigation large — range reads | 0.030 | 0.035 | 0.104 | 0.071 |

Ropey had the lowest edit-replay median in three of four cases; editor-core
was lowest for navigation large. Rope BST had the lowest row-start median on
all three fixtures. Range-read medians were close between the Texist ropes;
their intervals overlap on coding small and structural medium.

### Heap memory

These selected profiles report requested heap memory on the benchmark thread
in MiB. Operation peak includes memory retained from setup. Operation
allocations include the full new size on reallocations.

| Workload | Backend | Setup peak | Operation peak | Operation allocations | Allocation calls |
| --- | --- | ---: | ---: | ---: | ---: |
| Rope navigation, 100k anchors | Rope BST | 44.215 | 44.221 | 0.012 | 138 |
| Rope navigation, 100k anchors | Leaf APL rope | 19.741 | 11.581 | 0.532 | 478 |
| Rope navigation, 100k anchors | editor-core | 5.078 | 5.113 | 0.034 | 37 |
| Anchor navigation, 100k anchors | Anchor BST | 13.842 | 13.843 | <0.001 | 2 |
| Anchor navigation, 100k anchors | Chunked APL | 7.243 | 7.244 | <0.001 | 2 |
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
| Standalone local edits | 2 document sizes | SumTreeRope (1), Ropey (1) | SumTreeRope (1), Ropey (1) |
| Standalone distributed edits | 2 document sizes | SumTreeRope (1), editor-core (1) | SumTreeRope (2) |
| Standalone row starts | 2 document sizes | Rope BST (2) | Rope BST (2) |
| Standalone range reads | 2 document sizes | SumTreeRope (1), Ropey (1) | SumTreeRope (1), Rope BST (1) |
| Rope-session replay | 14 workloads | Leaf APL (11), editor-core (3) | Leaf APL (11), Rope BST (3) |
| Rope-session setup | 3 document sizes | editor-core (3) | editor-core (3) |
| Rope feature resolution | 5 fixtures | editor-core (5) | editor-core (5) |
| Anchor-session replay | 14 workloads | editor-core (10), Chunked APL (3), Anchor BST (1) | editor-core (8), Anchor BST (5), Chunked APL (1) |
| Anchor-session setup | 3 document sizes | editor-core (3) | editor-core (3) |
| Anchor feature resolution | 5 fixtures | editor-core (5) | editor-core (5) |

These are per-Criterion-iteration counts from the November 22 whole-process
`perf stat` run.
They include startup, warm-up, harness work, and setup; an iteration can also
contain batches of edits or queries. Compare matching workloads and interpret
the counters with the timing measurements. See the
[benchmark guide](BENCHMARKS.md) for commands and details.

## Long-term goals

Texist aims to grow from text and anchor structures into a broader foundation
for building editors:

- **Structured document trees:** develop an efficient document-tree engine for
  Notion-style editors, where documents contain nested blocks and richer
  structured content.
- **Transactional undo and redo:** support grouped edits that can be committed,
  reversed, and replayed consistently.
- **General editor infrastructure:** build reusable components and primitives
  that help power complete editor experiences, beyond text storage and anchors.

## Further reading

- [Boundary Subdivision Tree design](docs/bst.md)
- [Chunked APL design](docs/chunked-apl.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
