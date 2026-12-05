# Getting started with Texist

In this walkthrough, you’ll store a line of text, place a caret at its end,
and insert a character. The caret is an anchor, so it follows the edit
without the application having to recalculate its offset.

## Install

Use Rust 1.95 or later. If you already have a Cargo project, run
`cargo add texist` in that project. To create a project for this walkthrough,
run the following commands.

```sh
cargo new texist-demo
cd texist-demo
cargo add texist
```

## Edit text at a caret

Put this in `src/main.rs` and run `cargo run`.

```rust
use texist::{
    backends::AnchoredAdaptiveSumTreeRope2D,
    model::{
        EditText, ReadTextSpan, Row,
        anchor::{
            AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor, DestroyAnchor,
            PositionResolution,
        },
        unit::ByteUnit,
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = AnchoredAdaptiveSumTreeRope2D::from_text("hello");
    let caret = CreateAnchor::try_create_anchor(
        &mut text,
        ByteUnit::position(5),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Collapse,
    )?;

    EditText::<ByteUnit>::try_insert(&mut text, caret, "!")?;

    let position = PositionResolution::<_, ByteUnit>::try_resolve_position(&text, caret)?;
    assert_eq!(position, ByteUnit::position(6));
    assert_eq!(text.try_read_span(Row::new(0))?, "hello!");

    text.try_destroy_anchor(caret)?;
    Ok(())
}
```

- `ByteUnit::position(5)` is the gap after the five bytes of `hello`.
- `After` puts the caret after text inserted at its position. `Collapse`
  lets it survive a deletion that covers it.
- The `2D` rope tracks lines, so you can read the first row with
  `Row::new(0)`. The numeric caret position still uses the unit you request
  when you resolve it.

This example uses byte positions. When you need to translate offsets from a
protocol or edit one user-perceived character at a time, choose a unit for
that operation. [Coordinate guide](coordinates.md)

## Continue from here

- Pick a backend based on who owns the text and whether you need anchors.
  [Choosing a backend](choosing-a-backend.md)
- Track both ends of a selection or move a caret explicitly.
  [Anchors and tracked ranges](anchors.md)
- Apply a batch of edits or add undo and redo.
  [Editing](editing.md) · [Edit history](edit_history.md)
