use texist::{
    backends::{
        AdaptiveSumTreeRope2D, AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope2D,
        AnchoredRopeFenwick2D, FixedSumTreeRope2D, RopeBst1D, RopeBst2D, RopeFenwick2D,
    },
    model::{
        AbsolutePosition, BoundsSpan, EditText, PositionResolution, PositionSliceBatch,
        ReadTextSpan, ReplaceTextError, TextEdit, TextEditBatch, TextTransactionBuilder,
        anchor::{
            AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor, CreatePair, PairAffinity,
            PairAnchors,
        },
        unit::{ByteUnit, Utf16Unit},
    },
};

type Position = AbsolutePosition<ByteUnit>;
type Span = BoundsSpan<Position>;

fn apply_mixed_transaction(mut rope: impl EditText<Utf16Unit> + ReadTextSpan<Span>) {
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
        rope.read_span(Span::new(ByteUnit::position(0), ByteUnit::position(11))),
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
        + ReadTextSpan<Span>
        + CreateAnchor<Position>
        + CreatePair<Span>
        + PairAnchors
        + PositionResolution<M::Anchor, ByteUnit>,
{
    let p = ByteUnit::position;
    let o = ByteUnit::offset;
    let anchor = rope.create_anchor(p(6), AnchorAffinity::After, AnchorDeleteBehaviour::Collapse);
    let pair = rope.create_pair(
        Span::new(p(5), p(7)),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let endpoints = rope.pair_anchors(pair.clone());

    let mut builder = TextTransactionBuilder::new();
    builder.push(TextEdit::replace(p(5), o(3), "ok"));
    builder.push(TextEdit::insert(p(2), "!"));
    assert_eq!(
        rope.try_apply_transaction(&builder.build().unwrap()),
        Err(ReplaceTextError::InvalidSplit),
    );
    assert_eq!(rope.read_span(Span::new(p(0), p(8))), "a🙂bcd");
    assert_eq!(rope.resolve_position(anchor.clone()), p(6));
    assert!(rope.pair_anchors(pair) == endpoints);
    assert_eq!(rope.resolve_position(endpoints.start.clone()), p(5));
    assert_eq!(rope.resolve_position(endpoints.end.clone()), p(7));

    let mut builder = TextTransactionBuilder::new();
    builder.push(TextEdit::replace(p(5), o(3), "ok"));
    builder.push(TextEdit::insert(p(0), ">"));
    rope.apply_transaction(&builder.build().unwrap());
    assert_eq!(rope.read_span(Span::new(p(0), p(8))), ">a🙂ok");
    assert_eq!(rope.resolve_position(anchor), p(8));
    assert!(rope.try_resolve_position(endpoints.start).is_err());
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
