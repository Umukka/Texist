use super::*;
use crate::model::{
    PositionSliceBatch, TextEdit, TextEditBatch, TextOffset,
    unit::{CharUnit, Utf16Unit},
};

#[test]
fn offset_batches_use_snapshot_positions_and_reject_underflow_before_editing() {
    let mut rope = AdaptiveSumTreeRope2D::from_text("a🙂bc");
    let at = AbsolutePosition::<CharUnit>::new;
    let offset = TextOffset::new(-1);
    let invalid = [at(4), at(0)];
    let invalid = PositionSliceBatch::new(&invalid);
    assert_eq!(
        rope.try_apply_batch(TextEditBatch::new(&invalid, offset, "!")),
        Err(BatchTextEditError::Edit(ReplaceTextError::OutOfBounds))
    );
    assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(4))), "a🙂bc");

    let positions = [at(4), at(2)];
    let positions = PositionSliceBatch::new(&positions);
    rope.try_apply_batch(TextEditBatch::new(&positions, offset, "!"))
        .unwrap();
    assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(4))), "a!b!");
    assert_eq!(
        rope.try_apply_edit(TextEdit::new(at(u32::MAX), TextOffset::new(1), "!")),
        Err(ReplaceTextError::OutOfBounds)
    );
}

#[test]
fn standalone_rope_edits_and_reads_across_utf8_chunks() {
    let mut text = "a🙂é\n".repeat(1500);
    let mut rope = AdaptiveSumTreeRope2D::from_text(text.clone());
    assert!(rope.chunk_count() > 1);
    let utf16 = AbsolutePosition::<Utf16Unit>::new;
    assert_eq!(rope.try_insert(utf16(2), "z"), Err(EditError::InvalidSplit));
    assert_eq!(rope.read_position(utf16(2)).to_raw(), 0xde42);
    assert_eq!(rope.read_span(Row::new(1000)), "a🙂é");

    let byte = AbsolutePosition::<ByteUnit>::new;
    rope.replace_or_panic(BoundsSpan::new(byte(10_000), byte(88)), "λ\n");
    text.replace_range(88..10_000, "λ\n");
    assert_eq!(
        rope.read_span(BoundsSpan::new(byte(0), byte(text.len() as u32))),
        text
    );
    rope.index.visit(0..rope.chunk_count(), |_, chunk| {
        assert!(chunk.as_ref().len() <= MAX_LEAF_WEIGHT);
    });
}

/// Construct a byte position at a known String boundary.
fn pos(raw: usize) -> AbsolutePosition<ByteUnit> {
    AbsolutePosition::new(raw as u32)
}

/// Construct byte bounds, preserving reversed-input test cases.
fn span(start: usize, end: usize) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
    BoundsSpan::new(pos(start), pos(end))
}

#[test]
fn sum_tree_rope_updates_each_coordinate_after_edits() {
    let mut expected = "a🙂é\n".repeat(1500);
    let mut rope = AdaptiveSumTreeRope2D::from_text(expected.clone());
    let large = "x\n".repeat(2250);
    for (start, end, replacement) in [(0, 1, "z"), (1, 5, "ab"), (0, 0, &large), (0, 4500, "")] {
        rope.replace_or_panic(span(start, end), replacement);
        expected.replace_range(start..end, replacement);
        assert_eq!(rope.read_span(span(0, expected.len())), expected);
        assert_eq!(
            rope.size_in::<CharUnit>(),
            TextSize::new(expected.chars().count() as u32)
        );
        assert_eq!(
            rope.size_in::<Utf16Unit>(),
            TextSize::new(expected.encode_utf16().count() as u32)
        );
        assert_eq!(
            rope.read_span(Row::new(800)),
            expected.split('\n').nth(800).unwrap()
        );
        assert_eq!(
            rope.read_position(AbsolutePosition::<Utf16Unit>::new(6500))
                .to_raw(),
            expected.encode_utf16().nth(6500).unwrap()
        );
    }
    let all = span(0, expected.len());
    rope.delete_or_panic(all);
    assert_eq!(rope.chunk_count(), 1);
    assert_eq!(rope.try_line_start(Row::new(0)), Ok(pos(0)));
    assert_eq!(rope.read_span(Row::new(0)), "");
}
