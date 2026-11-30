use texist::model::anchor::{AnchorAffinity, AnchorDeleteBehaviour};
use texist::{
    backends::{
        AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope2D, AnchoredRopeFenwick2D, RopeBst2D,
    },
    model::{
        AbsolutePosition, BoundsSpan, EditText, PositionResolution, PositionSliceBatch,
        ReadTextSpan, TextEdit, TextEditBatch,
        anchor::{
            AnchorAffinity::{After, Before},
            AnchorDeleteBehaviour::{Collapse, Destroy},
            CoincidentAnchorAccess, CreateAnchor, DestroyAnchor,
        },
        unit::ByteUnit,
    },
};

type Position = AbsolutePosition<ByteUnit>;

fn collapse_across_storage<M>(mut model: M)
where
    M: CreateAnchor<Position>
        + DestroyAnchor
        + CoincidentAnchorAccess
        + PositionResolution<M::Anchor, ByteUnit>
        + PositionResolution<Position, ByteUnit>
        + EditText<ByteUnit>
        + ReadTextSpan<BoundsSpan<Position>>,
{
    let p = ByteUnit::position;
    let before = model.create_anchor(p(5000), Before, Collapse);
    let after = model.create_anchor(p(7000), After, Collapse);
    let removed = model.create_anchor(p(5000), Before, Destroy);
    let endpoints = BoundsSpan::new(
        model.create_anchor(
            p(3000),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Collapse,
        ),
        model.create_anchor(
            p(6500),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Collapse,
        ),
    );
    model.apply_edit(TextEdit::new(p(1001), ByteUnit::offset(6500), "😀"));
    assert_eq!(model.resolve_position(before.clone()), p(1001));
    assert_eq!(model.resolve_position(after), p(1005));
    assert!(model.try_resolve_position(removed).is_err());
    assert_eq!(model.resolve_position(endpoints.start), p(1001));
    assert_eq!(model.resolve_position(endpoints.end), p(1005));
    let group = model.coincident_anchors_of(before.clone());
    assert!(
        model
            .coincident_anchors(group)
            .any(|anchor| anchor == before)
    );
    model.apply_edit(TextEdit::new(p(1001), ByteUnit::offset(0), "!"));
    assert_eq!(model.resolve_position(before.clone()), p(1001));
    model.destroy_anchor(before.clone());
    assert!(model.try_resolve_position(before).is_err());
}

fn touching_deletions<M>(mut model: M)
where
    M: CreateAnchor<Position>
        + PositionResolution<M::Anchor, ByteUnit>
        + PositionResolution<Position, ByteUnit>
        + EditText<ByteUnit>
        + ReadTextSpan<BoundsSpan<Position>>,
{
    let p = ByteUnit::position;
    let before = model.create_anchor(p(5), Before, Collapse);
    let after = model.create_anchor(p(5), After, Collapse);
    let positions = [p(2), p(4)];
    model.apply_batch(TextEditBatch::new(
        &PositionSliceBatch::new(&positions),
        ByteUnit::offset(2),
        "",
    ));
    assert_eq!(model.resolve_position(before), p(2));
    assert_eq!(model.resolve_position(after), p(2));
}

#[test]
fn collapse_keeps_handles_across_slots_and_leaves() {
    let text = "a".repeat(9000);
    collapse_across_storage(RopeBst2D::from_text(text.as_str()));
    collapse_across_storage(AnchoredAdaptiveSumTreeRope2D::from_text(text.as_str()));
    collapse_across_storage(AnchoredFixedSumTreeRope2D::from_text(text.as_str()));
    collapse_across_storage(AnchoredRopeFenwick2D::from_text(text.as_str()));
}

#[test]
fn collapse_follows_touching_batch_edits() {
    let text = "abcdefgh";
    touching_deletions(RopeBst2D::from_text(text));
    touching_deletions(AnchoredAdaptiveSumTreeRope2D::from_text(text));
    touching_deletions(AnchoredFixedSumTreeRope2D::from_text(text));
    touching_deletions(AnchoredRopeFenwick2D::from_text(text));
}

#[test]
fn adaptive_collapse_at_a_leaf_boundary_preserves_affinity() {
    // The initial 4,000 bytes are split evenly into two leaves.
    let mut rope = AnchoredAdaptiveSumTreeRope2D::from_text("a".repeat(4000));
    let p = ByteUnit::position;
    let before = rope.create_anchor(p(2001), Before, Collapse);
    rope.apply_edit(TextEdit::new(p(2000), ByteUnit::offset(4), ""));
    assert_eq!(rope.resolve_position(before), p(2000));
    // The next edit ends exactly at the leaf boundary.
    rope.apply_edit(TextEdit::new(p(1996), ByteUnit::offset(4), "xyz"));
    assert_eq!(rope.resolve_position(before), p(1996));
}
