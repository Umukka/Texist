use texist::model::anchor::AnchorDeleteBehaviour;
use texist::{
    backends::AnchorFenwick1D,
    model::{
        TextEdit,
        anchor::{AnchorAffinity, CreateAnchor, DestroyAnchor, StructuralEditModel},
        unit::ByteUnit,
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::from("a🙂z");
    let mut anchors =
        AnchorFenwick1D::with_size(ByteUnit::size(text.len().try_into()?), ByteUnit::size(4));
    let end_of_emoji = ByteUnit::position(5);
    let caret = anchors.create_anchor(
        end_of_emoji,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let bytes = 1..5;
    let edit = TextEdit::replace(ByteUnit::position(1), ByteUnit::offset(4), "é");

    // Validate the UTF-8 range before changing the length-only index.
    assert_eq!(text.get(bytes.clone()), Some("🙂"));
    anchors.try_apply_structural_edit(edit.try_structural_edit()?)?;
    text.replace_range(bytes, edit.content);

    assert_eq!(text, "aéz");
    assert_eq!(anchors.try_resolve_anchor(caret)?, ByteUnit::position(3));
    anchors.destroy_anchor(caret);
    Ok(())
}
