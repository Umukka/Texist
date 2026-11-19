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
texist = "0.2.0"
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
| `RopeBST1D` / `RopeBST2D` | Store UTF-8 text and anchors together. Rope coordinates support bytes, Unicode scalar values, and UTF-16 code units. The 2D variant also provides line lookup. |
| `Bst<S>` | Define your own segment and summary types or work directly with boundary handles and sessions. |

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
`RopeBST2D::try_insert` takes an absolute coordinate and reports a byte offset
inside a UTF-8 character or a UTF-16 offset inside a surrogate pair as
`EditError::InvalidSplit`. The existing model traits retain their signatures.

Checked rope batches validate coordinates, sizes, and overlap before editing.
If a later edit hits a structural limit, edits already applied to its right can
remain. If you catch a panic during a mutation, discard the tree and its handles.

## Benchmarks

`editor-session-rope` compares Texist with editor-core 0.4.1 over complete coding,
structural editing, and large-file navigation sessions. Both update text,
persistent marks, selections, folds, and viewport geometry. The replay times
below include cache maintenance and viewport reads. Initial setup is measured
separately.

The anchor suite uses the same traces without text storage or line indexing.
All backends receive the same viewport row starts as inputs. The table shows
Criterion replay point estimates in milliseconds from separate local rope and
anchor runs on November 19, 2026, with persistent reuse and a 60-line viewport.
The recorded anchor run also included an experimental flat APL lane.

| Session | Lines | Anchors | Rope BST | Rope editor-core | Anchor BST | Chunked APL | Anchor editor-core |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Small coding | 801 | 400 | 2.13 | 10.58 | 0.583 | 0.495 | 0.415 |
| Medium coding | 10,000 | 1,000 | 5.47 | 10.53 | 0.758 | 0.450 | 1.27 |
| Structural editing | 10,000 | 10,000 | 24.20 | 47.19 | 9.66 | 9.32 | 8.18 |
| Large navigation | 100,000 | 100,000 | 4.40 | 52.40 | 0.753 | 0.555 | 23.12 |
| Large navigation | 100,000 | 10,000 | 3.45 | 31.75 | 0.566 | 0.543 | 1.55 |
| Large navigation | 100,000 | 1,000 | 5.85 | 27.07 | 0.493 | 0.477 | 0.575 |
| Large navigation | 100,000 | 100 | 102.54 | 32.04 | 0.419 | 0.597 | 0.438 |

At 100,000 anchors, editor-core took about 12 times as long as the Texist
rope, 31 times as long as the anchor BST, and 42 times as long as chunked
APL. Editor-core had the lowest point estimates in anchor-only small coding,
structural editing, and medium coding with viewport reuse disabled. In
navigation with 100 anchors, editor-core led the rope comparison. The
anchor BST and editor-core estimates had overlapping confidence intervals.

On the 100,000-anchor fixture, rope setup took 56.53 ms for the BST and
10.58 ms for editor-core. Anchor-only setup took 27.11 ms for the BST,
63.23 ms for chunked APL, and 9.05 ms for editor-core. In the anchor-only
uncached query test, resolving 100 feature endpoints took 12.78 µs for the
BST, 6.89 µs for chunked APL, and 0.146 µs for editor-core.

Run from the crate directory to measure the current code:

```bash
mkdir -p target/benchmarks
cargo bench --locked --bench editor-session-rope -- \
  --color never > target/benchmarks/editor-session-rope.txt
cargo bench --locked --bench editor-session-anchor -- \
  --color never > target/benchmarks/editor-session-anchor.txt
```

Both targets and their fixtures are included with the source. Raw timing
output is generated locally.

- [Boundary Subdivision Tree design](docs/bst.md)
- [Benchmark workloads and reproduction](BENCHMARKS.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
