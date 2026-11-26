use super::{
    AbsolutePosition, AnchorCreationError, BatchAnchorCreationError, BoundsSpan, Extent,
    ExtentBatch, InvalidHandle, OffsetSpan, OffsetSpanBatch, Point, PositionError,
    PositionSliceBatch, Row, SortedAbsolutePositionBatch, SortedBatchError, TextEditBatch,
    TextOffset, TextSize,
};
use crate::model::anchor::AnchorDeleteBehaviour;
use crate::{
    backends::{BstAnchor as Anchor, RopeBst2D, StructuralAnchorBst1D},
    model::{
        EditText, ReadTextPosition, ReadTextSpan, VisitTextLines,
        anchor::{
            AnchorAffinity, AnchorHandle, BatchCreateAnchors, BatchCreatePairs,
            CoincidentAnchorAccess, CreateAnchor, CreatePair, DestroyAnchor, DestroyPair,
            PairAffinity, PositionQuery, PositionResolution, SpanResolution, StructuralEditModel,
        },
        unit::{ByteUnit, CharUnit, Utf16Unit},
    },
};

#[test]
fn checked_reads_preserve_the_output_on_invalid_input() {
    let rope = RopeBst2D::from_text("a".repeat(2048) + "é");
    let at = AbsolutePosition::<ByteUnit>::new;
    let mut out = String::from("existing");
    assert_eq!(
        rope.try_read_span_into(BoundsSpan::new(at(0), at(2049)), &mut out),
        Err(PositionError::InvalidSplit)
    );
    assert_eq!(out, "existing");
    assert_eq!(
        rope.try_read_position(at(2050)),
        Err(PositionError::OutOfBounds)
    );
    let mut lines = String::from("existing");
    let mut line_ranges = vec![0..8];
    assert_eq!(
        VisitTextLines::try_read_lines_into(&rope, 1..3, &mut lines, &mut line_ranges),
        Err(PositionError::OutOfBounds)
    );
    assert_eq!(lines, "existing");
    assert_eq!(line_ranges, [0..8]);
}

#[test]
fn checked_anchor_batches_validate_buffers_and_report_completed_entries() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(4));
    let at = AbsolutePosition::<ByteUnit>::new;
    let positions = [at(2), at(1)];
    assert_eq!(
        SortedAbsolutePositionBatch::try_from_sorted(&positions),
        Err(SortedBatchError::Unsorted)
    );
    let positions = [at(2), at(2)];
    // SAFETY: These coordinates are nondecreasing and there are two entries.
    let sorted = unsafe { SortedAbsolutePositionBatch::from_sorted_unchecked(&positions) };
    let mut out = [Anchor::START_SENTINEL; 2];
    assert_eq!(
        BatchCreateAnchors::try_batch_create_anchors(
            &mut model,
            &sorted,
            &mut out[..1],
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy
        ),
        Err(BatchAnchorCreationError::OutputTooShort)
    );
    assert_eq!(out, [Anchor::START_SENTINEL; 2]);
    BatchCreateAnchors::try_batch_create_anchors(
        &mut model,
        &sorted,
        &mut out,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    )
    .unwrap();
    for anchor in out {
        assert_eq!(model.try_resolve_position(anchor), Ok(at(2)));
    }

    let positions = [at(1), at(5)];
    let batch = PositionSliceBatch::new(&positions);
    assert_eq!(
        BatchCreateAnchors::try_batch_create_anchors(
            &mut model,
            &batch,
            &mut out,
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy
        ),
        Err(BatchAnchorCreationError::Create {
            completed: 1,
            error: AnchorCreationError::Position(PositionError::OutOfBounds)
        })
    );
    let released = out[0];
    model.destroy_anchor(released);
    assert_eq!(model.try_anchor_pair(released), Err(InvalidHandle));
    assert!(matches!(
        model.try_query_position_at(at(5)),
        Err(PositionError::OutOfBounds)
    ));
}

#[test]
fn absolute_position_arithmetic_checks_coordinate_and_offset_ranges() {
    let at = AbsolutePosition::<ByteUnit>::new;
    let offset = TextOffset::<ByteUnit>::new;
    let high = at(i32::MAX as u32 + 1);
    let low = at(i32::MAX as u32);
    assert_eq!(low.checked_shift(offset(1)), Some(high));
    assert_eq!(high.checked_shift(offset(-1)), Some(low));
    assert_eq!(at(0).checked_shift(offset(-1)), None);
    assert_eq!(at(u32::MAX).checked_shift(offset(1)), None);
    assert_eq!(high.offset_from(low), offset(1));
    assert_eq!(low.offset_from(high), offset(-1));
    assert_eq!(at(0).checked_offset_from(high), Some(offset(i32::MIN)));
    assert_eq!(high.checked_offset_from(at(0)), None);
    assert_eq!(at(0).checked_offset_from(at(u32::MAX)), None);
    assert_eq!(at(u32::MAX).distance_to(at(0)), TextSize::new(u32::MAX));
}

#[test]
fn text_offset_subtraction_checks_both_limits() {
    let offset = TextOffset::<ByteUnit>::new;
    assert_eq!(offset(3).checked_sub(offset(-2)), Some(offset(5)));
    assert_eq!(
        offset(-1).checked_sub(offset(i32::MAX)),
        Some(offset(i32::MIN))
    );
    assert_eq!(offset(i32::MIN).checked_sub(offset(1)), None);
    assert_eq!(offset(i32::MAX).checked_sub(offset(-1)), None);
}

#[test]
fn span_utilities_preserve_direction_until_normalized() {
    let at = AbsolutePosition::<CharUnit>::new;
    let reversed = BoundsSpan::new(at(9), at(4));
    assert_eq!(reversed.normalized(), BoundsSpan::new(at(4), at(9)));
    assert_eq!(reversed.start, at(9));
    assert_eq!(reversed.size(), TextSize::new(5));
    assert!(!reversed.is_empty());
    assert!(BoundsSpan::at(at(9)).is_empty());

    let offset = TextOffset::<CharUnit>::new;
    let extent = Extent::new(at(9), offset(i32::MIN));
    assert_eq!(extent.size(), TextSize::new(i32::MIN.unsigned_abs()));
    assert_eq!(
        OffsetSpan::from(extent),
        OffsetSpan::new(at(9), offset(0), offset(i32::MIN))
    );
    let span = OffsetSpan::new(at(9), offset(i32::MIN), offset(i32::MAX));
    assert_eq!(span.size(), TextSize::new(u32::MAX));
}

#[test]
fn point_extent_rejects_unrepresentable_columns() {
    let row = Row::new(7);
    let point = Point::<Utf16Unit>::new(row, TextSize::new(i32::MAX as u32));
    let end = Extent::new(row.start(), TextOffset::new(i32::MAX));
    assert_eq!(point.checked_as_extent(), Some(end.clone()));
    assert_eq!(point.end(), end);
    assert_eq!(
        Point::<Utf16Unit>::new(row, TextSize::new(i32::MAX as u32 + 1)).checked_as_extent(),
        None
    );
}

#[test]
fn borrowed_batches_work_with_model_operations() {
    let at = AbsolutePosition::<ByteUnit>::new;
    let positions = [at(4), at(0), at(4)];
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(5));
    let mut borrowed = [Anchor::START_SENTINEL; 3];
    model.batch_create_anchors(
        &PositionSliceBatch::new(&positions),
        &mut borrowed,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    assert_eq!(
        borrowed.map(|anchor| model.resolve_position(anchor)),
        positions
    );
    let next = model.query_position_right(at(2));
    assert_eq!(next.distance, TextSize::new(2));
    StructuralEditModel::batch_apply_edit(
        &mut model,
        &PositionSliceBatch::new(&positions),
        TextOffset::new(0),
        TextSize::new(1),
    );
    assert_eq!(model.size(), TextSize::new(8));

    let mut rope = RopeBst2D::from_text("abcde");
    let positions = [at(0), at(4)];
    EditText::try_apply_batch(
        &mut rope,
        TextEditBatch::new(
            &PositionSliceBatch::new(&positions),
            TextOffset::new(1),
            "!",
        ),
    )
    .unwrap();
    assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(5))), "!bcd!");
    assert_eq!(
        EditText::try_apply_edit(
            &mut rope,
            super::TextEdit::new(at(99), TextOffset::new(0), "x"),
        ),
        Err(super::ReplaceTextError::OutOfBounds)
    );
    rope.apply_edit(super::TextEdit::new(at(5), TextOffset::new(0), "!"));
    assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(6))), "!bcd!!");
}

/// Sorted batches exercise the packed-coordinate view and transparent output-buffer adapter together.
#[test]
fn sorted_anchor_batches_preserve_duplicates_and_release_references() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(10));
    let values = [0, 0, 2, 5, 5, 9, 10];
    let batch = values.map(AbsolutePosition::new);
    let batch = SortedAbsolutePositionBatch::<ByteUnit>::from_sorted(&batch);
    let mut out = vec![Anchor::START_SENTINEL; values.len()];
    model.batch_create_anchors(
        &batch,
        &mut out,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    for (&handle, position) in out.iter().zip(values) {
        let actual: AbsolutePosition<ByteUnit> = model.resolve_position(handle);
        assert_eq!(actual.raw, position);
        let count = model
            .coincident_anchors(model.coincident_anchors_of(handle))
            .count();
        assert_eq!(
            count,
            values.iter().filter(|&&other| other == position).count()
        );
    }
    for handle in out {
        model.destroy_anchor(handle);
    }
    for value in values {
        assert!(
            model
                .query_position_at(AbsolutePosition::<ByteUnit>::new(value))
                .is_none()
        );
    }
    assert_eq!(model.size(), TextSize::new(10));
}

/// Character and UTF-16 batches must convert native positions before splitting UTF-8 storage.
#[test]
fn sorted_batches_convert_unicode_coordinates() {
    macro_rules! exercise {
        ($unit:ty, $values:expr) => {{
            let values = $values;
            let mut model = RopeBst2D::from_text("aé🙂\nx");
            let batch = values.map(AbsolutePosition::new);
            let batch = SortedAbsolutePositionBatch::<$unit>::from_sorted(&batch);
            let mut out = vec![Anchor::START_SENTINEL; values.len()];
            model.batch_create_anchors(
                &batch,
                &mut out,
                AnchorAffinity::Before,
                AnchorDeleteBehaviour::Destroy,
            );
            for (&handle, byte) in out.iter().zip([0, 1, 3, 3, 7, 8, 9]) {
                let actual: AbsolutePosition<ByteUnit> = model.resolve_position(handle);
                assert_eq!(actual.raw, byte);
            }
            for handle in out {
                model.destroy_anchor(handle);
            }
            assert_eq!(
                model.read_span(BoundsSpan::new(
                    Anchor::START_SENTINEL,
                    Anchor::END_SENTINEL
                )),
                "aé🙂\nx"
            );
        }};
    }
    exercise!(CharUnit, [0, 1, 2, 2, 3, 4, 5]);
    exercise!(Utf16Unit, [0, 1, 2, 2, 4, 5, 6]);
}

/// Shared-offset batches work both as positions and as owned pair spans.
#[test]
fn extent_and_offset_batches_create_independent_owned_results() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(20));
    let bases = vec![
        model.create_anchor(
            AbsolutePosition::<ByteUnit>::new(4),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        model.create_anchor(
            AbsolutePosition::<ByteUnit>::new(12),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
    ];
    let extents: ExtentBatch<_, ByteUnit> = ExtentBatch {
        bases: PositionSliceBatch::new(&bases),
        offset: TextOffset::<ByteUnit>::new(2),
    };
    let mut anchors = [Anchor::START_SENTINEL; 2];
    model.batch_create_anchors(
        &extents,
        &mut anchors,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    for (anchor, expected) in anchors.into_iter().zip([6, 14]) {
        let actual: AbsolutePosition<ByteUnit> = model.resolve_position(anchor);
        assert_eq!(actual.raw, expected);
    }
    let first = model.create_pair(
        BoundsSpan::new(bases[0], bases[0]),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let offsets: OffsetSpanBatch<_, ByteUnit> = OffsetSpanBatch {
        bases: PositionSliceBatch::new(&bases),
        start: TextOffset::<ByteUnit>::new(-1),
        end: TextOffset::new(3),
    };
    let mut pairs = [first; 2];
    model.batch_create_pairs(
        &offsets,
        &mut pairs,
        PairAffinity::Inner,
        AnchorDeleteBehaviour::Destroy,
    );
    for (pair, (start, end)) in pairs.into_iter().zip([(3, 7), (11, 15)]) {
        let actual: BoundsSpan<AbsolutePosition<ByteUnit>> = model.resolve_span(pair);
        assert_eq!((actual.start.raw, actual.end.raw), (start, end));
        model.destroy_pair(pair);
    }
    model.destroy_pair(first);
}
