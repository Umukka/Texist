use texist::model::anchor::AnchorDeleteBehaviour;
use texist::{
    backends::RopeBst2D,
    model::{
        AbsolutePosition, EditText, TextEdit,
        anchor::{AnchorAffinity, CreateAnchor, DestroyAnchor, PositionResolution},
        unit::CharUnit,
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = RopeBst2D::from_text("hello");
    let at = CharUnit::position(5);
    let before = rope.create_anchor(at, AnchorAffinity::Before, AnchorDeleteBehaviour::Destroy);
    let after = rope.create_anchor(at, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy);

    rope.try_apply_edit(TextEdit::new(after, CharUnit::offset(0), "🙂"))?;
    let left: AbsolutePosition<CharUnit> = rope.try_resolve_position(before)?;
    let right: AbsolutePosition<CharUnit> = rope.try_resolve_position(after)?;
    assert_eq!((left.raw, right.raw), (5, 6));

    rope.destroy_anchor(before);
    rope.destroy_anchor(after);
    Ok(())
}
