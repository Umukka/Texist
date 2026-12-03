use texist::model::anchor::AnchorDeleteBehaviour;
use texist::model::anchor::CreateAnchor;
use texist::{
    backends::{
        AnchorFenwickEditError, AnchoredRopeFenwick1D, AnchoredRopeFenwick2D, RopeFenwickChunk,
    },
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, LoadFromReader, Point,
        PositionSliceBatch, ReadTextPosition, ReadTextSpan, ReplaceTextError, Row, TextEdit,
        TextEditBatch, TextLineCount, TextLineIndex, VisitTextLines, WriteText,
        anchor::{AnchorAffinity, CoincidentAnchorAccess, PositionResolution, SpanResolution},
        unit::{ByteUnit, CharUnit, Utf16Unit},
    },
};

#[test]
fn text_chunks_keep_anchors_at_unicode_seams() {
    let mut rope = AnchoredRopeFenwick1D::from_chunks(
        ["A🙂", "", "éZ"].map(|text| RopeFenwickChunk::from(text.to_owned())),
    );
    let before = rope
        .try_create_anchor(
            ByteUnit::position(5),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let after = rope
        .try_create_anchor(
            ByteUnit::position(5),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();

    assert_eq!(
        rope.try_create_anchor(
            ByteUnit::position(2),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy
        ),
        Err(AnchorFenwickEditError::InvalidSplit)
    );
    let origin = rope
        .try_create_anchor(
            ByteUnit::position(0),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let group = rope.coincident_anchors_of(origin);
    assert!(
        rope.try_create_anchor(
            ByteUnit::position(2),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy
        )
        .is_err()
    );
    assert_eq!(rope.coincident_anchors(group).collect::<Vec<_>>(), [origin]);

    rope.try_apply_edit(TextEdit::<_, CharUnit>::insert(after, "β"))
        .unwrap();
    let left: AbsolutePosition<CharUnit> = rope.resolve_position(before);
    let right: AbsolutePosition<CharUnit> = rope.resolve_position(after);
    let right_utf16: AbsolutePosition<Utf16Unit> = rope.resolve_position(after);
    assert_eq!((left.raw, right.raw, right_utf16.raw), (2, 3, 4));
    assert_eq!(rope.size_in::<ByteUnit>().raw, 10);
    assert_eq!(rope.size_in::<Utf16Unit>().raw, 6);
    assert!(rope.try_read_position(Utf16Unit::position(2)).is_ok());
    assert_eq!(
        rope.try_apply_edit(TextEdit::<_, Utf16Unit>::insert(
            Utf16Unit::position(2),
            "oops"
        )),
        Err(ReplaceTextError::InvalidSplit)
    );
    assert_eq!(
        rope.read_span(BoundsSpan::new(
            CharUnit::position(5),
            CharUnit::position(0)
        )),
        "A🙂βéZ"
    );
    assert_eq!(rope.chunk_count(), 3);
}

#[test]
fn snapshot_batches_return_removed_text_in_input_order() {
    let mut rope = AnchoredRopeFenwick2D::with_chunk_size("abc\ndef\nghi\n", ByteUnit::size(4));
    let positions = [CharUnit::position(8), CharUnit::position(0)];
    let batch = PositionSliceBatch::new(&positions);
    let removed = rope
        .try_apply_batch(TextEditBatch::new(&batch, CharUnit::offset(2), "é\n"))
        .unwrap();
    assert_eq!(removed, ["gh".into(), "ab".into()]);
    assert_eq!(rope.line_count(), 6);
    assert_eq!(rope.read_span(Row::new(0)), "é");
    assert_eq!(rope.read_span(Row::new(4)), "i");
    assert_eq!(rope.read_span(Row::new(5)), "");
    let at: AbsolutePosition<CharUnit> =
        rope.resolve_position(Point::new(Row::new(2), CharUnit::size(3)));
    assert_eq!(at, CharUnit::position(7));
    assert_eq!(rope.line_at(at), Row::new(2));

    let overlap = [CharUnit::position(0), CharUnit::position(1)];
    let batch = PositionSliceBatch::new(&overlap);
    assert_eq!(
        rope.try_apply_batch(TextEditBatch::new(&batch, CharUnit::offset(2), "x")),
        Err(BatchTextEditError::OverlappingEdits),
    );
    let mut out = Vec::new();
    rope.try_write_to(&mut out).unwrap();
    assert_eq!(out, "é\nc\ndef\né\ni\n".as_bytes());
}

#[test]
fn cross_chunk_replacement_updates_lines_and_anchors() {
    let mut rope = AnchoredRopeFenwick2D::from_chunks(
        ["a\n", "🙂\n", "b\n"].map(|text| RopeFenwickChunk::from(text.to_owned())),
    );
    let endpoints = BoundsSpan::new(
        rope.create_anchor(
            ByteUnit::position(2),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(
            ByteUnit::position(8),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    let removed = rope
        .try_apply_edit(TextEdit::replace(
            CharUnit::position(5),
            CharUnit::offset(-4),
            "é\n",
        ))
        .unwrap();
    assert_eq!(&*removed, "\n🙂\nb");
    assert!(SpanResolution::<_, ByteUnit>::try_resolve_span(&rope, endpoints).is_err());
    assert_eq!(rope.line_count(), 3);
    let mut viewport = String::from("prefix");
    let mut ranges = Vec::new();
    rope.try_read_lines_into(0..3, &mut viewport, &mut ranges)
        .unwrap();
    assert_eq!(viewport, "prefixaé\n\n");
    assert_eq!(ranges, [6..9, 10..10, 11..11]);

    let from_reader = AnchoredRopeFenwick1D::try_from_reader(viewport.as_bytes()).unwrap();
    assert_eq!(from_reader.size().raw, 11);
    assert_eq!(
        from_reader.read_span(BoundsSpan::new(
            ByteUnit::position(6),
            ByteUnit::position(11)
        )),
        "aé\n\n"
    );
}

#[test]
fn an_oversized_rope_slot_splits_and_edits_across_its_local_seams() {
    let mut rope = AnchoredRopeFenwick2D::from_text("left\nright");
    let mut reference = String::from("left\nright");
    let before = rope
        .try_create_anchor(
            ByteUnit::position(5),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let after = rope
        .try_create_anchor(
            ByteUnit::position(5),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let inserted = "🙂\né".repeat(2000);

    rope.try_apply_edit(TextEdit::<_, ByteUnit>::insert(
        ByteUnit::position(5),
        &inserted,
    ))
    .unwrap();
    reference.insert_str(5, &inserted);
    assert_eq!(rope.chunk_count(), 1);
    let parts = rope.chunk(1).unwrap();
    assert!(parts.len() > 2);
    assert!(parts.iter().all(|part| part.as_ref().len() <= 4096));
    assert_eq!(
        rope.try_resolve_anchor(before).unwrap(),
        ByteUnit::position(5)
    );
    assert_eq!(
        rope.try_resolve_anchor(after).unwrap(),
        ByteUnit::position((5 + inserted.len()) as u32),
    );

    let seam = parts[0].as_ref().len() + parts[1].as_ref().len();
    let start = reference.floor_char_boundary(seam - 10);
    let end = reference.ceil_char_boundary(seam + 10);
    let removed = rope
        .try_apply_edit(TextEdit::replace(
            ByteUnit::position(start as u32),
            ByteUnit::offset((end - start) as i32),
            "β\n",
        ))
        .unwrap();
    assert_eq!(&*removed, &reference[start..end]);
    reference.replace_range(start..end, "β\n");
    assert_eq!(
        rope.chunks().map(AsRef::as_ref).collect::<String>(),
        reference
    );
    assert_eq!(
        rope.read_span(BoundsSpan::new(
            CharUnit::position(0),
            CharUnit::position(reference.chars().count() as u32)
        )),
        reference
    );
    assert_eq!(rope.line_count(), reference.split('\n').count() as u32);
    for row in [0, 1, 600, rope.line_count() - 1] {
        assert_eq!(
            rope.read_span(Row::new(row)),
            reference.split('\n').nth(row as usize).unwrap()
        );
    }
    rope.try_apply_edit(TextEdit::delete(
        ByteUnit::position(0),
        ByteUnit::offset(reference.len() as i32),
    ))
    .unwrap();
    assert_eq!(rope.chunk(1).unwrap().len(), 1);
    assert_eq!(rope.line_count(), 1);
}

#[test]
fn anchorless_rope_splits_and_edits_unicode_across_slots() {
    use texist::backends::RopeFenwick2D;

    let mut rope = RopeFenwick2D::with_chunk_size("aa\nβ\nzz", ByteUnit::size(4));
    let slots = rope.chunk_count();
    let mut text = "aa\nβ\nzz".to_owned();
    let inserted = "🙂\né".repeat(1200);
    rope.try_apply_edit(TextEdit::<_, ByteUnit>::insert(
        ByteUnit::position(1),
        &inserted,
    ))
    .unwrap();
    text.insert_str(1, &inserted);
    assert_eq!(rope.chunk_count(), slots);
    assert!(rope.chunks().count() > slots);
    assert!(rope.chunks().all(|chunk| chunk.as_ref().len() <= 4096));
    assert_eq!(
        rope.try_apply_edit(TextEdit::<_, Utf16Unit>::insert(
            Utf16Unit::position(2),
            "x"
        )),
        Err(ReplaceTextError::InvalidSplit),
    );

    let start = text.floor_char_boundary(4000);
    let end = text.len() - 1;
    let removed = rope
        .try_apply_edit(TextEdit::replace(
            ByteUnit::position(start as u32),
            ByteUnit::offset((end - start) as i32),
            "🦀\n",
        ))
        .unwrap();
    assert_eq!(&*removed, &text[start..end]);
    text.replace_range(start..end, "🦀\n");

    let positions = [CharUnit::position(4), CharUnit::position(0)];
    let batch = PositionSliceBatch::new(&positions);
    let starts: Vec<_> = text.char_indices().map(|(byte, _)| byte).collect();
    let expected = [&text[starts[4]..starts[5]], &text[..starts[1]]];
    assert_eq!(
        rope.try_apply_batch(TextEditBatch::new(&batch, CharUnit::offset(1), "φ"))
            .unwrap(),
        expected.map(Box::<str>::from)
    );
    text.replace_range(starts[4]..starts[5], "φ");
    text.replace_range(..starts[1], "φ");
    assert_eq!(rope.chunks().map(AsRef::as_ref).collect::<String>(), text);
    assert_eq!(rope.line_count(), text.split('\n').count() as u32);
    assert_eq!(rope.read_span(Row::new(rope.line_count() - 1)), "z");
}
