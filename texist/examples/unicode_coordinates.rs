use texist::{
    backends::AdaptiveSumTreeRope1D,
    model::{
        AbsolutePosition, BoundsSpan, EditText, ReadTextSpan, ReplaceTextError, TextEdit,
        anchor::PositionResolution,
        unit::{ByteUnit, CharUnit, Utf16Unit},
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = AdaptiveSumTreeRope1D::from_text("a🙂é");
    let after_emoji = ByteUnit::position(5);
    let scalar: AbsolutePosition<CharUnit> = rope.try_resolve_position(after_emoji)?;
    let utf16: AbsolutePosition<Utf16Unit> = rope.try_resolve_position(after_emoji)?;
    assert_eq!((scalar.raw, utf16.raw), (2, 3));

    let emoji = BoundsSpan::new(Utf16Unit::position(1), utf16);
    assert_eq!(rope.try_read_span(emoji)?, "🙂");
    assert_eq!(
        rope.try_apply_edit(TextEdit::replace(
            ByteUnit::position(1),
            Utf16Unit::offset(1),
            "!",
        )),
        Err(ReplaceTextError::InvalidSplit),
    );
    Ok(())
}
