# Semantics

## Coordinates and spans

Coordinates count from zero. `AbsolutePosition<U>` and `TextSize<U>` store
`u32` values. `TextOffset<U>` stores an `i32` displacement. Typed
constructors store the supplied values. Model operations check their own
bounds and capability requirements.

A text position can lie at the document end. Reading a single unit requires
content at that position. A nonempty UTF-8 span read or text edit requires
endpoints where UTF-8 can be split. A byte position inside a multibyte scalar
or a UTF-16 coordinate inside a surrogate pair can be within the document
length while being invalid as a split. Check the specific method when accepting
coordinates from an external source.

`BoundsSpan<P>` preserves endpoint order. Reads and replacements use
normalized half-open bounds where documented. `Extent<P, U>` can represent
both a displaced position and the span between it and its base. A negative
offset goes toward the start of the document. [Coordinate guide](guides/coordinates.md)

## Lines

An LF terminates the preceding line and creates a following line. An empty
document has one line. A final LF creates an empty final line. Row indices
count from zero, and `line_at` assigns the position on an LF to the preceding
line. Row reads exclude the LF. A multi-line read preserves LF separators
between the selected lines in the shared string and omits them from the
individual line ranges. CR in CRLF remains part of the line content.
[Line traits](../texist/src/model/mod.rs)

## Edits and batches

`TextEdit` replaces the range between the base and the base plus its offset.
A zero offset inserts. Empty content deletes the selected range.
`StructuralEdit` describes the same operation using the size of the
replacement in the chosen unit. Its `new_lines` field contains strictly
increasing, replacement-local byte offsets of LF bytes. An empty slice
represents zero LF bytes. Line-aware structural models validate these
offsets before editing.

Every entry in a checked batch refers to the same original document. Entries
share the offset and replacement. Nonempty selections must be disjoint.
Selections may touch, and multiple insertions may share one coordinate. The
checked paths reject selections that cross. Backends can validate and apply
edits right to left or group eligible edits that affect the same storage
region. Text batch results contain one removed string per input, in input
order. [Editing guide](guides/editing.md)

## Anchors and pairs

| Anchor before an edit | Result |
| --- | --- |
| `Before` at an insertion point | Stays at the start of the insertion. |
| `After` at an insertion point | Moves to the end of the insertion. |
| Strictly inside a nonempty deletion | Covered by the deletion. |
| `Before` at deletion start, or `After` at deletion end | Survives. |
| `After` at deletion start, or `Before` at deletion end | Covered by the deletion. |

Choose an immutable `AnchorDeleteBehaviour` when creating anchors or pairs.
`Destroy` invalidates a covered handle. `Collapse` preserves the handle at
the deletion seam. If the edit inserts replacement text, a covered
`Before` anchor collapses to its start and a covered `After` anchor to
its end. The surviving outer edge anchors still bracket the replacement.

Both endpoints of a pair use its selected behaviour. Destroying a covered
endpoint invalidates the pair and both endpoints. Collapsing a covered
endpoint keeps the pair and both endpoint identities. Endpoint order remains
the caller's original order, so resolve and normalize the bounds as needed.
Explicit destruction of pair-owned endpoints goes through the pair.

Handles are valid only while live and only with the originating model. Pool
slots can be reused after destruction. Use the model's comparison and
resolution methods to obtain document order or numeric positions. Start and
end sentinels are reserved identities for the current document edges.
[Anchor guide](guides/anchors.md)

## Checked operations

Prefer `try_*` for input that can be out of bounds, on an invalid split, or
otherwise rejected. Checked text edits, batches, and transactions validate
bounds, scalar boundaries, and size before mutating text or anchors.
Homogeneous batches check overlap during preflight. The transaction builder
checks overlap when building the transaction. The plain wrappers panic on
errors. A BST mutation that
reaches a storage limit can leave part of the edit applied. If a panic
interrupts a model mutation, discard the affected model and its handles.

`ReadTextSpan::try_read_span_into` preserves its output on invalid input.
`VisitTextLines::try_read_lines_into` preserves both output buffers on
invalid input. The unsafe structural batch API relies on the caller to
supply nondecreasing, disjoint resolved selections in snapshot coordinates.
[Edit errors](../texist/src/model/edit.rs) · [Structural batch contract](../texist/src/model/anchor/mod.rs)
