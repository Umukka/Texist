# Changelog

## 0.1.0

Initial release.

- Added the Boundary Subdivision Tree with stable boundary handles, cached
  summaries, sorted subdivision, and sessions for operations near a retained
  boundary. Callers can repack the whole tree with `rebalance_tree()`.
- Added structural models for byte positions and optional line information.
  Anchors and owned pairs track edits with per-anchor affinity.
- Added UTF-8 ropes with integrated anchors and byte, Unicode scalar, and
  UTF-16 coordinates. The 2D rope supports line and column lookup.
- Added typed positions and spans for absolute, anchor-relative, and row-based
  operations, including intersection, union, and size queries.
- Added snapshot batch replacement, sorted anchor creation, moving boundary
  cursors for selection snapping, and viewport helpers for resolving anchor
  endpoints and consecutive row starts.
- Added the [BST specification](docs/bst.md) and reproducible
  [benchmarks](BENCHMARKS.md) against editor-core.
