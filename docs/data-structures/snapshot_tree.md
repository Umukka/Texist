# Persistent snapshot tree

A `TextSnapshot` is a read-only view of the text at the moment you call
`snapshot()`. Capturing it takes constant time because it clones an
`Arc` to the root of an immutable AVL tree. The snapshot wrapper keeps
this tree alongside its live rope, and anchor operations use the live
rope. [Snapshot wrappers](../backends/sumtree_ropes.md#text-snapshots)

## What the tree stores

Leaves own UTF-8 text chunks in document order. Each branch has two
children and caches the combined counts of bytes, Unicode scalars,
UTF-16 code units, and LF bytes. It also stores the subtree height for
balancing and the leaf count for lookup by slot index. [Tree implementation](../../texist/src/backends/snapshot/text/tree.rs)

To read a span, the tree uses the cached counts to descend to its
starting chunk in logarithmic time in the number of leaves. It then
visits the chunks in order. The seek cost is separate from any scanning
within a chunk and the cost of copying out the requested text.
Grapheme lookups scan the prefix from the start of the document because
a cluster can cross a chunk boundary. [Snapshot reads](../../texist/src/backends/snapshot/text/mod.rs) ·
[Grapheme coordinates](../guides/coordinates.md#grapheme-positions)

## What an edit copies

For a byte-range replacement, the wrapper finds the chunks at both
endpoints. It keeps the text before and after the selection in those
chunks, combines it with the replacement, and splits that text into
new chunks. It then joins the new middle with the untouched prefix and
suffix of the tree. The join rebuilds the branches it needs to restore
AVL balance and shares the subtrees it can reuse. [Replacement implementation](../../texist/src/backends/snapshot/text/mod.rs)

The standalone `SnapshotFixedSumTreeRope2D` mirrors the live rope's slot
indices. Refreshing a slot rebuilds its leaf and the path back to the
root while sharing the sibling subtrees. [Fixed SumTree snapshot adapter](../../texist/src/backends/fenwick/rope/snapshot.rs)

An older snapshot keeps its original root. For example, replacing one
chunk can leave the old and new roots pointing to the same subtrees on
either side of the edit. The old chunk stays in memory as long as a
snapshot references it. Dropping a snapshot releases its root reference,
and nodes with no remaining owners are freed.
