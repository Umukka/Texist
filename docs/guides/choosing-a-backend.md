# Choosing a backend

Choose first by what Texist should store. If your editor owns a text buffer,
use an anchor backend and apply the same structural edits to its index. To
store text in Texist, choose a rope. Choose an anchored rope if the editor
also needs handles for carets, diagnostics, folds, or ranges.

| What you need | Backends |
| --- | --- |
| Text only | `AdaptiveSumTreeRope1D/2D`, `FixedSumTreeRope1D/2D`, `RopeFenwick1D/2D` |
| Text and persistent anchors | `RopeBst1D/2D`, `AnchoredAdaptiveSumTreeRope1D/2D`, `AnchoredFixedSumTreeRope1D/2D`, `AnchoredRopeFenwick1D/2D` |
| Byte anchors over external text | `AnchorPool1D/2D`, `StructuralAnchorBst1D/2D`, `AdaptiveSumTreeAnchor1D`, `FixedSumTreeAnchor1D/2D`, `AnchorFenwick1D/2D` |

Use a 2D alias for row or line queries. Text ropes support byte, Unicode scalar,
UTF-16, and grapheme offsets in both dimensions. External-text anchor models use byte
coordinates. With a 2D external-text model, include replacement LF offsets
when you apply structural edits. See the [coordinate guide](coordinates.md)
and [external text storage example](../../texist/examples/external_text_storage.rs).

For text that grows, shrinks, or changes shape substantially, adaptive
SumTree ropes can change the number and boundaries of their leaves. Choose a
BST backend if you want retained positions represented as tree boundaries and
need to navigate between them. Fixed SumTree and Fenwick keep the number and
identities of slots established at construction. They suit documents that stay
near their usual size and anchor distribution, including large documents.
Sustained growth in one region can concentrate work in one slot.

For details about constructors and storage behavior, see the
[backend reference](../backends/README.md). To compare workload timings,
see the [benchmark reports](../benchmarks/results/README.md).
