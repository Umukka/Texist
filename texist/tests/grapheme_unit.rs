use texist::{
    backends::{
        AdaptiveSumTreeRope1D, AnchoredAdaptiveSumTreeRope1D, AnchoredFixedSumTreeRope1D,
        AnchoredRopeFenwick1D, FixedSumTreeRope1D, RopeBst1D, RopeFenwick1D, RopeFenwick2D,
        SnapshotFixedSumTreeRope2D, SnapshotRopeFenwick1D,
    },
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, CursorAt, CursorMutAt, EditText, Extent,
        Point, PositionError, PositionResolution, PositionSliceBatch, ReadTextCursor,
        ReadTextPosition, ReadTextSpan, Row, SeekTextCursor, TextCursor, TextEdit, TextEditBatch,
        TextLength, TextLineIndex, TextTransactionBuilder,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor},
        unit::{ByteUnit, CharUnit, GraphemeUnit, TextUnit, Utf16Unit},
    },
};

fn exercise_rope<T>(mut rope: T)
where
    T: TextLength<GraphemeUnit>
        + ReadTextPosition<AbsolutePosition<GraphemeUnit>, GraphemeUnit>
        + ReadTextSpan<BoundsSpan<AbsolutePosition<GraphemeUnit>>>
        + ReadTextSpan<Extent<AbsolutePosition<GraphemeUnit>, GraphemeUnit>>
        + PositionResolution<AbsolutePosition<GraphemeUnit>, GraphemeUnit>
        + PositionResolution<AbsolutePosition<GraphemeUnit>, ByteUnit>
        + PositionResolution<AbsolutePosition<ByteUnit>, GraphemeUnit>
        + PositionResolution<AbsolutePosition<CharUnit>, GraphemeUnit>
        + PositionResolution<AbsolutePosition<GraphemeUnit>, Utf16Unit>
        + EditText<GraphemeUnit>,
{
    let at = GraphemeUnit::position;
    assert_eq!(rope.size_in().raw, 4);
    assert_eq!(rope.read_position(at(1)).as_ref(), "e\u{301}");
    assert_eq!(rope.read_position(at(2)).as_ref(), "🇹🇷");
    assert_eq!(
        rope.try_read_position(at(4)),
        Err(PositionError::OutOfBounds)
    );
    let flag: AbsolutePosition<ByteUnit> = rope.resolve_position(at(2));
    assert_eq!(flag, ByteUnit::position(4));
    assert_eq!(
        rope.try_resolve_position(ByteUnit::position(2)),
        Err(PositionError::InvalidSplit)
    );
    assert_eq!(
        rope.try_resolve_position(CharUnit::position(2)),
        Err(PositionError::InvalidSplit)
    );
    let after_flag: AbsolutePosition<Utf16Unit> = rope.resolve_position(at(3));
    assert_eq!(after_flag.raw, 7);
    assert_eq!(
        rope.read_span(Extent::new(at(3), GraphemeUnit::offset(-2))),
        "e\u{301}🇹🇷"
    );

    let overlapping = [at(0), at(1)];
    let overlapping = PositionSliceBatch::new(&overlapping);
    let batch = TextEditBatch::new(&overlapping, GraphemeUnit::offset(2), "");
    assert_eq!(
        rope.try_apply_batch(batch),
        Err(BatchTextEditError::OverlappingEdits)
    );

    let no_op = [at(4), at(0)];
    let no_op = PositionSliceBatch::new(&no_op);
    let deleted = rope.apply_batch(TextEditBatch::new(&no_op, GraphemeUnit::offset(0), ""));
    assert_eq!(
        deleted.iter().map(AsRef::as_ref).collect::<Vec<_>>(),
        ["", ""]
    );

    let mut transaction = TextTransactionBuilder::new();
    transaction.push(TextEdit::replace(at(3), GraphemeUnit::offset(-1), "👩🏽‍🔬"));
    transaction.push(TextEdit::insert(at(1), "\u{302}"));
    transaction.push(TextEdit::insert(at(1), "!"));
    let transaction = transaction.build().unwrap();
    let removed = rope.apply_transaction(&transaction);
    assert_eq!(
        removed.iter().map(AsRef::as_ref).collect::<Vec<_>>(),
        ["🇹🇷", "", ""]
    );
    // The first insertion joins A. Both insertions still use the original position.
    assert_eq!(
        rope.read_span(BoundsSpan::new(at(0), at(5))),
        "A\u{302}!e\u{301}👩🏽‍🔬Z"
    );
}

#[test]
fn all_rope_families_accept_grapheme_coordinates() {
    let text = "Ae\u{301}🇹🇷Z";
    exercise_rope(AdaptiveSumTreeRope1D::from_text(text));
    exercise_rope(AnchoredAdaptiveSumTreeRope1D::from_text(text));
    exercise_rope(RopeBst1D::from_text(text));
    exercise_rope(FixedSumTreeRope1D::with_chunk_size(text, ByteUnit::size(4)));
    exercise_rope(AnchoredFixedSumTreeRope1D::with_chunk_size(
        text,
        ByteUnit::size(4),
    ));
    exercise_rope(RopeFenwick1D::with_chunk_size(text, ByteUnit::size(4)));
    exercise_rope(AnchoredRopeFenwick1D::with_chunk_size(
        text,
        ByteUnit::size(4),
    ));
}

#[test]
fn snapshots_retain_original_clusters_and_anchors_stay_live() {
    let mut rope = SnapshotRopeFenwick1D::from_text("AB");
    let before = rope.snapshot();
    EditText::<GraphemeUnit>::try_insert(&mut rope, GraphemeUnit::position(1), "\u{301}").unwrap();
    assert_eq!(
        before.read_position(GraphemeUnit::position(0)).as_ref(),
        "A"
    );
    assert_eq!(
        rope.snapshot()
            .read_position(GraphemeUnit::position(0))
            .as_ref(),
        "A\u{301}"
    );

    let mut fixed = SnapshotFixedSumTreeRope2D::from_text("Ae\u{301}Z");
    let captured = fixed.snapshot();
    let positions = [GraphemeUnit::position(2), GraphemeUnit::position(0)];
    let positions = PositionSliceBatch::new(&positions);
    let removed = fixed.apply_batch(TextEditBatch::new(
        &positions,
        GraphemeUnit::offset(1),
        "👩‍🔬",
    ));
    assert_eq!(
        removed.iter().map(AsRef::as_ref).collect::<Vec<_>>(),
        ["Z", "A"]
    );
    assert_eq!(
        captured.read_position(GraphemeUnit::position(0)).as_str(),
        "A"
    );
    assert_eq!(
        fixed
            .snapshot()
            .read_position(GraphemeUnit::position(2))
            .as_str(),
        "👩‍🔬"
    );

    let mut rope = RopeBst1D::from_text("AB");
    let anchor = CreateAnchor::create_anchor(
        &mut rope,
        GraphemeUnit::position(1),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Collapse,
    );
    EditText::<GraphemeUnit>::try_insert(&mut rope, GraphemeUnit::position(1), "\u{301}").unwrap();
    assert_eq!(
        PositionResolution::<_, GraphemeUnit>::try_resolve_position(&rope, anchor),
        Err(PositionError::InvalidSplit),
    );
    assert_eq!(
        PositionResolution::<_, ByteUnit>::resolve_position(&rope, anchor).raw,
        1
    );
}

#[test]
fn grapheme_cursor_and_points_resolve_using_document_boundaries() {
    let text = "abc\r\n👩🏽‍🔬e\u{301}\n";
    let mut rope = RopeFenwick2D::with_chunk_size(text, ByteUnit::size(4));
    let at = GraphemeUnit::position;
    assert_eq!(rope.line_at(at(3)), Row::new(0));
    assert_eq!(rope.line_at(at(4)), Row::new(1));
    assert_eq!(
        rope.try_resolve_position(Point::new(Row::new(0), GraphemeUnit::size(4))),
        Err::<AbsolutePosition<GraphemeUnit>, _>(PositionError::InvalidSplit)
    );
    assert_eq!(
        rope.read_span(Point::new(Row::new(1), GraphemeUnit::size(1))),
        "👩🏽‍🔬"
    );

    let mut cursor = rope.cursor_at(at(3)).unwrap();
    let mut out = String::new();
    cursor.try_read_to(at(5), &mut out).unwrap();
    assert_eq!(out, "\r\n👩🏽‍🔬");
    let mut cursor = rope.cursor_mut_at(at(4)).unwrap();
    cursor.seek(at(6)).unwrap();
    assert_eq!(cursor.byte_position().raw as usize, text.len() - 1);
}

#[test]
fn flat_unit_helpers_validate_cluster_boundaries() {
    let text = "e\u{301}👩🏽‍🔬";
    assert_eq!(GraphemeUnit::try_measure_str(text), Some(2));
    assert_eq!(
        GraphemeUnit::try_byte_position_in(text, 2),
        Some(text.len() as u32)
    );
    assert_eq!(GraphemeUnit::try_byte_position_in(text, 3), None);
    assert_eq!(GraphemeUnit::try_new_at_byte_position_in(text, 1), None);
    assert_eq!(
        GraphemeUnit::try_new_at_native_position_in(text, 1)
            .unwrap()
            .as_ref(),
        "👩🏽‍🔬"
    );
}
