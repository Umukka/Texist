# Texist

Texist is a Rust library for the text and positional state of an editor. It gives
editor authors UTF-8 ropes, persistent anchors, and edit history that they can use
with their own rendering, parsing, and input systems.

## First edit

For installation and a complete walkthrough, see [Getting started](docs/guides/getting-started.md).

```rust
use texist::{
    backends::AdaptiveSumTreeRope2D,
    model::{BoundsSpan, EditText, ReadTextSpan, unit::GraphemeUnit},
};

let mut text = AdaptiveSumTreeRope2D::from_text("a👩🏽‍🔬c");
let at = GraphemeUnit::position;
let removed = text.try_replace(at(1), GraphemeUnit::offset(1), "β").unwrap();

assert_eq!(&*removed, "👩🏽‍🔬");
assert_eq!(text.read_span(BoundsSpan::new(at(0), at(3))), "aβc");
```

The edit replaces one grapheme cluster. Use `ByteUnit` for Rust string
offsets, `CharUnit` for Unicode scalar offsets, or `Utf16Unit` for UTF-16
offsets. [Coordinate guide](docs/guides/coordinates.md)

Run a complete example from the checkout.

```sh
cargo run --locked --manifest-path texist/Cargo.toml --example basic_rope
```

## Choose a backend

| What you need | Start with |
| --- | --- |
| Store and edit text | `AdaptiveSumTreeRope2D` |
| Store text and keep anchors for carets or ranges | `AnchoredAdaptiveSumTreeRope2D` |
| Keep anchors over a text buffer you already own | `AnchorPool2D` |

Choose a 2D variant for line-aware operations. The backend guide covers the
other storage layouts and when to use them. [Choosing a backend](docs/guides/choosing-a-backend.md)

Follow the anchor guide to keep a caret or diagnostic range through edits.
Use the edit history guide to add undo and redo. [Anchors and tracked ranges](docs/guides/anchors.md) ·
[Edit history](docs/guides/edit_history.md)

## Benchmarks

Texist benchmarks standalone text operations, anchor-only editor sessions, and
sessions that combine text and anchors.

| Workload | 0.12.3 observations |
| --- | --- |
| Text queries | Collecting 4,096 exact matches took 98–179 µs across the four Texist ropes. Finding the rightmost exact match took 1.32–2.86 µs. |
| Editor tail latency | On structural medium, combined-editor all-action p99 was 21.6 µs for Anchored Adaptive SumTree and 24.3 µs for Rope BST. |

The 0.12.3 report focuses on text query changes and the new tail latency
profile. Earlier reports cover the full benchmark suites.
[0.12.3 results](docs/benchmarks/results/v0.12.3/results.md) ·
[All benchmark results](docs/benchmarks/results/README.md) ·
[Methodology and reproduction](docs/benchmarks/methodology.md)

## Documentation

- [Installation and crate guide](texist/README.md)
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
