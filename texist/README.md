# Texist

Texist provides UTF-8 ropes, persistent anchors, and edit history for Rust
editors. Rope APIs use typed byte, Unicode scalar, or UTF-16 coordinates.
Line-aware variants also support line lookup and viewport reads.

## Installation

Texist 0.10 requires Rust 1.95 or later. Add it to your dependencies.

```toml
[dependencies]
texist = "0.10"
```

## Edit a rope

Use `EditText` to apply a checked edit. A `TextEdit` selects the range between
its base position and that position plus a signed offset. It returns the
removed text.

```rust
use texist::{
    model::{BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::CharUnit},
    rope::SumTreeRope2D,
};

let mut rope = SumTreeRope2D::from_text("a🙂c");
let removed = rope.try_apply_edit(TextEdit::replace(
    CharUnit::position(1),
    CharUnit::offset(1),
    "β",
)).unwrap();
assert_eq!(&*removed, "🙂");

let whole = BoundsSpan::new(CharUnit::position(0), CharUnit::position(3));
assert_eq!(rope.try_read_span(whole).unwrap(), "aβc");
```

Use `TextEditBatch` for a shared offset and replacement at multiple positions.
The positions refer to the original document, and the removed strings follow
the caller's order. A 2D rope implements `TextLineCount`, `TextLineIndex`, and
`VisitTextLines`. The latter can fill a reusable string and a vector of byte
ranges for the visible lines.

## Retain a position through edits

An anchor with `After` affinity moves to the end of text inserted at its
position. `Before` keeps it at the start of the insertion.

```rust
use texist::{
    model::{
        AbsolutePosition, EditText, TextEdit,
        anchor::{AnchorAffinity, CreateAnchor, DestroyAnchor, PositionResolution},
        unit::CharUnit,
    },
    rope::RopeBst2D,
};

let mut rope = RopeBst2D::from_text("hello");
let caret = rope.create_anchor(CharUnit::position(5), AnchorAffinity::After);
rope.try_apply_edit(TextEdit::new(caret, CharUnit::offset(0), "!")).unwrap();

let position: AbsolutePosition<CharUnit> = rope.try_resolve_position(caret).unwrap();
assert_eq!(position, CharUnit::position(6));
rope.destroy_anchor(caret);
```

Anchor handles belong to the model that created them. Deleting a nonempty range
destroys anchors in its interior and anchors at its edges whose affinity points
into the range. If either endpoint of a pair is deleted, the pair and both
endpoints are destroyed.

## Backend selection

| Import | Use |
| --- | --- |
| `rope::{SumTreeRope1D, SumTreeRope2D}` | Store text in adaptive chunks. |
| `rope::{RopeBst1D, RopeBst2D}` | Store text with anchors backed by stable tree boundaries. |
| `rope::{AnchoredSumTreeRope1D, AnchoredSumTreeRope2D}` | Store text with packed anchors in each leaf. |
| `anchor::{StructuralAnchorBst1D, StructuralAnchorBst2D}` | Maintain tree-backed anchors for external text. Supply line metadata to the 2D variant. |
| `anchor::ChunkedApl` | Maintain byte anchors for external text, using a fixed number of chunks. |

The `1D` rope aliases index offsets. The `2D` rope aliases also maintain LF
line metadata. Particular position forms and conversions depend on the
backend's capability implementations.

For external text, apply the same edit to your text buffer and anchor index.
Byte-oriented indexes accept `StructuralEdit` and `StructuralEditBatch` via
`StructuralEditModel` when only the lengths are needed.

## Edit history

Build an `EditRecord` from applied edits and their removed text using
`EditRecordBuilder`. `LinearEditHistory` keeps one redo path.
`BranchingEditHistory` preserves continuations from earlier states. Replay
the returned record's edits through the document's `EditText` API.

## Further reading

- [Rust API reference](https://docs.rs/texist)
- [Project documentation](https://codeberg.org/umukka/Texist/src/branch/main/docs)
- [Executable examples](https://codeberg.org/umukka/Texist/src/branch/main/examples)
- [Changelog](https://codeberg.org/umukka/Texist/src/branch/main/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
