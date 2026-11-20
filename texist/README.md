# Texist

Texist is a Rust library for tracking positions and ranges through text edits.
Use `RopeBst2D` to store UTF-8 text and persistent anchors in one Boundary
Subdivision Tree (BST), or use a structural anchor model with text storage
you already own. `SumTreeRope` stores text in adaptive chunks. `LeafAplSumTreeRope` keeps anchors local
to each text leaf, with a maximum leaf size of 2 KiB.

Add Texist to your `Cargo.toml`:

```toml
[dependencies]
texist = "0.6.0"
```

## Example

Track a byte position in an existing document without copying the document into
the anchor model. The anchor uses `After` affinity, so it follows text inserted
at its position.

```rust
use texist::{
    anchor::bst::structural::StructuralAnchorBst1D,
    model::{
        AbsolutePosition, TextSize,
        anchor::{AnchorAffinity, CreateAnchor, DestroyAnchor, PositionResolution},
        unit::ByteUnit,
    },
};

let mut document = StructuralAnchorBst1D::with_size(TextSize::new(8));
let at = AbsolutePosition::<ByteUnit>::new(3);
let anchor = document.create_anchor(at, AnchorAffinity::After);

document.insert(at, TextSize::new(2));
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
    model::{AbsolutePosition, BoundsSpan, EditText, ReadTextSpan, TextEdit, TextOffset, unit::CharUnit},
    rope::sumtree_rope::SumTreeRope,
};

let mut rope = SumTreeRope::from_text("a🙂c");
let at = AbsolutePosition::<CharUnit>::new;
let edit = TextEdit::new(at(1), TextOffset::new(1), "β");
rope.try_apply_edit(edit).unwrap();
assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(3))), "aβc");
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

- [Benchmark results in the repository README](https://codeberg.org/umukka/Texist/src/branch/main/README.md#benchmarks)
- [Benchmark workloads and reproduction](BENCHMARKS.md)

## Further reading

- [Boundary Subdivision Tree design](docs/bst.md)
- [Chunked APL design](docs/chunked-apl.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
