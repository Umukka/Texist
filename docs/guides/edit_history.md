# Edit history

An `EditRecord` holds a transaction's original byte positions, inserted text,
and removed text. The application owns the document and supplies the record
after applying the original edit.

## Record and replay a transaction

1. Use a byte-coordinate transaction. Resolve selections expressed in other
   units to byte coordinates in the original document before building it.
2. Apply the transaction and capture the removed strings in input order.
3. Pass the transaction and removed strings to `EditRecord::from_transaction`.
   The record preserves application order for edits at the same position.
4. To undo or redo, get the record from the history and apply
   `try_undo_edits` or `try_redo_edits` in returned order through
   `EditText`. Undo adjusts byte positions for the effects of the original
   edits. Redo uses the original positions.

When recording edits manually with `EditRecordBuilder`, use the lower byte
endpoint of each original selection. For edits at the same byte position,
add them in the order they were applied. Use `add_batch_edit` to store shared
replacement text once.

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
