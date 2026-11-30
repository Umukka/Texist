use texist::{
    backends::{
        AdaptiveSumTreeAnchor1D, AnchorFenwick1D, AnchorFenwick2D, AnchoredAdaptiveSumTreeRope2D,
        AnchoredFixedSumTreeRope2D, AnchoredRopeFenwick2D, FixedSumTreeAnchor1D,
        SnapshotAnchoredAdaptiveSumTreeRope2D,
    },
    model::{
        AbsolutePosition, EditText, PositionResolution, PositionSliceBatch, TextEdit,
        TextEditBatch,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor, DestroyAnchor, MoveAnchor},
        unit::{ByteUnit, CharUnit, Utf16Unit},
    },
};

type BytePosition = AbsolutePosition<ByteUnit>;

fn move_stored_anchor<M>(mut model: M)
where
    M: MoveAnchor<ByteUnit>
        + CreateAnchor<BytePosition>
        + PositionResolution<M::Anchor, ByteUnit>
        + DestroyAnchor,
{
    let p = ByteUnit::position;
    let anchor = model.create_anchor(
        p(2),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Collapse,
    );
    let neighbor = model.create_anchor(p(3), AnchorAffinity::After, AnchorDeleteBehaviour::Destroy);
    model.move_anchor_to(anchor.clone(), p(4));
    assert_eq!(model.resolve_position(anchor.clone()), p(4));
    model.move_anchor_to(anchor.clone(), p(8500));
    model.move_anchor_by(anchor.clone(), ByteUnit::offset(-4000));
    assert_eq!(model.resolve_position(anchor.clone()), p(4500));
    model.move_anchor_to(anchor.clone(), p(3));
    assert_eq!(model.resolve_position(anchor.clone()), p(3));
    assert_eq!(model.resolve_position(neighbor), p(3));
    model.destroy_anchor(anchor.clone());
    assert!(model.try_resolve_position(anchor).is_err());
}

#[test]
fn moves_keep_handles_live_across_slots_and_leaves() {
    let size = ByteUnit::size(9000);
    move_stored_anchor(AnchorFenwick1D::with_size(size, ByteUnit::size(128)));
    move_stored_anchor(AnchorFenwick2D::from_text(
        &"a".repeat(9000),
        ByteUnit::size(128),
    ));
    move_stored_anchor(FixedSumTreeAnchor1D::with_size(size, ByteUnit::size(128)));
    move_stored_anchor(AdaptiveSumTreeAnchor1D::with_size(size));
    move_stored_anchor(SnapshotAnchoredAdaptiveSumTreeRope2D::from_text(
        "a".repeat(9000),
    ));
}

#[test]
fn moved_anchors_keep_affinity_and_deletion_behavior_in_unicode_edits() {
    macro_rules! check {
        ($rope:ty) => {{
            let mut rope = <$rope>::from_text(format!("a{}🙂b", "x".repeat(5000)));
            let anchor = rope.create_anchor(
                ByteUnit::position(1),
                AnchorAffinity::After,
                AnchorDeleteBehaviour::Collapse,
            );
            rope.move_anchor_to(anchor.clone(), CharUnit::position(5001));
            rope.move_anchor_by(anchor.clone(), Utf16Unit::offset(2));
            assert_eq!(
                rope.resolve_position(anchor.clone()),
                ByteUnit::position(5005)
            );
            let invalid = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                rope.move_anchor_by(anchor.clone(), Utf16Unit::offset(-1));
            }));
            assert!(invalid.is_err());
            assert_eq!(
                rope.resolve_position(anchor.clone()),
                ByteUnit::position(5005)
            );
            rope.apply_edit(TextEdit::replace(
                ByteUnit::position(5001),
                ByteUnit::offset(5),
                "é",
            ));
            assert_eq!(rope.resolve_position(anchor), ByteUnit::position(5003));
        }};
    }
    check!(AnchoredRopeFenwick2D);
    check!(AnchoredFixedSumTreeRope2D);
    check!(AnchoredAdaptiveSumTreeRope2D);
}

#[test]
fn destroyed_forwarded_handles_do_not_alias_new_destination_anchors() {
    for batch in [false, true] {
        let mut rope = AnchoredRopeFenwick2D::with_chunk_size("aaaabbbbbbbb", ByteUnit::size(4));
        let p = ByteUnit::position;
        let anchor =
            rope.create_anchor(p(1), AnchorAffinity::After, AnchorDeleteBehaviour::Destroy);
        rope.move_anchor_to(anchor, p(9));
        if batch {
            let starts = [p(9), p(10)];
            rope.apply_batch(TextEditBatch::new(
                &PositionSliceBatch::new(&starts),
                ByteUnit::offset(1),
                "",
            ));
        } else {
            rope.apply_edit(TextEdit::delete(p(9), ByteUnit::offset(1)));
        }
        let new = rope.create_anchor(p(9), AnchorAffinity::After, AnchorDeleteBehaviour::Destroy);
        assert_eq!(rope.try_resolve_anchor(new), Ok(p(9)));
        assert!(rope.try_resolve_anchor(anchor).is_err());
        rope.try_destroy_anchor(new).unwrap();
    }
}
