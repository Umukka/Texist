# Texist

Texist is a collection of Rust text data structures for editor workloads. It
includes standalone ropes, persistent anchor indexes, and models that combine
text storage with anchors. Its implementations explore different structures,
including the Boundary Subdivision Tree (BST), adaptive sum trees, chunked
anchor indexes, and leaf-local packed anchors.

- [Crate guide and usage example](texist/README.md)
- [Benchmark results](texist/README.md#benchmarks)
- [How to reproduce the benchmarks](texist/BENCHMARKS.md)
- [Boundary Subdivision Tree design](texist/docs/bst.md)
- [Changelog](texist/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
