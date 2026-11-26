# Fixed SumTree

`FixedSumTree<S, M>` stores an ordered sequence in a fixed number of leaf
slots. It allocates one array for internal summaries and another for leaf
slots. Each leaf keeps its segments in a `SmallVec<S, 1>`, plus a cached
summary and optional metadata. Branch summaries compose child summaries in
document order.
[Implementation](../../texist/src/sumtree/fixed.rs)

## Lookup and updates

`prefix` returns the summary of all slots before a slot, and `locate` descends
the tree using an additive projection of the summaries. At an exact seam,
lookup can prefer either side. Updating segments refreshes the edited leaf's
summary and the path to the root.

The number of slots remains fixed after construction. Segment vectors may
grow within a slot, but edits do not add or remove slots. The tree is useful
when a stable partition and direct leaf metadata are more important than
changing the tree's shape.
