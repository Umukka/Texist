# Texist

Texist is a Rust library for tracking anchors and ranges through text edits.
It provides a structural anchor model and a UTF-8 rope with integrated anchors,
both backed by a Boundary Subdivision Tree. It also provides flat and chunked
absolute position lists for length-only anchor tracking.

Texist 0.4.0 caps rope leaves at 1,024 bytes, including in documents with no anchors.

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
Criterion replay point estimates in milliseconds for Texist 0.4.0 on
November 19, 2026, with persistent reuse and a 60-line viewport.

| Session | Lines | Anchors | Rope BST | Rope editor-core | Anchor BST | Chunked APL | Anchor editor-core |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Small coding | 801 | 400 | 1.16 | 5.78 | 0.322 | 0.409 | 0.511 |
| Medium coding | 10,000 | 1,000 | 1.92 | 6.23 | 0.704 | 0.382 | 1.567 |
| Structural editing | 10,000 | 10,000 | 11.05 | 36.72 | 8.62 | 8.77 | 5.85 |
| Large navigation | 100,000 | 100,000 | 3.36 | 39.08 | 0.608 | 0.639 | 22.28 |
| Large navigation | 100,000 | 10,000 | 3.09 | 25.23 | 0.337 | 0.313 | 1.009 |
| Large navigation | 100,000 | 1,000 | 2.66 | 27.06 | 0.331 | 0.425 | 0.353 |
| Large navigation | 100,000 | 100 | 2.36 | 25.39 | 0.272 | 0.391 | 0.271 |

Editor-core took 2.2× to 11.6× as long as the rope BST across all 14 replay
configurations. Across the four large-navigation cases, rope replay took 2.36 to
3.36 ms with 100 to 100,000 anchors. At 100 anchors, Texist went from taking
2.44× as long as editor-core in 0.3.0 to replaying 10.76× faster in 0.4.0.

In the anchor-only suite, chunked APL had the lowest point estimate in nine
configurations, the structural BST in three, and editor-core in two. Several
confidence intervals overlapped, including for the structural BST and
editor-core in the 100-anchor navigation case.

On the 100,000-anchor fixture, rope setup took 41.93 ms for the BST and
7.42 ms for editor-core. Anchor-only setup took 28.78 ms for the structural
BST, 10.85 ms for chunked APL, and 8.47 ms for editor-core. Resolving 100
uncached anchor-only feature endpoints took 7.74 µs for the structural BST,
10.61 µs for chunked APL, and 0.325 µs for editor-core.
