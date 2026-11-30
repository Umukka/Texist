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
edits that change the length of the document.
[Batch editing example](../../texist/examples/batch_editing.rs)

For structural batches whose positions are already sorted, the
`SortedAbsolutePositionBatch` wrapper checks that order at construction.
The unsafe checked-application shortcut for structural batches requires the
resolved selections to be ordered and non-overlapping.
[Structural edit API](../../texist/src/model/anchor/mod.rs)

## Apply a text transaction

Use `TextTransactionBuilder` when edits have different replacements.
Add absolute-position edits with `push`, or add a shared replacement with
`push_batch`. All positions refer to the original document in the same
coordinate unit. The builder owns the replacement text.

```rust
use texist::{
    backends::RopeBst2D,
    model::{EditText, TextEdit, TextTransactionBuilder, unit::ByteUnit},
};

let mut rope = RopeBst2D::from_text("red green");
let mut builder = TextTransactionBuilder::new();
builder.push(TextEdit::replace(ByteUnit::position(0), ByteUnit::offset(3), "blue"));
builder.push(TextEdit::insert(ByteUnit::position(9), "!"));
let transaction = builder.build().unwrap();
let removed = rope.try_apply_transaction(&transaction).unwrap();
assert_eq!(&*removed[0], "red");
```

`build()` rejects overlapping selections. Insertions at the same position
appear in caller order. `try_apply_transaction` checks document bounds,
Unicode scalar boundaries, and size before applying any edits. Removed
strings follow input order, including the positions within each added batch.
A backend storage limit can interrupt a commit.

## Find and replace text

Import `TextQuery` and use `Pattern::exact` to search a rope or text
snapshot. Supply the search bounds as absolute UTF-8 byte positions. Matches
can cross leaf boundaries. `matches` iterates lazily, `find_all` collects
the non-overlapping matches, and `count_matches` counts them.
`find_last` finds the rightmost match, which may overlap an earlier match.

Enable `case-fold` and set `case_sensitive` to `false` for full Unicode
case folding in literal search. For example, `STRASSE` matches `Straße`
and returns its original byte span. Matches consume whole source scalars.
Case folding preserves distinctions between normalization forms.

Enable the Cargo feature `regex` and set `regex` to `true` for regular
expressions. Case-insensitive regex uses the regex engine's case rules.
Regex searches
copy spans that cross chunks into a contiguous string. Anchors such as `^` and
`$` see the selected span as the input, and match coordinates still refer
to the document. A malformed regular expression panics. Zero-width matches
are supported and can be used as insertion points in `replace_all`.

Set `whole_word` to require Unicode word boundaries at both ends of a match.
Boundaries are measured in the original document, including text outside
the search span. Whole-word queries segment a contiguous view of the
document and copy the text when it spans multiple chunks.

On an editable rope, `replace_all` finds non-overlapping matches in the
original document and applies them as one transaction with literal replacement
text. The normal anchor rules apply.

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

## Edit with a cursor

Import `CursorMutAt` to open a mutation cursor and `EditTextCursor` to edit
through it. Use `SeekTextCursor` to move the caret and `TextCursor` to get
its absolute byte position. For reads, import `CursorAt` and `ReadTextCursor`.

Fenwick and Fixed SumTree ropes, including their anchored variants, provide
`cursor_at` for reads and `cursor_mut_at` for reads and edits. Start or seek a
cursor using a byte, Unicode scalar, or UTF-16 position. Nearby seeks reuse
the current piece and its prefix counts. `try_read_to` appends the span
between the cursor and an endpoint in document order, then moves to that
endpoint.

Use `try_insert` for typing or `try_replace` with a signed byte offset for
replacement or deletion. On success the cursor lands immediately after
the replacement. Anchor behaviour follows the rope's normal edit rules.
Drop the cursor when you need to edit the rope through another API.

Standalone Adaptive SumTree ropes and both BST ropes also provide
`cursor_mut_at`. Edits that fit in the current leaf reuse its location.
BST edits that touch a cut use the normal editing path to preserve anchor
behaviour. Edits that change the tree shape locate the cursor again afterward.
