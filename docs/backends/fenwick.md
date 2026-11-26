# Fenwick-backed anchor and rope models

These backends use the [Fenwick tree](../data-structures/fenwick.md) to index fixed-identity chunks.

## AnchorFenwick

`AnchorFenwick1D` tracks persistent byte positions using length-only edits.
`AnchorFenwick2D` also indexes LF-delimited lines. Both are aliases of
`AnchorFenwick<C>`. Pair either variant with a text buffer that applies
the same edits.

AnchorFenwick partitions the document's coordinate space into a fixed number
of chunks and stores each anchor relative to one chunk. Chunk sizes can change, and chunks can become empty, but chunks are
never created, removed, or reordered after construction.

## Construction and coordinate lookup

Construct a 1D model with `AnchorFenwick1D::with_size(size, initial_chunk_size)`. The
initial size and chunk size use `TextSize<ByteUnit>`. The chunk size must be
nonzero. AnchorFenwick creates `ceil(size / initial_chunk_size)` chunks, with at least
one chunk for an empty document. The last chunk may be shorter than the
requested size.

A Fenwick tree stores the current byte size of every chunk. It supports
prefix-size queries and position-to-chunk lookup in logarithmic time. The
Fenwick storage is allocated once as a boxed slice. Edits update weights for
the chunks they touch.

Each anchor stores its chunk number and a local handle. Resolving an anchor
looks up its local entry, then adds the prefix size of all preceding chunks.
The local entry stores its byte position, affinity, and optional owning pair.
The handle keeps its identity through edits. When a collapse moves an
anchor to a different chunk, the model redirects the original handle.
Destroying an anchor releases its handle for later reuse.

Within a slot, packed anchors use pages of up to 256 entries. A slot can
hold multiple pages even when all its anchors are coincident. The slot's
handle table tracks their entries across moves and deletions. Edits still
scan the live anchors in each affected slot. Allocated pages remain available
for reuse until the model is dropped, so memory for pages follows the peak
anchor count in each slot.

Coordinates are byte positions. The structural variants rely on the caller
to validate UTF-8 boundaries and keep edits synchronized with external text.
A custom `AnchorFenwickChunk` can own UTF-8 text and validate split points.
Use `from_chunks` to provide the payloads and `try_replace_chunk_content`
to update them and relocate anchors in one operation.

## Text-owning chunks

`RopeFenwick1D` and `RopeFenwick2D` store UTF-8 text directly over the
Fenwick tree. `AnchoredRopeFenwick1D` and `AnchoredRopeFenwick2D` specialize
`AnchorFenwick` with the same text chunks and add anchor relocation and
pair ownership. Both families use `EditText` and count bytes, Unicode
scalars, and UTF-16 code units. The 2D variants also count LF bytes and
support row and viewport reads.

`from_text` starts with UTF-8-aligned chunks of at most 4 KiB. Use
`with_chunk_size` to choose the initial partition size. Each Fenwick slot
keeps an inline text payload and spills to multiple payloads when a piece
exceeds 4 KiB. Splits preserve UTF-8 boundaries. Removing a slot's text
collapses its payload storage back to one empty piece.
[Fenwick rope implementation](../../texist/src/backends/fenwick/rope/mod.rs)

## Line indexing

Construct a 2D index with `AnchorFenwick2D::with_segment` and a borrowed
`StructuralSegment2D` containing the byte length and sorted LF offsets.
`AnchorFenwick2D::from_text` measures that metadata from a string slice.
Each 2D chunk stores its LF offsets relative to its start. Its Fenwick
summary adds both the byte and LF counts.

Use `TextLineCount` and `TextLineIndex<ByteUnit>` to get the number of
lines and map byte positions to rows. The model also resolves row bounds,
line starts and ends, and points with byte columns. An LF belongs to its
preceding row, and a trailing LF creates an empty final row.

Both variants accept `StructuralEdit` and `StructuralEditBatch` through
`StructuralEditModel`. The 2D variant uses `new_lines` for the replacement's
LF byte offsets. The 1D variant ignores that field. Both use the same
anchor and pair rules.

## Chunk seams and affinity

Fenwick slots keep their identities as text pieces and anchor pages split within them.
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

The 1D convenience method `try_replace_bounds` accepts forward or reversed bounds and a replacement byte
length. It checks that the range lies within the document and that the new
document size fits in `u32` before changing any chunks. It then visits only the
chunks intersecting the range, from right to left.

For each affected chunk, AnchorFenwick computes local edit bounds and relocates its
anchors using the shared deletion coverage and affinity rules. A covered
anchor is destroyed or collapses to the seam according to the behaviour
selected at creation. Anchors after the edit shift by the net byte
change. The first affected chunk receives the inserted length. Each changed
chunk updates its Fenwick weight, and the model updates the total size once the
edit completes.

The 1D convenience method `try_batch_replace` accepts disjoint spans in the original document
coordinates. It sorts them if needed, checks bounds, overlap, and final size
before applying edits from right to left. This preserves the meaning of every
span as a snapshot coordinate. Touching spans and repeated insertions at the
same coordinate are permitted.

The structural variants store no replacement text and rely on the caller for UTF-8 validation. When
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

If an edit destroys either endpoint of a pair, AnchorFenwick removes the pair
and its other endpoint as well. A pair created with `Collapse` keeps both
endpoint handles. The edit's affinity rules decide whether endpoints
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

AnchorFenwick works well when callers want compact anchor storage with predictable,
fixed chunk identity. The number of Fenwick slots stays fixed as the document grows or shrinks. Choose an initial chunk size appropriate for the
document and expected anchor distribution. `StructuralAnchorBst1D` offers a
tree-backed alternative when anchor positions need structural subdivisions.
