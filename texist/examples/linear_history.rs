use texist::{
    backends::AdaptiveSumTreeRope1D,
    edit_history::{linear::LinearEditHistory, record::EditRecordBuilder},
    model::{BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::ByteUnit},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = AdaptiveSumTreeRope1D::from_text("abc");
    let mut history = LinearEditHistory::new();
    let whole = BoundsSpan::new(ByteUnit::position(0), ByteUnit::position(3));

    let removed = rope.try_apply_edit(TextEdit::replace(
        ByteUnit::position(1),
        ByteUnit::offset(1),
        "X",
    ))?;
    let mut record = EditRecordBuilder::new();
    record.add_edit(1, "X", removed);
    history.record(record.freeze());
    assert_eq!(rope.try_read_span(whole.clone())?, "aXc");

    for edit in history
        .undo()
        .expect("one applied record")
        .try_undo_edits()?
    {
        rope.try_apply_edit(edit)?;
    }
    assert_eq!(rope.try_read_span(whole.clone())?, "abc");

    for edit in history.redo().expect("one redo record").try_redo_edits()? {
        rope.try_apply_edit(edit)?;
    }
    assert_eq!(rope.try_read_span(whole)?, "aXc");
    Ok(())
}
