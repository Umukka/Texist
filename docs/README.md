# Texist documentation

Start with the [crate guide](../texist/README.md) for installation and backend
selection. The [executable examples](../texist/examples/README.md) run against the
current checkout.

## Design and contracts

- [Architecture](architecture.md) describes how the shared model traits,
  storage engines, and edit history fit together.
- [Semantics](semantics.md) covers valid coordinates, batch ordering,
  anchor lifetimes, and error handling.

## Data structures

- [Adaptive SumTree](data-structures/adaptive_sumtree.md)
- [Fixed SumTree](data-structures/fixed_sumtree.md)
- [Boundary Subdivision Tree](data-structures/bst.md)
- [Fenwick tree](data-structures/fenwick.md)

## Backend implementations

- [Backend reference](backends/README.md)
- [Boundary Subdivision Tree backends](backends/bst.md)

- [SumTree rope backends](backends/sumtree_ropes.md)
- [Anchored adaptive SumTree rope](backends/anchored_adaptive_sumtree.md)
- [Fenwick-backed anchor and rope models](backends/fenwick.md)

## Guides

- [Choosing a backend](guides/choosing-a-backend.md)
- [Model interface](guides/model-interface.md)

- [Anchors and tracked ranges](guides/anchors.md)
- [Unicode coordinates, rows, and viewports](guides/coordinates.md)
- [Single edits, batch edits, and external text storage](guides/editing.md)
- [Linear and branching edit history](guides/edit_history.md)

## Benchmarks

- [Methodology and reproduction](benchmarks/methodology.md)
- [Results by version](benchmarks/results/README.md)
