# SumTree rope backends

## AdaptiveSumTreeRope

`AdaptiveSumTreeRope1D` supports offset operations, and
`AdaptiveSumTreeRope2D` adds line indexing. Both store UTF-8 text in chunks
capped at 4 KiB and can merge small chunks with neighbors. The edit planner
uses an in-place path when the affected chunk can retain its shape. Larger
changes assemble the changed text, compute safe cuts, and install replacement
chunks. A batch can combine nearby edits and apply groups from right to left
in snapshot coordinates.
[Storage and edit planning](../../texist/src/backends/sumtree/storage/edit.rs)

## Fixed SumTree backends

`FixedSumTreeRope1D` and `FixedSumTreeRope2D` keep UTF-8 text in fixed SumTree
slots. `with_chunk_size` controls the initial partition. Pieces split at
UTF-8 boundaries within their slot when they exceed 4 KiB.
`AnchoredFixedSumTreeRope1D` and `AnchoredFixedSumTreeRope2D` keep anchor
metadata in the same leaf slots, so piece splits preserve handles.
`FixedSumTreeAnchor1D` and `FixedSumTreeAnchor2D` track anchors over external
text using byte lengths. The 2D variant also stores LF offsets.
[Shared fixed-slot storage](../../texist/src/backends/fenwick/slots.rs)

The fixed layout fits documents that stay near their usual size and anchor
distribution. This can include large documents with many anchors. Sustained
growth in one region can leave a slot holding many pieces and anchors,
increasing the local work even when the total document size stays steady.
The initial slot size sets the partition. The 4 KiB split threshold controls
text pieces within that partition.

### Text snapshots

Snapshot wrappers are available for both dimensions of the BST, Fenwick,
Fixed SumTree, and Adaptive SumTree ropes, including the anchored variants.
Prefix the backend name with `Snapshot`, for example
`SnapshotFixedSumTreeRope2D` or `SnapshotAnchoredAdaptiveSumTreeRope2D`.
Construct a wrapper with `from_text` or move an existing rope into
`from_rope`. Use `EditText` to edit and `snapshot()` to retain the current
text. The returned `TextSnapshot` supports typed span reads, line queries,
and writing to a stream. Anchor operations act on the live rope.

Capturing a snapshot shares the slot directory. Edits copy the text of
affected chunks, and the first edit to a shared version copies the directory
of chunk references. Each wrapper keeps a separate copy of live text for
snapshots. Snapshot reads scan chunk summaries, while `as_rope()` exposes
the live rope's indexed reads. The standalone 2D Fixed SumTree wrapper
mirrors the existing live slots. The other wrappers track edits in their
own UTF-8 chunks and scan their summaries to resolve snapshot coordinates.

The [anchored adaptive rope](anchored_adaptive_sumtree.md) uses adaptive
leaves and has a separate anchor migration policy.
