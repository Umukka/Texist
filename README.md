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
cargo run --locked --manifest-path texist/Cargo.toml --example basic_rope
```

The crate guide covers installation, public imports, and working examples for
use in an application. [Crate guide](texist/README.md)

## Choose a Backend

| What your editor needs | Backend |
| --- | --- |
| Text storage in adaptive chunks | `AdaptiveSumTreeRope1D` or `AdaptiveSumTreeRope2D` |
| Text with anchors attached to stable tree boundaries | `RopeBst1D` or `RopeBst2D` |
| Text with anchors packed into adaptive leaves | `AnchoredAdaptiveSumTreeRope1D` or `AnchoredAdaptiveSumTreeRope2D` |
| Text storage in fixed-depth SumTree slots | `FixedSumTreeRope1D` or `FixedSumTreeRope2D` |
| Text with anchors in fixed-depth SumTree slots | `AnchoredFixedSumTreeRope1D` or `AnchoredFixedSumTreeRope2D` |
| Anchors for external text in SumTree slots | `AdaptiveSumTreeAnchor1D`, `FixedSumTreeAnchor1D`, or `FixedSumTreeAnchor2D` |
| Text storage in fixed-identity Fenwick chunks | `RopeFenwick1D` or `RopeFenwick2D` |
| Text with anchors in fixed-identity Fenwick chunks | `AnchoredRopeFenwick1D` or `AnchoredRopeFenwick2D` |
| Anchors for external text, with fixed chunk identities | `AnchorFenwick1D` or `AnchorFenwick2D` |
| Anchors for external text, with tree subdivisions | `StructuralAnchorBst1D` or `StructuralAnchorBst2D` |

Choose a 2D variant when the model needs to index lines. The architecture guide
describes how the backends share capabilities and where their implementations
differ. [Architecture](docs/architecture.md)

## Benchmarks

Texist benchmarks standalone text operations, anchor-only editor sessions, and
sessions that combine text and anchors. The 0.11.0 run included these results.

| Workload | 0.11.0 timing observations |
| --- | --- |
| Combined editor sessions | Lowest replay estimates across 15 cases: Rope BST (8), Anchored adaptive SumTree (5), Anchored fixed SumTree (2). |
| Anchor-only editor sessions | Lowest replay estimates across 15 cases: Anchor Fenwick (10), editor-core (2), Anchor BST (2), Fixed SumTree (1). |
| Standalone rope | Lowest edit replay estimates across four cases: Fixed SumTree (2), Adaptive SumTree (1), Rope Fenwick (1). |

The release report includes 274 timing measurements, 420 heap
phase measurements, and 290 hardware-counter cases.
[0.11.0 results](docs/benchmarks/results/v0.11.0/results.md) ·
[All benchmark results](docs/benchmarks/results/README.md) ·
[Methodology and reproduction](docs/benchmarks/methodology.md)

## Documentation

- [Documentation index](docs/README.md)
- [Executable examples](texist/examples/README.md)
- [Crate API on docs.rs](https://docs.rs/texist)
- [Changelog](CHANGELOG.md)

## Project direction

Texist aims to grow into a set of reusable primitives for editor authors.
Structured document trees for nested blocks and rich content are a longer-term
direction alongside the current work on text, positions, and history.

## License

Texist is licensed under the Apache License, Version 2.0. [License](LICENSE)
