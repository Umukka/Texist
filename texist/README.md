# Texist

Texist provides UTF-8 ropes, persistent anchors, and edit history for Rust
editors. Rope APIs use typed coordinates for bytes, Unicode scalars,
UTF-16 code units, and grapheme clusters.
Line-aware variants also support line lookup and viewport reads.

## Installation

Texist requires Rust 1.95 or later. Add the published crate with Cargo.

```sh
cargo add texist
```

## Edit a rope

Use `EditText` to apply a checked edit. A `TextEdit` selects the range between
its base position and that position plus a signed offset. It returns the
removed text.

```rust
use texist::{
    backends::AdaptiveSumTreeRope2D,
    model::{BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::CharUnit},
};

let mut rope = AdaptiveSumTreeRope2D::from_text("a🙂c");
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
    backends::RopeBst2D,
    model::{
        AbsolutePosition, EditText, TextEdit,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor, DestroyAnchor, PositionResolution},
        unit::CharUnit,
    },
};

let mut rope = RopeBst2D::from_text("hello");
let caret = rope.create_anchor(
    CharUnit::position(5),
    AnchorAffinity::After,
    AnchorDeleteBehaviour::Collapse,
);
rope.try_apply_edit(TextEdit::new(caret, CharUnit::offset(0), "!")).unwrap();

let position: AbsolutePosition<CharUnit> = rope.try_resolve_position(caret).unwrap();
assert_eq!(position, CharUnit::position(6));
rope.destroy_anchor(caret);
```

Anchor handles belong to the model that created them. A deletion covers
anchors inside the range and edge anchors whose affinity points into it.
Choose `Destroy` to retire a covered anchor or `Collapse` to retain its handle
at the seam. A replacement keeps collapsed `Before` anchors before the new
text and collapsed `After` anchors after it. Track a range with two
independent anchors in a `BoundsSpan`.

## Backend selection

Import concrete types directly from `texist::backends`. Shared types and
traits are available under `texist::model`.

| What you need | Start with |
| --- | --- |
| Text storage | `AdaptiveSumTreeRope2D` |
| Text storage and anchors | `AnchoredAdaptiveSumTreeRope2D` |
| Anchors for a buffer you own | `AnchorPool2D` |

Use a 2D variant when you need LF line lookups. See the project docs for
the full backend list, constructor choices, and storage trade-offs.
[Choosing a backend](https://codeberg.org/umukka/Texist/src/branch/main/docs/guides/choosing-a-backend.md)

For external text, apply the same edit to your text buffer and anchor index.
Byte-oriented indexes accept `StructuralEdit` and `StructuralEditBatch` via
`StructuralEditModel`. For a 2D index, the edit also carries the replacement’s
LF byte offsets. Converting a text edit supplies those offsets automatically.

## Edit history

Build an `EditRecord` from applied edits and their removed text using
`EditRecordBuilder`. `LinearEditHistory` keeps one redo path.
`BranchingEditHistory` preserves continuations from earlier states. Replay
the returned record's edits through the document's `EditText` API.

## Further reading

- [Rust API reference](https://docs.rs/texist)
- [Project documentation](https://codeberg.org/umukka/Texist/src/branch/main/docs)
- [Executable examples](https://codeberg.org/umukka/Texist/src/branch/main/texist/examples)
- [0.12.3 benchmark results](https://codeberg.org/umukka/Texist/src/branch/main/docs/benchmarks/results/v0.12.3/results.md)
- [Changelog](https://codeberg.org/umukka/Texist/src/branch/main/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
