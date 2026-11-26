use texist::{
    backends::AdaptiveSumTreeRope1D,
    model::{BoundsSpan, EditText, ReadTextSpan, TextEdit, unit::CharUnit},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = AdaptiveSumTreeRope1D::from_text("hello world");
    let edit = TextEdit::replace(CharUnit::position(6), CharUnit::offset(5), "Texist");
    let removed = rope.try_apply_edit(edit)?;
    let whole = BoundsSpan::new(CharUnit::position(0), CharUnit::position(12));

    assert_eq!(&*removed, "world");
    assert_eq!(rope.try_read_span(whole)?, "hello Texist");
    Ok(())
}
