# Anchored Adaptive SumTree rope

`AnchoredAdaptiveSumTreeRope` combines UTF-8 text with anchors packed into the
leaves of an [AdaptiveSumTree](../data-structures/adaptive_sumtree.md). Its 1D and 2D aliases share the
same anchor storage. The 2D policy adds LF counts to the tree summaries.
The current implementation caps each text leaf at 2 KiB.
[Rope implementation](../../texist/src/backends/sumtree/anchor/rope.rs)

## Identity and lookup

Each leaf has an internal slot for a dense vector of anchors. A dense entry
holds a leaf-local byte offset, affinity, and the public anchor identity.
The public handle indexes a document-wide pool entry, which locates the
current leaf slot and dense entry and records any pair owner. The leaf slot
also records its current SumTree index. To resolve a handle, add the leaf's
prefix summary to the corresponding measure of the text before the local
byte offset. At a seam, creation places a `Before` anchor on the left and
an `After` anchor on the right when both leaves exist.
[Anchor lookup](../../texist/src/backends/sumtree/anchor/anchors.rs)

A pair owns two anchors, which can be in different leaves. Removing an
anchor with a dense swap updates the moved entry's pool location. When a
selected endpoint causes a pair to be removed, the rope also releases the
other endpoint, including one in a leaf outside the edited range.

## Editing and migration

A replacement that fits in place can update the leaf text, relocate its
anchors, and propagate the summary delta. A structural replacement computes
new chunk boundaries and redistributes surviving dense entries. It updates
their pool locations and records new tree indices for leaves moved by the
replacement. The caller continues using the same live anchor handles.
Snapshot batch edits can relocate anchors once for a group of changes to
the same leaf. [Anchor migration and edits](../../texist/src/backends/sumtree/anchor/edit.rs)

Edit cost depends on the replacement text, the affected leaves, and the
number of anchors they contain. This backend is suited to applications that
want text and persistent anchors together with adjustable chunk seams. A
[BST rope](../data-structures/bst.md) represents retained positions as tree boundaries, while
[AnchorFenwick](fenwick.md) tracks anchors over external text.

## Anchors over external text

`AdaptiveSumTreeAnchor1D` tracks byte anchors while your editor owns the
text. Initialize it with `with_size`, then apply the matching structural
change whenever the text changes. Its adaptive leaf storage can change shape
as edits move anchors between leaves.

`AnchoredAdaptiveSumTree<S>` is the generic form. Provide a segment type
that implements `Segment` and the relevant `SumTreeAnchorSegment<U>`
capabilities to use custom payloads.
