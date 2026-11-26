use texist::{
    backends::AdaptiveSumTreeRope1D,
    edit_history::{branching::BranchingEditHistory, record::EditRecordBuilder},
    model::{BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::ByteUnit},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = AdaptiveSumTreeRope1D::from_text("ab");
    let mut history = BranchingEditHistory::new();
    let whole = BoundsSpan::new(ByteUnit::position(0), ByteUnit::position(2));

    for replacement in ["X", "Y"] {
        let removed = rope.try_apply_edit(TextEdit::replace(
            ByteUnit::position(1),
            ByteUnit::offset(1),
            replacement,
        ))?;
        let mut record = EditRecordBuilder::new();
        record.add_edit(1, replacement, removed);
        history.record(record.freeze());

        let record = history.undo().expect("one applied record");
        for edit in record.try_undo_edits()? {
            rope.try_apply_edit(edit)?;
        }
        assert_eq!(rope.try_read_span(whole.clone())?, "ab");
    }

    assert_eq!(history.redo_choice_count(), 2);
    let record = history.redo(1).expect("second redo choice");
    for edit in record.try_redo_edits()? {
        rope.try_apply_edit(edit)?;
    }
    assert_eq!(rope.try_read_span(whole)?, "aY");
    Ok(())
}
