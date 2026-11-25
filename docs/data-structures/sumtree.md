# SumTree

`SumTree<T>` stores an ordered sequence of segments as the leaves of a binary
tree. Each node stores the count and composable summary of its descendant
leaves. Branch summaries combine their left and right children in document
order. The tree uses implicit heap indices, and structural replacements can
move leaves between slots.
[Tree implementation](../../texist/src/sumtree/mod.rs)

## Summaries and coordinate lookup

A segment supplies a `Summary` whose empty value is the identity and whose
combination is associative. A caller can locate leaves by ordinal or seek
through the tree with an additive measure of a summary. A rope uses weights
for bytes, Unicode scalars, and UTF-16 units. The 2D variant also counts LF.
For a coordinate exactly at a leaf seam, lookup can prefer either side.
`SumTreeCursor` can walk nearby leaves, with a tree descent for distant
lookups. [Segment traits](../../texist/src/sumtree/segment.rs)

The tree can return a leaf's rank and prefix summary by accumulating
preceding subtrees. A text rope adds leaf-local UTF-8 measurement when
converting units or checking split points. Tree traversal cost follows the
tree height, and local work depends on the leaf and operation.

## Replacement and chunk policy

A leaf update recomputes its summary or propagates an additive delta.
Replacing the same number of leaves preserves the affected tree slots.
Changing the leaf count can promote surviving nodes and rebuild a subtree
to keep the implicit storage layout compact. Treat a raw `LeafIndex` as a
location in the current topology and reacquire it after structural changes.

`SumTreeRope` places UTF-8 text in chunks capped at 4 KiB and can merge
small chunks with neighbors. Cuts are placed at UTF-8 scalar boundaries.
The edit planner uses an in-place path when the affected chunk can retain
its shape. For larger changes it assembles the changed text, computes safe
cuts, and installs replacement chunks. A batch can combine edits in the
same area and apply groups from right to left in snapshot coordinates.
[Rope storage and planning](../../texist/src/rope/sumtree_storage/edit.rs)

Choose `SumTreeRope1D` for offset operations or `SumTreeRope2D` for those
operations plus line indexing. Both use the same tree and edit planner as
the [anchored SumTree rope](anchored_sumtree.md).
