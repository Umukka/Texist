# Texist

Texist provides UTF-8 ropes, persistent anchors, and edit history for Rust
editors. Rope APIs use typed byte, Unicode scalar, or UTF-16 coordinates.
Line-aware variants also support line lookup and viewport reads.

## Installation

Texist 0.12 requires Rust 1.95 or later. Add it to your dependencies.

```toml
[dependencies]
texist = "0.12"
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

| Import | Use |
| --- | --- |
| `backends::{AdaptiveSumTreeRope1D, AdaptiveSumTreeRope2D}` | Store text in adaptive chunks. |
| `backends::{RopeBst1D, RopeBst2D}` | Store text with anchors backed by stable tree boundaries. |
| `backends::{AnchoredAdaptiveSumTreeRope1D, AnchoredAdaptiveSumTreeRope2D}` | Store text with packed anchors in each leaf. |
| `backends::{FixedSumTreeRope1D, FixedSumTreeRope2D}` | Store text in fixed-depth SumTree slots. |
| `backends::{AnchoredFixedSumTreeRope1D, AnchoredFixedSumTreeRope2D}` | Store text with anchors in fixed-depth SumTree slots. |
| `backends::{AdaptiveSumTreeAnchor1D, FixedSumTreeAnchor1D, FixedSumTreeAnchor2D}` | Maintain anchors for external text. The fixed-depth 2D variant accepts LF offsets. |
| `backends::{RopeFenwick1D, RopeFenwick2D}` | Store text in fixed-identity chunks indexed by a Fenwick tree. |
| `backends::{AnchoredRopeFenwick1D, AnchoredRopeFenwick2D}` | Store text and anchors in fixed-identity chunks indexed by a Fenwick tree. |
| `backends::{StructuralAnchorBst1D, StructuralAnchorBst2D}` | Maintain tree-backed anchors for external text. Supply line metadata to the 2D variant. |
| `backends::{AnchorPool1D, AnchorPool2D}` | Store absolute byte anchors for external text. The 2D variant also indexes caller-supplied LF metadata. |
| `backends::{AnchorFenwick1D, AnchorFenwick2D}` | Maintain byte anchors for external text in fixed chunks. The 2D variant also indexes caller-supplied LF metadata. |

The `1D` rope aliases index offsets. The `2D` rope aliases also maintain LF
line metadata. Particular position forms and conversions depend on the
backend's capability implementations.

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
- [0.12.0 benchmark results](https://codeberg.org/umukka/Texist/src/branch/main/docs/benchmarks/results/v0.12.0/results.md)
- [Changelog](https://codeberg.org/umukka/Texist/src/branch/main/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)
