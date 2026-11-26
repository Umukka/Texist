# Backend reference

Import concrete backends from `texist::backends`. The [selection guide](../guides/choosing-a-backend.md) compares their capabilities and tradeoffs.

| Family | Public backend types |
| --- | --- |
| [Boundary Subdivision Tree](bst.md) | `RopeBst1D`, `RopeBst2D`, `StructuralAnchorBst1D`, `StructuralAnchorBst2D`, `AnchorBst` |
| [Adaptive SumTree ropes](sumtree_ropes.md#adaptivesumtreerope) | `AdaptiveSumTreeRope`, `AdaptiveSumTreeRope1D`, `AdaptiveSumTreeRope2D` |
| [Adaptive SumTree with anchors](anchored_adaptive_sumtree.md) | `AdaptiveSumTreeAnchor1D`, `AnchoredAdaptiveSumTree`, `AnchoredAdaptiveSumTreeRope`, `AnchoredAdaptiveSumTreeRope1D`, `AnchoredAdaptiveSumTreeRope2D` |
| [Fixed SumTree](sumtree_ropes.md#fixed-sumtree-backends) | `FixedSumTreeAnchor1D`, `FixedSumTreeAnchor2D`, `AnchoredFixedSumTree`, `FixedSumTreeRope`, `FixedSumTreeRope1D`, `FixedSumTreeRope2D`, `AnchoredFixedSumTreeRope`, `AnchoredFixedSumTreeRope1D`, `AnchoredFixedSumTreeRope2D` |
| [Fenwick](fenwick.md) | `AnchorFenwick`, `AnchorFenwick1D`, `AnchorFenwick2D`, `RopeFenwick`, `RopeFenwick1D`, `RopeFenwick2D`, `AnchoredRopeFenwick`, `AnchoredRopeFenwick1D`, `AnchoredRopeFenwick2D` |
