# Texist

Texist is a Rust library for tracking anchors and ranges through text edits.
Use the Boundary Subdivision Tree (BST) rope to store UTF-8 text and anchors
together, or keep your text in a separate buffer with a structural BST, APL,
or Chunked APL. Texist 0.5.0 adds the standalone `SumTreeRope`, which can also
be paired with a separate anchor model, and shared model interfaces for
checked text edits, text length, and row traversal.

- [Crate guide and usage example](texist/README.md)
- [Benchmark results](#benchmarks)
- [How to reproduce the benchmarks](texist/BENCHMARKS.md)
- [Boundary Subdivision Tree design](texist/docs/bst.md)
- [Changelog](texist/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)

## Benchmarks

`editor-session-rope` compares implementations on coding, structural edits,
and navigation. Replay includes text edits, persistent marks, selections,
folds, cache maintenance, and viewport reads. Construction is measured
separately. These are Criterion point estimates from the full 0.5.0
development run on November 19, 2026, in milliseconds, with persistent reuse
and a 60-line viewport.

| Session | Lines | Anchors | Rope BST | SumTree / Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Small coding | 801 | 400 | 1.06 | 1.64 | 5.20 |
| Medium coding | 10,000 | 1,000 | 2.15 | 2.07 | 10.73 |
| Structural editing | 10,000 | 10,000 | 12.34 | 25.49 | 30.56 |
| Large navigation | 100,000 | 100,000 | 2.72 | 6.19 | 30.72 |
| Large navigation | 100,000 | 10,000 | 3.37 | 6.02 | 28.56 |
| Large navigation | 100,000 | 1,000 | 3.17 | 6.24 | 29.34 |
| Large navigation | 100,000 | 100 | 3.73 | 7.66 | 25.14 |

Across all 14 replay configurations, editor-core took 2.48–11.31× as long as
the rope BST and 1.20–5.17× as long as the sum tree pairing by point estimate.
A later focused run after byte-to-scalar conversion changes measured large
navigation at 3.74 ms for the BST, 3.96 ms for the sum tree pairing, and
48.08 ms for editor-core.

The separate `rope-only` suite measures standalone edits and queries against
editor-core and Ropey without application anchors. The `editor-session-anchor`
suite supplies identical row starts to each backend and measures anchor
maintenance without text storage or line indexing.
See the [benchmark guide](texist/BENCHMARKS.md) for the workloads and commands.

### Anchor-only reference from 0.4.0

These point estimates are from the 0.4.0 run on November 19, 2026, in
milliseconds. They provide a historical reference for the anchor-only suite.

| Session | Anchors | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: | ---: |
| Small coding | 400 | 0.322 | 0.409 | 0.511 |
| Medium coding | 1,000 | 0.704 | 0.382 | 1.567 |
| Structural editing | 10,000 | 8.62 | 8.77 | 5.85 |
| Large navigation | 100,000 | 0.608 | 0.639 | 22.28 |
| Large navigation | 10,000 | 0.337 | 0.313 | 1.009 |
| Large navigation | 1,000 | 0.331 | 0.425 | 0.353 |
| Large navigation | 100 | 0.272 | 0.391 | 0.271 |

Across all 14 anchor-only configurations, Chunked APL had the lowest point
estimate in nine, the structural BST in three, and editor-core in two.
Several confidence intervals overlapped.
