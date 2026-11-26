use texist::model::anchor::AnchorDeleteBehaviour;
use texist::{
    backends::AnchoredAdaptiveSumTreeRope1D,
    model::{
        AbsolutePosition, BoundsSpan, EditText, TextEdit,
        anchor::{CreatePair, PairAffinity, PairAnchors, PositionResolution, SpanResolution},
        unit::ByteUnit,
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = AnchoredAdaptiveSumTreeRope1D::from_text("abcde");
    let bounds = BoundsSpan::new(ByteUnit::position(1), ByteUnit::position(4));
    let pair = rope.create_pair(bounds, PairAffinity::Outer, AnchorDeleteBehaviour::Destroy);
    let endpoints = rope.try_pair_anchors(pair)?;

    rope.try_apply_edit(TextEdit::insert(ByteUnit::position(1), "X"))?;
    let resolved: BoundsSpan<AbsolutePosition<ByteUnit>> = rope.try_resolve_span(pair)?;
    assert_eq!((resolved.start.raw, resolved.end.raw), (1, 5));

    // This deletion covers the start endpoint and destroys the pair.
    rope.try_apply_edit(TextEdit::delete(ByteUnit::position(0), ByteUnit::offset(2)))?;
    assert!(rope.try_pair_anchors(pair).is_err());
    let end: Result<AbsolutePosition<ByteUnit>, _> = rope.try_resolve_position(endpoints.end);
    assert!(end.is_err());
    Ok(())
}
