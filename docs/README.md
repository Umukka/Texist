# Texist documentation

Start with the [crate guide](../texist/README.md) for installation and backend
selection. The [executable examples](../examples/README.md) run against the
current checkout.

## Design and contracts

- [Architecture](architecture.md) describes how the shared model traits,
  storage engines, and edit history fit together.
- [Semantics](semantics.md) covers valid coordinates, batch ordering,
  anchor lifetimes, and error handling.

## Data structures

- [Boundary Subdivision Tree](data-structures/bst.md)
- [SumTree and standalone ropes](data-structures/sumtree.md)
- [Chunked Absolute Position List](data-structures/chunked_apl.md)
- [Anchored SumTree rope](data-structures/anchored_sumtree.md)

## Guides

- [Anchors and pairs](guides/anchors.md)
- [Unicode coordinates, rows, and viewports](guides/coordinates.md)
- [Single edits, batch edits, and external text storage](guides/editing.md)
- [Linear and branching edit history](guides/edit_history.md)

## Benchmarks

- [Methodology and reproduction](benchmarks/methodology.md)
- [Results by version](benchmarks/results/README.md)
