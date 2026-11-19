# Texist

Texist is a Rust library for tracking positions and ranges through text edits.
Use `RopeBst2D` to store UTF-8 text and persistent anchors in one Boundary
Subdivision Tree (BST), or use a structural anchor model with text storage
you already own. `SumTreeRope` stores text in adaptive chunks and can be
paired with a separate anchor model.

Add Texist to your `Cargo.toml`:

```toml
[dependencies]
texist = "0.5.0"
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

let mut document = StructuralAnchorBst1D::with_size(8);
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
| `anchor::apl::Apl` | Track byte positions and ranges in a packed list. Anchors resolve directly, and edits update the stored offsets. |
| `anchor::chunked::Chunked<Apl>` | Track byte positions in independent APL chunks. Local edits visit the intersecting chunks, and a prefix index resolves global offsets. |
| `StructuralAnchorBst2D` | Track byte positions and line information supplied by the caller. |
| `RopeBst1D` / `RopeBst2D` | Store UTF-8 text and anchors together. Rope coordinates support bytes, Unicode scalar values, and UTF-16 code units. The 2D variant also provides line lookup. |
| `SumTreeRope` | Store UTF-8 text in adaptive chunks with byte, scalar, UTF-16, and line coordinates. |
| `AnchoredSumTree<A>` | Pair a `SumTreeRope` with a byte-coordinate anchor model. Use `ChunkedAplSumTreeRope` for the chunked APL pairing. |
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

Create a chunked APL with `Chunked::<Apl>::with_size(document_bytes, initial_chunk_bytes)`.
Each chunk has a stable identity and can grow or shrink with edits. A model
created with zero bytes starts with one chunk. Implement the public
`ChunkModel` trait to use another local anchor store.

## Checked edits

Use `model::EditText` to edit a rope through a shared interface. `TextEdit`
holds a span and replacement text. `TextEditBatch` applies the same
replacement to disjoint spans in the original document. `TextLength` measures
the document in a specific unit, and `VisitRowStarts` visits consecutive
LF-delimited row starts on models that support line lookup.

```rust
use texist::{
    model::{AbsolutePosition, BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::CharUnit},
    rope::SumTreeRope,
};

let mut rope = SumTreeRope::from_text("a🙂c");
let at = AbsolutePosition::<CharUnit>::new;
let edit = TextEdit::new(BoundsSpan::new(at(1), at(2)), "β");
EditText::apply_edit(&mut rope, edit).unwrap();
assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(3))), "aβc");
```

The shared methods return operation-specific errors. For example, editing at
a UTF-16 offset inside a surrogate pair returns an invalid split error.
Concrete methods document their own error types. A checked BST edit that
reaches a storage limit can leave part of the edit applied. If a panic is
caught during a mutation, discard the affected model and its handles.

`AnchoredSumTree<A>` supports checked text edits when its anchor model
implements `StructuralSpanEdit`. APL and Chunked APL implement this
contract, so an anchor edit that returns an error leaves both anchors and text
unchanged.

## Benchmarks

- [Benchmark results in the repository README](https://codeberg.org/umukka/Texist/src/branch/main/README.md#benchmarks)
- [Benchmark workloads and reproduction](BENCHMARKS.md)

## Further reading

- [Boundary Subdivision Tree design](docs/bst.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
