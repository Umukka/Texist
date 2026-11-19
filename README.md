# Texist

Texist is a Rust library for tracking anchors and ranges through text edits.
It provides a structural anchor model and a UTF-8 rope with integrated anchors,
both backed by a Boundary Subdivision Tree. It also provides flat and chunked
absolute position lists for length-only anchor tracking.

Texist 0.3.0 exposes boundary cursors directly on `Bst`.

- [Crate guide and usage example](texist/README.md)
- [Benchmark results](#benchmarks)
- [How to reproduce the benchmarks](texist/BENCHMARKS.md)
- [Boundary Subdivision Tree design](texist/docs/bst.md)
- [Changelog](texist/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)

## Benchmarks

`editor-session-rope` compares Texist with editor-core 0.4.1 over complete coding,
structural editing, and large-file navigation sessions. Both update text,
persistent marks, selections, folds, and viewport geometry. The replay times
below include cache maintenance and viewport reads. Initial setup is measured
separately.

The anchor suite uses the same traces without text storage or line indexing.
All backends receive the same viewport row starts as inputs. The table shows
Criterion replay point estimates in milliseconds for Texist 0.3.0 on
November 19, 2026, with persistent reuse and a 60-line viewport.

| Session | Lines | Anchors | Rope BST | Rope editor-core | Anchor BST | Chunked APL | Anchor editor-core |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Small coding | 801 | 400 | 1.26 | 7.35 | 0.516 | 0.348 | 0.532 |
| Medium coding | 10,000 | 1,000 | 3.67 | 16.80 | 0.420 | 0.307 | 0.731 |
| Structural editing | 10,000 | 10,000 | 24.15 | 45.52 | 6.81 | 7.37 | 5.54 |
| Large navigation | 100,000 | 100,000 | 3.75 | 41.21 | 0.474 | 0.512 | 10.09 |
| Large navigation | 100,000 | 10,000 | 4.19 | 45.87 | 0.339 | 0.388 | 0.801 |
| Large navigation | 100,000 | 1,000 | 6.32 | 47.92 | 0.271 | 0.287 | 0.297 |
| Large navigation | 100,000 | 100 | 126.30 | 51.70 | 0.290 | 0.319 | 0.221 |

The rope BST had the lower replay point estimate in 13 of 14 configurations.
Editor-core led the rope comparison at 100 anchors. In the anchor-only suite,
chunked APL had the lowest point estimate in eight configurations, the
structural BST in four, and editor-core in two. Several estimates had
overlapping confidence intervals.

On the 100,000-anchor fixture, rope setup took 47.32 ms for the BST and
8.68 ms for editor-core. Anchor-only setup took 28.49 ms for the structural
BST, 12.99 ms for chunked APL, and 7.63 ms for editor-core. Resolving 100
uncached anchor-only feature endpoints took 6.72 µs for the structural BST,
2.38 µs for chunked APL, and 0.082 µs for editor-core.
