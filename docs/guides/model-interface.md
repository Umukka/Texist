# Model interface

Import model traits to use capabilities provided by a backend. Generic code can
depend on the capabilities it needs, such as `EditText<ByteUnit>` for applying
byte edits or `TextLineCount` for displaying line numbers.

| Task | Traits |
| --- | --- |
| Measure or read text | `TextLength<U>`, `ReadTextPosition<P, U>`, `ReadTextSpan<S>` |
| Search text and replace matches | `TextQuery`, `Pattern` |
| Load or write text | `LoadFromReader`, `WriteText` |
| Count, locate, or read lines | `TextLineCount`, `TextLineIndex<U>`, `VisitTextLines` |
| Apply text changes | `EditText<U>` |
| Group edits with independent replacement text | `TextTransactionBuilder<U>`, `TextTransaction<U>`, `EditText<U>` |
| Open text cursors | `CursorAt<U>`, `CursorMutAt<U>` |
| Navigate, read, or edit through a cursor | `TextCursor`, `SeekTextCursor<U>`, `ReadTextCursor<U>`, `EditTextCursor` |
| Apply changes to an index over external text | `StructuralEditModel<P, U>`, `StructuralSpanEdit<U>` |
| Create, resolve, or destroy persistent handles | `AnchorModel`, `CreateAnchor<P>`, `PositionResolution<P, U>`, `SpanResolution<S, U>`, `DestroyAnchor` |

Text traits and position and span resolution are available in
`texist::model`. Anchor and structural edit traits are available in
`texist::model::anchor`, which also exports the resolution traits.
In these signatures, `U` is the coordinate unit,
`P` the position type, and `S` the span type. A backend can support
multiple position types in one coordinate unit, such as a byte offset and a
persistent anchor that resolves to a byte offset.

`CursorAt<U>` and `CursorMutAt<U>` return cursors that borrow their model.
The same cursor can support seeking in several coordinate units. Cursor edits
use signed byte offsets relative to the caret.

An edit's base position and signed offset select the affected range.
`TextEdit` and `TextEditBatch` carry replacement text. Applying them returns
the removed text. Structural equivalents carry the new length and replacement
LF offsets for models over external text. Batches interpret positions in the
original document, and text edit results follow the caller's input order.

Checked operations use `try_*` and return typed errors. Use them when
positions or handles come from external input or may have become invalid.
The corresponding strict operations expect their inputs to satisfy the
model's contracts. See [semantics](../semantics.md) and the
[editing guide](editing.md) for those contracts and examples.
