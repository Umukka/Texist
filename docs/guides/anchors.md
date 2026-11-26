# Anchors and pairs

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
around the replacement text. Track which application objects an edit can invalidate. A checked lookup
can report a vacant slot, and a later allocation can reuse that slot.
Keep handles with their originating model and retire them when they die.
[Complete lifetime rules](../semantics.md#anchors-and-pairs)

## Track a range

Create a pair from bounds using `CreatePair`. Think of its affinity in
terms of a nonempty range with ordered start and end positions.

| Pair affinity | Start and end affinities | Insertion at either edge |
| --- | --- | --- |
| `Inner` | `After`, then `Before` | Inserted text stays outside the range. |
| `Outer` | `Before`, then `After` | Inserted text enters the range. |

`PairAnchors` retrieves endpoint handles and `SpanResolution` resolves the
pair into numeric bounds on supported backends. The original endpoint order
matters, and each endpoint follows its own affinity. Resolve and normalize
the bounds when the operation expects an ordered interval. Call
`DestroyPair` to remove a live pair. Pass `Destroy` to have coverage of
one endpoint invalidate the pair. Pass `Collapse` to preserve both
endpoint handles and move each covered endpoint to the seam. [Anchor pairs example](../../texist/examples/anchor_pairs.rs)

## Compare or inspect positions

Use resolved coordinates or supported `PositionOperations` methods to
compare locations. Look for `PositionQuery`, `SpanQuery`, and
`CoincidentAnchorAccess` when you need neighbors, containment, or all the
anchors at a boundary. Capability coverage varies by backend. Treat a
coincident group obtained for a query as short-lived and reacquire it after
edits. [Anchor capabilities](../../texist/src/model/anchor/mod.rs)
