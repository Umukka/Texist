# Texist

Texist is a Rust library for tracking anchors and ranges through text edits.
It provides a structural anchor model and a UTF-8 rope with integrated anchors,
both backed by a Boundary Subdivision Tree. It also provides flat and chunked
absolute position lists for length-only anchor tracking.

Texist 0.2.0 adds checked editing APIs and derives BST positions from local
subtree summaries. In the local 100,000-line navigation session with 100,000
retained anchors, replay took 4.40 ms with the Texist rope and 52.40 ms with
editor-core. The anchor-only replay took 0.753 ms with the BST, 0.555 ms with
chunked APL, and 23.12 ms with editor-core.

- [Crate guide and usage example](texist/README.md)
- [Benchmark results](texist/README.md#benchmarks)
- [How to reproduce the benchmarks](texist/BENCHMARKS.md)
- [Boundary Subdivision Tree design](texist/docs/bst.md)
- [Changelog](texist/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
