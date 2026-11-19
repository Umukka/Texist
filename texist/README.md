# Texist

Texist is a Rust library for tracking positions and ranges through text edits.
It provides both an anchor model that leaves text storage to the caller and a
UTF-8 rope that manages text and anchors in the same tree.

Both models use a **Boundary Subdivision Tree (BST)**. Leaves hold consecutive
segments. Internal nodes represent cuts between those segments and can be
referenced by stable handles. Each node stores a summary of its own subtree.
Edits refresh the affected ancestor paths. To resolve a known boundary, the
tree reads the summaries of the preceding subtrees that make up its offset.

Add Texist to your `Cargo.toml`:

```toml
[dependencies]
texist = "0.4.0"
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

The concrete BST, anchor, and rope types provide `try_*` methods that return
`texist::bst::EditError` for invalid input or structural limits. For example,
`RopeBst2D::try_insert` takes an absolute coordinate and reports a byte offset
inside a UTF-8 character or a UTF-16 offset inside a surrogate pair as
`EditError::InvalidSplit`. The existing model traits retain their signatures.

Checked rope batches validate coordinates, sizes, and overlap before editing.
If a later edit hits a structural limit, edits already applied to its right can
remain. If you catch a panic during a mutation, discard the tree and its handles.

## Benchmarks

- [Benchmark results in the repository README](https://codeberg.org/umukka/Texist/src/branch/main/README.md#benchmarks)
- [Benchmark workloads and reproduction](BENCHMARKS.md)

## Further reading

- [Boundary Subdivision Tree design](docs/bst.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
