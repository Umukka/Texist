# Adaptive SumTree

`AdaptiveSumTree<T>` stores an ordered sequence of segments as tree leaves.
Each node stores the number of descendant leaves and their composable
summary. Internal summaries combine left and right children in document order.
The tree uses implicit heap indices, and structural replacements can move
leaves between slots.
[Implementation](../../texist/src/sumtree/adaptive.rs)

## Summary and lookup

A segment supplies a `Summary` with an identity and associative combination.
The tree locates leaves by ordinal or by an additive measure of a summary.
At an exact seam, lookup can prefer either adjacent leaf. A leaf's rank and
prefix summary come from preceding subtrees along its path.
[Segment traits](../../texist/src/sumtree/segment.rs)

`SumTreeCursor` supports nearby traversal and falls back to tree descent for
distant lookups. Traversal cost follows the tree height, with additional local
work depending on the segment and operation.

## Replacement

Replacing the same number of leaves preserves the affected tree slots.
Changing the leaf count can promote surviving nodes and rebuild a subtree to
keep the implicit storage layout compact. Treat a raw `LeafIndex` as a
location in the current topology and reacquire it after structural changes.

The adaptive tree is used by rope and anchor backends, which define their own
segment limits and edit policies. See [Adaptive SumTree backends](../backends/anchored_adaptive_sumtree.md).
