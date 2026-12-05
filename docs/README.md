# Texist documentation

## Get started

Follow [Getting started](guides/getting-started.md) to install Texist and
make your first edit with a tracked caret. Use these guides as you add
capabilities to your editor.

| What you want to do | Guide |
| --- | --- |
| Pick a rope or anchor index | [Choosing a backend](guides/choosing-a-backend.md) |
| Keep carets, selections, or diagnostics through edits | [Anchors and tracked ranges](guides/anchors.md) |
| Work with graphemes, Unicode offsets, or visible lines | [Unicode coordinates, rows, and viewports](guides/coordinates.md) |
| Apply one edit or several edits at once | [Editing](guides/editing.md) |
| Add undo and redo | [Edit history](guides/edit_history.md) |
| Write code that works across backends | [Model interface](guides/model-interface.md) |

The [executable examples](../texist/examples/README.md) run against the current
checkout.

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
- [Persistent snapshot tree](data-structures/snapshot_tree.md)

## Backend implementations

- [Backend reference](backends/README.md)
- [Boundary Subdivision Tree backends](backends/bst.md)
- [SumTree rope backends](backends/sumtree_ropes.md)
- [Anchored adaptive SumTree rope](backends/anchored_adaptive_sumtree.md)
- [Fenwick-backed anchor and rope models](backends/fenwick.md)

## Benchmarks

- [Methodology and reproduction](benchmarks/methodology.md)
- [Results by version](benchmarks/results/README.md)
