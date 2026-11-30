use texist::{
    backends::{
        AdaptiveSumTreeRope2D, AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope2D,
        AnchoredRopeFenwick2D, FixedSumTreeRope2D, RopeBst1D, RopeBst2D, RopeFenwick2D,
    },
    model::{
        AbsolutePosition, BoundsSpan, EditText, PositionResolution, PositionSliceBatch,
        ReadTextSpan, ReplaceTextError, TextEdit, TextEditBatch, TextTransactionBuilder,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor},
        unit::{ByteUnit, Utf16Unit},
    },
};

type Position = AbsolutePosition<ByteUnit>;
type ByteSpan = BoundsSpan<Position>;

fn apply_mixed_transaction(mut rope: impl EditText<Utf16Unit> + ReadTextSpan<ByteSpan>) {
    let p = Utf16Unit::position;
    let o = Utf16Unit::offset;
    let mut builder = TextTransactionBuilder::new();
    builder.push(TextEdit::delete(p(8), o(-1)));
    builder.push(TextEdit::replace(p(1), o(2), "λ"));
    builder.push(TextEdit::insert(p(1), "L"));
    let positions = [p(7), p(5)];
    builder.push_batch(TextEditBatch::new(
        &PositionSliceBatch::new(&positions),
        o(0),
        "!",
    ));
    builder.push(TextEdit::insert(p(1), "R"));

    let removed = rope.apply_transaction(&builder.build().unwrap());
    assert_eq!(
        removed.iter().map(|text| text.as_ref()).collect::<Vec<_>>(),
        ["f", "🙂", "", "", "", ""],
    );
    assert_eq!(
        rope.read_span(ByteSpan::new(ByteUnit::position(0), ByteUnit::position(11))),
        "aLRλbc!de!"
    );
}

#[test]
fn mixed_transactions_apply_in_snapshot_coordinates() {
    let source = "a🙂bcdef";
    apply_mixed_transaction(RopeBst1D::from_text(source));
    apply_mixed_transaction(RopeBst2D::from_text(source));
    apply_mixed_transaction(AdaptiveSumTreeRope2D::from_text(source));
    apply_mixed_transaction(AnchoredAdaptiveSumTreeRope2D::from_text(source));
    apply_mixed_transaction(RopeFenwick2D::from_text(source));
    apply_mixed_transaction(AnchoredRopeFenwick2D::from_text(source));
    apply_mixed_transaction(FixedSumTreeRope2D::from_text(source));
    apply_mixed_transaction(AnchoredFixedSumTreeRope2D::from_text(source));
}

fn reject_then_commit<M>(mut rope: M)
where
    M: EditText<ByteUnit>
        + ReadTextSpan<ByteSpan>
        + CreateAnchor<Position>
        + PositionResolution<M::Anchor, ByteUnit>,
{
    let p = ByteUnit::position;
    let o = ByteUnit::offset;
    let anchor = rope.create_anchor(p(6), AnchorAffinity::After, AnchorDeleteBehaviour::Collapse);
    let endpoints = BoundsSpan::new(
        rope.create_anchor(p(5), AnchorAffinity::Before, AnchorDeleteBehaviour::Destroy),
        rope.create_anchor(p(7), AnchorAffinity::After, AnchorDeleteBehaviour::Destroy),
    );

    let mut builder = TextTransactionBuilder::new();
    builder.push(TextEdit::replace(p(5), o(3), "ok"));
    builder.push(TextEdit::insert(p(2), "!"));
    assert_eq!(
        rope.try_apply_transaction(&builder.build().unwrap()),
        Err(ReplaceTextError::InvalidSplit),
    );
    assert_eq!(rope.read_span(ByteSpan::new(p(0), p(8))), "a🙂bcd");
    assert_eq!(rope.resolve_position(anchor.clone()), p(6));
    assert_eq!(rope.resolve_position(endpoints.start.clone()), p(5));
    assert_eq!(rope.resolve_position(endpoints.end.clone()), p(7));

    let mut builder = TextTransactionBuilder::new();
    builder.push(TextEdit::replace(p(5), o(3), "ok"));
    builder.push(TextEdit::insert(p(0), ">"));
    rope.apply_transaction(&builder.build().unwrap());
    assert_eq!(rope.read_span(ByteSpan::new(p(0), p(8))), ">a🙂ok");
    assert_eq!(rope.resolve_position(anchor), p(8));
    assert_eq!(rope.resolve_position(endpoints.start), p(6));
    assert!(rope.try_resolve_position(endpoints.end).is_err());
}

#[test]
fn rejected_transaction_preserves_handles_and_text() {
    let source = "a🙂bcd";
    reject_then_commit(RopeBst2D::from_text(source));
    reject_then_commit(AnchoredAdaptiveSumTreeRope2D::from_text(source));
    reject_then_commit(AnchoredRopeFenwick2D::from_text(source));
    reject_then_commit(AnchoredFixedSumTreeRope2D::from_text(source));
}
