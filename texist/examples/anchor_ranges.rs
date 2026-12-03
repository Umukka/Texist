use texist::{
    backends::AnchoredAdaptiveSumTreeRope1D,
    model::{
        AbsolutePosition, BoundsSpan, EditText, PositionResolution, SpanResolution, TextEdit,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, DestroyAnchor},
        unit::ByteUnit,
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = AnchoredAdaptiveSumTreeRope1D::from_text("abcde");
    let start = rope.try_create_anchor(
        ByteUnit::position(1),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    )?;
    let end = match rope.try_create_anchor(
        ByteUnit::position(4),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    ) {
        Ok(anchor) => anchor,
        Err(error) => {
            DestroyAnchor::try_destroy_anchor(&mut rope, start)?;
            return Err(error.into());
        }
    };
    let range = BoundsSpan::new(start, end);

    EditText::<ByteUnit>::try_insert(&mut rope, ByteUnit::position(1), "X")?;
    let resolved: BoundsSpan<AbsolutePosition<ByteUnit>> = rope.try_resolve_span(range.clone())?;
    assert_eq!((resolved.start.raw, resolved.end.raw), (1, 5));

    rope.try_apply_edit(TextEdit::delete(ByteUnit::position(0), ByteUnit::offset(2)))?;
    assert!(SpanResolution::<_, ByteUnit>::try_resolve_span(&rope, range).is_err());
    assert_eq!(rope.resolve_position(end), ByteUnit::position(3));
    DestroyAnchor::try_destroy_anchor(&mut rope, end)?;
    Ok(())
}
