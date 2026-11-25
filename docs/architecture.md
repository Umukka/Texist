# Architecture

Texist provides storage and positional state for applications that already own
their editor event loop. Its public traits describe capabilities so a caller
can depend on the operations it uses. The crate exposes the models under
`rope` and `anchor`, and the underlying trees under `bst` and `sumtree`.
[Crate modules](../texist/src/lib.rs)

## Model layer

`model` defines coordinate units, positions, spans, edit descriptions, and
capability traits. For example, `ReadTextSpan<S>` reads a supported span type,
`PositionResolution<P, U>` resolves a position into a requested unit, and
`EditText<U>` applies an edit expressed in that unit. The supported position
types depend on the backend. Apply the same principle to line and anchor
capabilities when writing generic editor code. [Model module](../texist/src/model/mod.rs)

## Storage and anchors

| Layer | Responsibility |
| --- | --- |
| [BST](data-structures/bst.md) | Maintains a binary subdivision, stable boundary identities, and local segment summaries. |
| [BST anchor models](../texist/src/anchor/bst/mod.rs) | Give boundaries affinity, direct anchor or pair ownership, and positional queries. Structural variants hold lengths and optional line metadata. Rope variants own UTF-8 text. |
| [SumTree](data-structures/sumtree.md) | Indexes an ordered sequence of leaves with cached summaries and permits seams to move as leaves are replaced. |
| [SumTree rope storage](../texist/src/rope/sumtree_storage/mod.rs) | Shares text summaries, Unicode split lookup, reads, and edit planning across the two SumTree rope families. |
| [Anchored SumTree](data-structures/anchored_sumtree.md) | Keeps dense lists of byte offsets in text leaves and maintains stable public identities through leaf moves. |
| [Chunked APL](data-structures/chunked_apl.md) | Tracks anchors in fixed-identity chunks over external text and resolves positions via a Fenwick prefix index. |

The 1D rope variants summarize bytes, Unicode scalars, and UTF-16 units.
The 2D variants add LF metadata for line-aware operations. The structural
models use caller-supplied byte lengths, and the structural 2D BST also uses
caller-supplied line metadata. [Coordinate guide](guides/coordinates.md)

## Where an edit goes

1. The model resolves the edit's base and signed offset to concrete bounds.
   For a batch, all bases refer to the pre-edit document.
2. A text backend checks bounds and split points, then captures the removed
   text. A structural backend uses replacement lengths supplied by the caller.
3. The backend commits the edit using its own layout. A BST can mutate and
   subdivide segments. A SumTree can update a leaf or replace a span of leaves.
   CAPL adjusts the weights of its existing chunks.
4. An anchor-aware backend updates affinities at the affected positions and
   tears down pairs that lose an endpoint. Tree summaries or chunk-prefix
   weights reflect the new document after the edit.

[Edit semantics and failure behavior](semantics.md)

## History and application state

The document model and history have independent lifecycles. The application
builds records from completed edits and applies the edits returned by undo or
redo. It also decides what to preserve outside the text, such as selections
or editor state. [Edit history guide](guides/edit_history.md)
