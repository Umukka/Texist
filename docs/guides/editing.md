# Editing

## Apply a single edit

Bring `EditText` into scope. Build a `TextEdit::insert`,
`TextEdit::delete`, or `TextEdit::replace` to describe the operation.
Deletion and replacement take a base position and a signed offset to the
other endpoint. For example, a base at scalar 4 and an offset of −2 select
the same text as a base at scalar 2 and an offset of 2. The base can also
be a live anchor on backends that resolve that position form.

Call `try_apply_edit` for a checked operation. Its `Box<str>` result
contains the previous text selected by the edit, which the application can
store in an undo record. Insertions return empty removed text.
[Basic rope example](../../texist/examples/basic_rope.rs) ·
[Error and mutation behavior](../semantics.md#checked-operations)

## Apply a snapshot batch

Put the original positions in a `PositionSliceBatch` and pass it to
`TextEditBatch::new` with one shared offset and replacement string. Disjoint
selections can be supplied in any order. `try_apply_batch` resolves them
against the original document and returns removed strings in that same
caller order. Snapshot coordinates are especially useful for multicursor
edits that change the length of the document. If an operation needs
different replacements at different positions, it cannot express them as
one `TextEditBatch`. [Batch editing example](../../texist/examples/batch_editing.rs)

For structural batches whose positions are already sorted, the
`SortedAbsolutePositionBatch` wrapper checks that order at construction.
The unsafe checked-application shortcut for structural batches requires the
resolved selections to be ordered and non-overlapping.
[Structural edit API](../../texist/src/model/anchor.rs)

## Coordinate with an external text buffer

Use `AnchorFenwick` or `StructuralAnchorBst1D` to track byte positions without
duplicating the text. Initialize with the current byte length. Validate the
range and UTF-8 boundary points using the text buffer. Convert the
`TextEdit` to length-only data with `try_structural_edit`, then use
`StructuralEditModel::try_apply_structural_edit` and apply the prepared
replacement to the buffer. The application's commit and recovery logic
must keep both sides synchronized. A plain string replacement with
prevalidated boundaries is one way to arrange this.

For `StructuralAnchorBst2D` and `AnchorFenwick2D`, use the same trait.
A structural edit carries the replacement's LF byte offsets in `new_lines`,
measured from the replacement start. Converting from a text edit or text
batch captures those offsets automatically. An empty slice means the
replacement has zero LF bytes. The 1D backends ignore the field.
[External text storage example](../../texist/examples/external_text_storage.rs) ·
[Structural BST operations](../../texist/src/backends/sumtree/bst/anchor/structural.rs)
