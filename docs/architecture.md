# Architecture

Texist provides storage and positional state for applications that already own
their editor event loop. Its public traits describe capabilities so a caller
can depend on the operations it uses. The concrete models are exported directly
from `backends`. Import the boundary subdivision tree from
`texist::sumtree::bst`. Adaptive and fixed SumTrees are under `texist::sumtree`,
and the Fenwick tree is under `texist::fenwick`.
[BST module](../texist/src/sumtree/bst.rs) · [Crate modules](../texist/src/lib.rs)

The implementation files are grouped by tree family under `backends/sumtree/bst`,
`backends/fenwick`, and `backends/sumtree`. UTF-8 measurements and chunk
splitting shared by those families live in `backends/text`.

## Model layer

`model` defines coordinate units, positions, spans, edit descriptions, and
capability traits. For example, `ReadTextSpan<S>` reads a supported span type,
`PositionResolution<P, U>` resolves a position into a requested unit, and
`EditText<U>` applies an edit expressed in that unit. The supported position
types depend on the backend. Apply the same principle to line and anchor
capabilities when writing generic editor code. [Model module](../texist/src/model/mod.rs)

## Storage and anchors

Snapshot wrappers keep a [persistent snapshot tree](data-structures/snapshot_tree.md)
alongside the live rope to preserve earlier versions of the text.

| Layer | Responsibility |
| --- | --- |
| [BST](data-structures/bst.md) | Maintains a binary subdivision, stable boundary identities, and local segment summaries. |
| [BST anchor models](../texist/src/backends/sumtree/bst/anchor/mod.rs) | Give boundaries affinity, anchor ownership, and positional queries. Structural variants hold lengths and optional line metadata. Rope variants own UTF-8 text. |
| [Shared binary topology](../texist/src/sumtree/topology.rs) | Defines implicit node indices and branch directions for BST and AdaptiveSumTree. FixedSumTree shares the complete-tree splitting rule. |
| [AdaptiveSumTree](data-structures/adaptive_sumtree.md) | Indexes an ordered sequence of leaves with cached summaries and permits seams to move as leaves are replaced. |
| [FixedSumTree](data-structures/fixed_sumtree.md) | Stores summaries in a fixed-depth tree over stable leaf slots. |
| [Fenwick tree](data-structures/fenwick.md) | Maintains additive prefix summaries over a fixed number of entries. |
| [Fixed-identity Fenwick storage](../texist/src/backends/fenwick/slots.rs) | Shares chunk edits and anchor rules between Fenwick and fixed-depth SumTree backends. |
| [SumTree rope storage](../texist/src/backends/sumtree/storage/mod.rs) | Shares text summaries, Unicode split lookup, reads, and edit planning across the two SumTree rope families. |
| [SumTree rope backends](backends/sumtree_ropes.md) | Apply adaptive and fixed SumTrees to UTF-8 text. |
| [Anchored adaptive SumTree](backends/anchored_adaptive_sumtree.md) | Keeps dense lists of byte offsets in text leaves and maintains stable public identities through leaf moves. |
| [Fenwick-backed models](backends/fenwick.md) | Track anchors or text in fixed-identity chunks indexed by a Fenwick tree. |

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
   subdivide segments. An `AdaptiveSumTree` can update a leaf or replace a span of leaves.
   AnchorFenwick adjusts the weights of its existing chunks.
4. An anchor-aware backend updates anchors according to their affinity and
   deletion behavior. Tree summaries or chunk-prefix
   weights reflect the new document after the edit.

[Edit semantics and failure behavior](semantics.md)

## History and application state

The document model and history have independent lifecycles. The application
builds records from completed edits and applies the edits returned by undo or
redo. It also decides what to preserve outside the text, such as selections
or editor state. [Edit history guide](guides/edit_history.md)
