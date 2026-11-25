# Texist

Texist is a Rust library for the text and positional state of an editor. It gives
editor authors UTF-8 ropes, persistent anchors, and edit history that they can use
with their own rendering, parsing, and input systems.

Texist explores different ways to keep text and positions in sync. Choosing a
backend lets you match the data structure to the work your editor does, including
how often it edits text, moves through lines, or resolves retained positions.

## Features

- UTF-8 ropes with byte, Unicode scalar, and UTF-16 coordinates. Line-aware
  variants support row lookup and viewport reads.
- Anchors for carets and ranges, with explicit affinity and ownership rules.
- Single and snapshot batch edits that return the removed text.
- Anchor indexes for editors that already have text storage.
- Linear and branching undo/redo records.

## Getting started

```sh
cargo run --locked --manifest-path examples/Cargo.toml --example basic_rope
```

The crate guide covers installation, public imports, and working examples for
use in an application. [Crate guide](texist/README.md)

## Choose a Backend

| What your editor needs | Backend |
| --- | --- |
| Text storage and coordinate lookup | `SumTreeRope1D` or `SumTreeRope2D` |
| Text with anchors attached to stable tree boundaries | `RopeBst1D` or `RopeBst2D` |
| Text with anchors packed into adaptive leaves | `AnchoredSumTreeRope1D` or `AnchoredSumTreeRope2D` |
| Anchors for external text, with fixed chunk identities | `ChunkedApl` |
| Anchors for external text, with tree subdivisions | `StructuralAnchorBst1D` or `StructuralAnchorBst2D` |

Choose a 2D variant when the model needs to index lines. The architecture guide
describes how the backends share capabilities and where their implementations
differ. [Architecture](docs/architecture.md)

## Benchmarks

Texist benchmarks standalone text operations, anchor-only editor sessions, and
sessions that combine text and anchors. The 0.10.0 run included these results.

| Workload | 0.10.0 timing observations |
| --- | --- |
| Combined editor sessions | Rope BST had the lowest point estimate in 9 of 14 replays. Anchored SumTree led the other 5. |
| Anchor-only editor sessions | Chunked APL had the lowest point estimate in 12 of 14 replays. |
| Standalone rope | SumTree Rope led 3 of 4 edit replays. Rope BST led all 3 bulk row-start workloads. |

In the hardware-counter run, Anchored SumTree recorded the fewest cache misses
in 8 of 14 combined replays and the fewest branch misses in 9 of 14. The
release report includes the full counter matrix, timing confidence intervals,
and heap profiles.
[0.10.0 results](docs/benchmarks/results/v0.10.0/results.md) ·
[All benchmark results](docs/benchmarks/results/README.md) ·
[Methodology and reproduction](docs/benchmarks/methodology.md)

## Documentation

- [Documentation index](docs/README.md)
- [Executable examples](examples/README.md)
- [Crate API on docs.rs](https://docs.rs/texist)
- [Changelog](CHANGELOG.md)

## Project direction

Texist aims to grow into a set of reusable primitives for editor authors.
Structured document trees for nested blocks and rich content are a longer-term
direction alongside the current work on text, positions, and history.

## License

Texist is licensed under the Apache License, Version 2.0. [License](LICENSE)
