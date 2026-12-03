use texist::{
    backends::{
        AdaptiveSumTreeAnchor1D, AnchorFenwick1D, AnchorFenwick2D, AnchorPool1D,
        AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope2D, AnchoredRopeFenwick2D,
        FixedSumTreeAnchor1D, SnapshotAnchoredAdaptiveSumTreeRope2D,
    },
    model::{
        AbsolutePosition, EditText, Extent, Point, PositionError, PositionResolution,
        PositionSliceBatch, Row, TextEdit, TextEditBatch,
        anchor::{
            AnchorAffinity, AnchorDeleteBehaviour, AnchorHandle, AnchorModel, CreateAnchor,
            DestroyAnchor, MoveAnchorBy, MoveAnchorByError, MoveAnchorTo, MoveAnchorToError,
        },
        unit::{ByteUnit, CharUnit, GraphemeUnit, Utf16Unit},
    },
};

type BytePosition = AbsolutePosition<ByteUnit>;

fn move_stored_anchor<M>(mut model: M)
where
    M: MoveAnchorBy<ByteUnit>
        + MoveAnchorTo<BytePosition>
        + MoveAnchorTo<<M as AnchorModel>::Anchor>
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
    model.move_anchor_to(anchor.clone(), neighbor.clone());
    assert_eq!(model.resolve_position(anchor.clone()), p(3));
    assert_eq!(model.resolve_position(neighbor), p(3));
    assert_eq!(
        model.try_move_anchor_by(anchor.clone(), ByteUnit::offset(i32::MIN)),
        Ok(())
    );
    assert_eq!(model.resolve_position(anchor.clone()), p(0));
    assert_eq!(
        model.try_move_anchor_by(anchor.clone(), ByteUnit::offset(i32::MAX)),
        Ok(())
    );
    assert_eq!(model.resolve_position(anchor.clone()), p(9000));
    assert_eq!(
        model.try_move_anchor_to(anchor.clone(), p(9001)),
        Err(MoveAnchorToError::Target(PositionError::OutOfBounds))
    );
    assert_eq!(model.resolve_position(anchor.clone()), p(9000));
    assert_eq!(
        model.try_move_anchor_to(M::Anchor::START_SENTINEL, p(1)),
        Err(MoveAnchorToError::Sentinel)
    );
    assert_eq!(
        model.try_move_anchor_by(M::Anchor::END_SENTINEL, ByteUnit::offset(0)),
        Err(MoveAnchorByError::Sentinel)
    );
    model.destroy_anchor(anchor.clone());
    assert_eq!(
        model.try_move_anchor_to(anchor.clone(), p(1)),
        Err(MoveAnchorToError::InvalidHandle)
    );
    assert_eq!(
        model.try_move_anchor_by(anchor.clone(), ByteUnit::offset(0)),
        Err(MoveAnchorByError::InvalidHandle)
    );
    assert!(model.try_resolve_position(anchor).is_err());
}

#[test]
fn moves_keep_handles_live_across_slots_and_leaves() {
    let size = ByteUnit::size(9000);
    move_stored_anchor(AnchorPool1D::with_size(size));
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
            assert_eq!(
                rope.try_move_anchor_by(anchor.clone(), Utf16Unit::offset(-1)),
                Err(MoveAnchorByError::Position(PositionError::InvalidSplit))
            );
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

#[test]
fn moves_accept_line_positions_points_and_extents() {
    macro_rules! check {
        ($rope:ty) => {{
            let mut rope = <$rope>::from_text("hello\n🙂x");
            let p = ByteUnit::position;
            let anchor =
                rope.create_anchor(p(0), AnchorAffinity::Before, AnchorDeleteBehaviour::Destroy);
            let row = Row::new(1);
            rope.try_move_anchor_to(anchor, row.start()).unwrap();
            assert_eq!(
                PositionResolution::<_, ByteUnit>::resolve_position(&rope, anchor),
                p(6)
            );
            assert_eq!(
                rope.try_move_anchor_to(anchor, Point::new(row, Utf16Unit::size(1))),
                Err(MoveAnchorToError::Target(PositionError::InvalidSplit))
            );
            assert_eq!(
                PositionResolution::<_, ByteUnit>::resolve_position(&rope, anchor),
                p(6)
            );
            rope.try_move_anchor_to(anchor, Point::new(row, CharUnit::size(1)))
                .unwrap();
            assert_eq!(
                PositionResolution::<_, ByteUnit>::resolve_position(&rope, anchor),
                p(10)
            );
            rope.try_move_anchor_to(anchor, Extent::new(anchor, Utf16Unit::offset(-2)))
                .unwrap();
            assert_eq!(
                PositionResolution::<_, ByteUnit>::resolve_position(&rope, anchor),
                p(6)
            );
            rope.try_move_anchor_to(anchor, row.end()).unwrap();
            assert_eq!(
                PositionResolution::<_, ByteUnit>::resolve_position(&rope, anchor),
                p(11)
            );
        }};
    }
    check!(AnchoredAdaptiveSumTreeRope2D);
    check!(AnchoredFixedSumTreeRope2D);
    check!(AnchoredRopeFenwick2D);
    check!(SnapshotAnchoredAdaptiveSumTreeRope2D);
}

#[test]
fn grapheme_moves_follow_cluster_boundaries_and_clamp_offsets() {
    macro_rules! check {
        ($rope:ty) => {{
            let mut rope = <$rope>::from_text("a\r\ne\u{301}👩🏽‍🔬Z");
            let p = ByteUnit::position;
            let g = GraphemeUnit::position;
            let anchor = CreateAnchor::create_anchor(
                &mut rope,
                p(4),
                AnchorAffinity::Before,
                AnchorDeleteBehaviour::Collapse,
            );
            let at =
                |rope: &$rope| PositionResolution::<_, ByteUnit>::resolve_position(rope, anchor);
            assert_eq!(
                rope.try_move_anchor_by(anchor, GraphemeUnit::offset(1)),
                Err(MoveAnchorByError::Position(PositionError::InvalidSplit)),
            );
            assert_eq!(at(&rope), p(4));

            rope.try_move_anchor_to(anchor, g(2)).unwrap();
            rope.try_move_anchor_by(anchor, GraphemeUnit::offset(2))
                .unwrap();
            assert_eq!(at(&rope), p(21));
            rope.try_move_anchor_to(anchor, Extent::new(anchor, GraphemeUnit::offset(-1)))
                .unwrap();
            assert_eq!(at(&rope), p(6));
            rope.try_move_anchor_to(anchor, Point::new(Row::new(1), GraphemeUnit::size(2)))
                .unwrap();
            assert_eq!(at(&rope), p(21));
            assert_eq!(
                rope.try_move_anchor_to(anchor, Point::new(Row::new(0), GraphemeUnit::size(2))),
                Err(MoveAnchorToError::Target(PositionError::InvalidSplit)),
            );
            assert_eq!(
                rope.try_move_anchor_to(anchor, g(6)),
                Err(MoveAnchorToError::Target(PositionError::OutOfBounds)),
            );
            assert_eq!(at(&rope), p(21));

            rope.try_move_anchor_by(anchor, GraphemeUnit::offset(i32::MIN))
                .unwrap();
            assert_eq!(at(&rope), p(0));
            rope.try_move_anchor_by(anchor, GraphemeUnit::offset(i32::MAX))
                .unwrap();
            assert_eq!(at(&rope), p(22));
            assert_eq!(
                rope.try_move_anchor_to(AnchorHandle::START_SENTINEL, g(1)),
                Err(MoveAnchorToError::Sentinel),
            );
            assert_eq!(
                rope.try_move_anchor_by(AnchorHandle::END_SENTINEL, GraphemeUnit::offset(0)),
                Err(MoveAnchorByError::Sentinel),
            );
            rope.destroy_anchor(anchor);
            assert_eq!(
                rope.try_move_anchor_to(anchor, g(1)),
                Err(MoveAnchorToError::InvalidHandle)
            );
            assert_eq!(
                rope.try_move_anchor_by(anchor, GraphemeUnit::offset(0)),
                Err(MoveAnchorByError::InvalidHandle),
            );
        }};
    }
    check!(AnchoredAdaptiveSumTreeRope2D);
    check!(AnchoredFixedSumTreeRope2D);
    check!(AnchoredRopeFenwick2D);
    check!(SnapshotAnchoredAdaptiveSumTreeRope2D);
}
