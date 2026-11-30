# Executable examples

The examples use the Texist crate from this checkout. Run them from the
repository root with Rust 1.95 or later.

```sh
cargo run --locked --manifest-path texist/Cargo.toml --example basic_rope
```

| Example | Demonstrates |
| --- | --- |
| [`basic_rope`](basic_rope.rs) | Replace part of a rope and read back the result. |
| [`persistent_anchors`](persistent_anchors.rs) | Observe both affinities at the same insertion point. |
| [`anchor_ranges`](anchor_ranges.rs) | Track a range with independent anchors and clean up a surviving endpoint. |
| [`unicode_coordinates`](unicode_coordinates.rs) | Convert coordinates and reject an edit inside a surrogate pair. |
| [`batch_editing`](batch_editing.rs) | Edit two snapshot positions and read removed text in input order. |
| [`viewport_rendering`](viewport_rendering.rs) | Fill reusable line buffers and show a window of the document. |
| [`linear_history`](linear_history.rs) | Record, undo, and redo a byte-coordinate edit. |
| [`branching_history`](branching_history.rs) | Record two continuations and choose which one to redo. |
| [`external_text_storage`](external_text_storage.rs) | Keep an AnchorFenwick index synchronized with a UTF-8 string. |

For explanations of the APIs, see the [documentation index](../../docs/README.md).
