use texist::{
    backends::{AnchorPool1D, AnchorPool2D, AnchorPoolAnchor},
    model::{
        BatchStructuralOffsetEditError, Point, PositionError, PositionResolution,
        PositionSliceBatch, Row, SpanResolution, StructuralEdit, StructuralEditBatch,
        StructuralOffsetEditError, TextLineCount, TextLineIndex,
        anchor::{
            AnchorAffinity::{After, Before},
            AnchorDeleteBehaviour::{Collapse, Destroy},
            AnchorHandle, CoincidentAnchorAccess, CreateAnchor, DestroyAnchor, MoveAnchorBy,
            MoveAnchorTo, StructuralEditModel,
        },
        unit::ByteUnit,
    },
};

#[test]
fn absolute_anchors_move_and_follow_structural_edits() {
    let p = ByteUnit::position;
    let mut pool = AnchorPool1D::with_size(ByteUnit::size(20));
    let left = pool.create_anchor(p(5), Before, Destroy);
    let right = pool.create_anchor(p(10), After, Destroy);
    let collapsed = pool.create_anchor(p(7), After, Collapse);
    let deleted = pool.create_anchor(p(8), Before, Destroy);
    pool.try_apply_structural_edit(StructuralEdit::new(
        p(10),
        ByteUnit::offset(-5),
        ByteUnit::size(2),
        Box::new([1]),
    ))
    .unwrap();
    assert_eq!(pool.resolve_position(left), p(5));
    assert_eq!(pool.resolve_position(right), p(7));
    assert_eq!(pool.resolve_position(collapsed), p(7));
    assert!(pool.try_resolve_position(deleted).is_err());
    assert_eq!(pool.anchor_count(), 3);
    let group = pool.coincident_anchors_of(right);
    assert_eq!(pool.coincident_anchors(group).len(), 2);

    pool.move_anchor_by(collapsed, ByteUnit::offset(3));
    pool.move_anchor_to(left, p(10));
    assert_eq!(
        pool.resolve_position(collapsed),
        pool.resolve_position(left)
    );
    pool.destroy_anchor(left);
    assert_eq!(
        pool.resolve_position(AnchorPoolAnchor::START_SENTINEL),
        p(0)
    );
    assert_eq!(pool.resolve_position(AnchorPoolAnchor::END_SENTINEL), p(17));
}

#[test]
fn snapshot_batch_resolves_handles_before_commit_and_rejects_invalid_edits() {
    let p = ByteUnit::position;
    let mut pool = AnchorPool1D::with_size(ByteUnit::size(20));
    let a = pool.create_anchor(p(2), After, Destroy);
    let b = pool.create_anchor(p(8), After, Destroy);
    let survivor = pool.create_anchor(p(15), Before, Collapse);
    let starts = [b, a];
    pool.try_apply_structural_batch(StructuralEditBatch::new(
        &PositionSliceBatch::new(&starts),
        ByteUnit::offset(2),
        ByteUnit::size(1),
        Box::new([]),
    ))
    .unwrap();
    assert!(pool.try_resolve_position(a).is_err());
    assert!(pool.try_resolve_position(b).is_err());
    assert_eq!(pool.resolve_position(survivor), p(13));
    assert_eq!(pool.size(), ByteUnit::size(18));

    let starts = [p(0), p(1)];
    assert_eq!(
        pool.try_batch_apply_edit(
            &PositionSliceBatch::new(&starts),
            ByteUnit::offset(3),
            ByteUnit::size(1),
        ),
        Err(BatchStructuralOffsetEditError::OverlappingEdits)
    );
    assert_eq!(
        pool.try_insert(p(1), ByteUnit::size(u32::MAX)),
        Err(StructuralOffsetEditError::SizeOverflow),
    );
    assert_eq!(pool.resolve_position(survivor), p(13));
    assert_eq!(pool.size(), ByteUnit::size(18));
    assert_eq!(pool.anchor_count(), 1);
}

#[test]
fn two_dimensional_pool_updates_rows_and_resolves_byte_points() {
    let p = ByteUnit::position;
    let mut pool = AnchorPool2D::from_text("a\n🙂b\nc\n");
    let row = Row::new(1);
    let point = Point::new(row, ByteUnit::size(4));
    let anchor = pool.create_anchor(point, Before, Collapse);
    assert_eq!(pool.resolve_position(anchor), p(6));
    assert_eq!(pool.resolve_position(row.end()), p(7));
    assert_eq!(pool.line_at(p(7)), row);
    assert_eq!(pool.line_at(p(8)), Row::new(2));
    assert_eq!(pool.line_count(), 4);
    assert_eq!(
        pool.try_resolve_position(Point::new(row, ByteUnit::size(6))),
        Err(PositionError::OutOfBounds),
    );

    let edit = StructuralEdit::replace(
        p(1),
        ByteUnit::offset(1),
        ByteUnit::size(3),
        Box::new([0, 2]),
    );
    pool.try_apply_structural_edit(edit).unwrap();
    assert_eq!(pool.resolve_position(anchor), p(8));
    assert_eq!(pool.line_at(p(8)), Row::new(2));
    assert_eq!(pool.resolve_span(Row::new(2)).end, p(9));
    assert_eq!(pool.resolve_span(Row::new(4)).start, p(12));
    assert_eq!(pool.line_count(), 5);
}

#[test]
fn two_dimensional_batch_validates_lf_offsets_before_changing_the_pool() {
    let p = ByteUnit::position;
    assert!(matches!(
        AnchorPool2D::try_with_line_offsets(ByteUnit::size(4), vec![2, 2]),
        Err(StructuralOffsetEditError::InvalidLineBreakOffsets)
    ));
    let mut pool = AnchorPool2D::try_with_line_offsets(ByteUnit::size(7), vec![1, 4]).unwrap();
    let anchor = pool.create_anchor(p(6), After, Destroy);
    let positions = [p(4), p(1)];
    let batch = PositionSliceBatch::new(&positions);
    let make_edit =
        |lines| StructuralEditBatch::new(&batch, ByteUnit::offset(1), ByteUnit::size(2), lines);
    assert_eq!(
        pool.try_apply_structural_batch(make_edit(Box::new([2]))),
        Err(BatchStructuralOffsetEditError::Edit(
            StructuralOffsetEditError::InvalidLineBreakOffsets
        ))
    );
    assert_eq!(pool.resolve_position(anchor), p(6));
    assert_eq!(pool.resolve_span(Row::new(1)).end, p(4));

    pool.try_apply_structural_batch(make_edit(Box::new([0, 1])))
        .unwrap();
    assert_eq!(pool.line_count(), 5);
    assert_eq!(pool.resolve_position(anchor), p(8));
    assert_eq!(pool.resolve_span(Row::new(4)).start, p(7));
    assert_eq!(pool.resolve_span(Row::new(4)).end, p(9));
}
