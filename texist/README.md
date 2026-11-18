# Texist

Texist is a Rust library for tracking positions and ranges through text edits.
It provides both an anchor model that leaves text storage to the caller and a
UTF-8 rope that manages text and anchors in the same tree.

Both models use a **Boundary Subdivision Tree (BST)**. Leaves hold consecutive
segments. Internal nodes represent cuts between those segments and can be
referenced by stable handles. Each node caches a summary of its subtree and of
the text preceding it, so resolving a known boundary does not require walking
from the root.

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

## Benchmarks

The Criterion suite compares Texist with editor-core 0.4.1 on editor
workflows and on viewport-sized position and span operations. Results below
are point estimates for one complete iteration.

These representative results were measured with Rust 1.99.1 and unyk 0.2.1
on an AMD Ryzen 7 3700U running x86_64 Linux. New runs use the unyk version
in the current lockfile. The module fixture contains about 9.4 KB of
source and 160 outline endpoints.

| Module workload | Texist | editor-core |
| --- | ---: | ---: |
| Type 14 keystrokes and update the outline | 8.26 µs | 11.52 µs |
| Rename a helper to a longer name | 4.21 µs | 1.52 µs |
| Rename a helper to a name of the same length | 1.65 µs | 1.67 µs |
| Snap a selection across ten pointer moves | 130 ns | 64 ns |
| Paint the outline using prepared positions | 53 ns | 44 ns |
| Query visible folds across five viewports | 6.25 µs | 0.93 µs |
| Delete four folded functions and query the remaining visible folds | 5.21 µs | 0.85 µs |

In the large-file fixture, with about 96 KB of source and 1,600 outline
endpoints, Texist took 106 µs for typing and 17.7 µs for a same-length rename.
Editor-core took 145 µs and 24.4 µs respectively. When a longer rename started
at a retained caret, Texist took 39.0 µs and editor-core took 29.7 µs.

The prepared-outline row measures reuse of resolved positions. Building the
Texist snapshot and painting cost 134 ns together. In a separate raw-tree case,
twelve clustered cuts took 21.01 µs with incremental creation and 2.94 µs with
a whole-tree repack after the first six cuts. The 2.94 µs includes the repack.

Run from the crate directory to reproduce the full suite:

```bash
mkdir -p target/benchmarks
cargo bench --locked --bench anchor_comparison -- \
  --color never > target/benchmarks/anchor-comparison.txt
```

The harness and fixtures are included with the source. Raw timing output is
generated locally.

- [Boundary Subdivision Tree design](docs/bst.md)
- [Benchmark workloads and reproduction](BENCHMARKS.md)
- [Changelog](CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
