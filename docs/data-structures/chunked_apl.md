# Chunked APL

`ChunkedApl` is a length-only anchor model. It tracks persistent byte positions
through edits without storing text. Pair it with a text buffer that applies the
same edits, or use `AnchoredSumTreeRope2D` when text and leaf-local anchors should
live together.

APL means Absolute Position List. CAPL partitions the document's coordinate
space into a fixed number of chunks and stores each anchor relative to one
chunk. Chunk sizes can change, and chunks can become empty, but chunks are
never created, removed, or reordered after construction.

## Construction and coordinate lookup

Construct a model with `ChunkedApl::with_size(size, initial_chunk_size)`. The
initial size and chunk size use `TextSize<ByteUnit>`. The chunk size must be
nonzero. CAPL creates `ceil(size / initial_chunk_size)` chunks, with at least
one chunk for an empty document. The last chunk may be shorter than the
requested size.

A Fenwick tree stores the current byte size of every chunk. It supports
prefix-size queries and position-to-chunk lookup in logarithmic time. The
Fenwick storage is allocated once as a boxed slice. Edits update weights for
the chunks they touch.

Each anchor stores its chunk number and a local handle. Resolving an anchor
looks up its local entry, then adds the prefix size of all preceding chunks.
The local entry stores its byte position, affinity, and optional owning pair.
The handle remains associated with the same chunk as edits change its size.
Destroying an anchor releases its local handle, which that chunk may later
reuse.

Coordinates are byte positions. CAPL does not know whether an offset is a
UTF-8 character boundary because it does not own text. The caller must keep
CAPL's edits synchronized with its text storage and only use valid text
boundaries when the text API requires them.

## Chunk seams and affinity

Chunks use stable identities rather than splitting and merging around anchors.
At a seam, a `Before` anchor belongs to the chunk on the left and an `After`
anchor belongs to the chunk on the right. The first and last document
boundaries are assigned to the available edge chunk. An insertion exactly at
a seam is applied to the left chunk. Its byte growth shifts the prefix of the
right chunk, so both anchors at the seam continue to resolve according to
their affinity.

This ownership rule makes an anchor's local handle independent of later
chunk-size changes. Resolving the handle always combines its local position
with the current Fenwick prefix.

## Edits

`try_replace_bounds` accepts forward or reversed bounds and a replacement byte
length. It checks that the range lies within the document and that the new
document size fits in `u32` before changing any chunks. It then visits only the
chunks intersecting the range, from right to left.

For each affected chunk, CAPL computes local edit bounds and relocates its
anchors using the shared `ChunkEdit` rules. Covered anchors are removed
according to their affinity. Anchors after the edit shift by the net byte
change. The first affected chunk receives the inserted length. Each changed
chunk updates its Fenwick weight, and the model updates the total size once the
edit completes.

`try_batch_replace` accepts disjoint spans in the original document
coordinates. It sorts them if needed, checks bounds, overlap, and final size
before applying edits from right to left. This preserves the meaning of every
span as a snapshot coordinate. Touching spans and repeated insertions at the
same coordinate are permitted.

CAPL stores no replacement text and cannot verify text-level validity. When
paired with text, callers should validate and prepare the text edit before
applying the corresponding structural edit. `StructuralSpanEdit` exposes
checked span edits on the anchor index. The caller owns synchronization
with the text buffer.
[External text storage guide](../guides/editing.md#coordinate-with-an-external-text-buffer)

## Anchor and pair ownership

A standalone anchor owns one local anchor entry and can be destroyed directly.
A pair owns two endpoint anchors and one pair record. The endpoints may live
in different chunks. Destroy a pair through its pair handle. Directly
destroying either pair-owned endpoint returns `PairOwnedAnchor`.

If an edit removes either endpoint of a pair, CAPL removes the pair and its
other endpoint as well. The edit's affinity rules decide whether endpoints
on the replaced range's edges survive. An empty insertion removes no anchors.

The start and end sentinels represent document offsets zero and the current
document size. They are not stored in chunk anchor lists and cannot be
destroyed.

## Complexity and tradeoffs

With `C` fixed chunks and `A` anchors in an edited chunk:

- Anchor creation and resolution use `O(log C)` chunk lookup or prefix work,
  plus constant-time local handle lookup.
- An edit updates the Fenwick tree in `O(log C)` per affected chunk and scans
  the anchors in those chunks.
- A batch sorts its spans when needed, then applies them right to left.

CAPL works well when callers want compact anchor storage with predictable,
fixed chunk identity. It does not adapt the number or size of chunks as the
document grows or shrinks. Choose an initial chunk size appropriate for the
document and expected anchor distribution. `StructuralAnchorBst1D` offers a
tree-backed alternative when anchor positions need structural subdivisions.
