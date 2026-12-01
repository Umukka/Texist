# Edit history

An `EditRecord` holds a transaction's original byte positions, inserted text,
and removed text. The application owns the document and supplies the record
after applying the original edit.

## Record and replay a transaction

1. Resolve the selections to byte coordinates in the pre-edit document.
   For each replacement, record the lower byte endpoint.
2. Apply the edits and capture their removed text.
3. Build a record with `EditRecordBuilder::add_edit`, or use
   `add_batch_edit` to store a shared replacement once. Use one record for
   edits with coordinates in the same pre-edit document. Call `build()`
   to check for overlapping source ranges and unrepresentable byte
   coordinates, then store the record in the history. `freeze()` performs
   the same checks and panics if validation fails.
4. To undo or redo, get the record from the history and apply
   `try_undo_edits` or `try_redo_edits` in returned order through
   `EditText`. Undo adjusts byte positions for the effects of the original
   edits. Redo uses the original positions.

Histories move their cursor when they hand you a record. Your application
is responsible for keeping its document at the corresponding state if it
validates, rejects, or interrupts a replay. Records restore text through
ordinary edits. Selections and anchor identities destroyed by the original
edit need application-level state if you want to restore them.
[Record implementation](../../texist/src/edit_history/record.rs)

## Linear and branching navigation

`LinearEditHistory` keeps a sequence and an applied prefix. Undo moves back
one record, redo moves forward one, and recording after undo discards the
redo tail. [Linear history example](../../texist/examples/linear_history.rs)

`BranchingEditHistory` preserves existing continuations when you record
from an earlier state. `redo_choice_count` reports how many continuations
are available at the current state, and `redo(index)` selects one. A
branch can be revisited by undoing to a shared state and redoing the chosen
continuation. [Branching history example](../../texist/examples/branching_history.rs)
