# Anchors and tracked ranges

Use an anchor for a position you will need after edits, such as a caret or a
diagnostic endpoint. Create it with `CreateAnchor` and resolve it when you
need a numeric position. Destroy standalone anchors when the application
drops the associated state. The same handle can remain live through many edits.

## Choose affinity and deletion behaviour at creation

Use `Before` when an insertion at the anchor should appear after it, and
`After` when an insertion at the anchor should appear before it. For
example, a caret that should advance when the user types uses `After`.
Two anchors at the same starting offset can resolve to different positions
after an insertion there. [Persistent anchors example](../../texist/examples/persistent_anchors.rs)

Pass `AnchorDeleteBehaviour::Collapse` for a caret that should remain
usable when its text is deleted. Its handle moves to the deletion seam.
Use `AnchorDeleteBehaviour::Destroy` for a marker that should expire
when its text is removed. At the start of a deletion, `Before` survives
and `After` is covered. At the end, `After` survives and `Before` is covered.
For replacements, a covered anchor that collapses follows its affinity
around the replacement text. Track which application objects an edit can
invalidate. A checked lookup can report a vacant slot, and a later
allocation can reuse that slot.
Keep handles with their originating model and retire them when they die.
[Complete lifetime rules](../semantics.md#anchors)

## Move an anchor

Import `MoveAnchorTo` for a target position and `MoveAnchorBy` for a signed
displacement. Both preserve the handle, affinity, and deletion behavior.
Target representations depend on the backend and can include coordinates,
other anchors, and line positions. A sentinel can serve as a target.
Offset moves clamp to the document edges in the requested unit, and
text-backed models require the resulting position to be a scalar boundary.
With `GraphemeUnit`, absolute and relative targets use extended grapheme
cluster boundaries. A relative move from inside a cluster returns
`MoveAnchorByError::Position(PositionError::InvalidSplit)`. An absolute move
can reposition that anchor at any valid target boundary.
Use `try_move_anchor_to` and `try_move_anchor_by` to handle invalid or
sentinel source handles and invalid target positions. The plain wrappers
panic on error.

This moves a caret one grapheme to the right, past the base letter and
its combining accent in one step.

```rust
use texist::{
    backends::AnchoredAdaptiveSumTreeRope2D,
    model::{
        PositionResolution,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor, MoveAnchorBy},
        unit::{ByteUnit, GraphemeUnit},
    },
};

let mut rope = AnchoredAdaptiveSumTreeRope2D::from_text("e\u{301}x");
let caret = CreateAnchor::create_anchor(
    &mut rope,
    ByteUnit::position(0),
    AnchorAffinity::After,
    AnchorDeleteBehaviour::Collapse,
);

rope.try_move_anchor_by(caret, GraphemeUnit::offset(1)).unwrap();
let position = PositionResolution::<_, ByteUnit>::resolve_position(&rope, caret);
assert_eq!(position, ByteUnit::position(3));
```

## Track a range

Create two independent anchors and store their handles in
`BoundsSpan<Anchor>`. Choose the start and end affinities according to how
insertions at the edges should affect the range.

| Range behavior | Start and end affinities |
| --- | --- |
| Include insertions at the edges | `Before`, then `After` |
| Exclude insertions at the edges | `After`, then `Before` |

Resolve the bounds with `SpanResolution` and normalize them when you need
an ordered range. Each endpoint has its own deletion behavior. If one
endpoint is destroyed, the application can retire the range and release the
surviving anchor. If creating the second anchor fails, release the first.
[Anchor ranges example](../../texist/examples/anchor_ranges.rs)

## Compare or inspect positions

Use resolved coordinates or supported `PositionOperations` methods to
compare locations. Look for `PositionQuery`, `SpanQuery`, and
`CoincidentAnchorAccess` when you need neighbors, containment, or all the
anchors at a boundary. Capability coverage varies by backend. Treat a
coincident group obtained for a query as short-lived and reacquire it after
edits. [Anchor capabilities](../../texist/src/model/anchor/mod.rs)
