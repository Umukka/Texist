use texist::model::anchor::AnchorDeleteBehaviour;
use texist::model::anchor::{AnchorAffinity, CreateAnchor};
use texist::{
    backends::{
        AnchorFenwick, AnchorFenwick1D, AnchorFenwick2D, StructuralAnchorBst1D,
        StructuralAnchorBst2D, StructuralSegment2D,
    },
    model::{
        AbsolutePosition, BatchStructuralOffsetEditError, BoundsSpan, Point, PositionError,
        PositionSliceBatch, Row, StructuralEdit, StructuralOffsetEditError, TextEdit,
        TextEditBatch, TextEditContentError, TextLineCount, TextLineIndex,
        anchor::{PositionResolution, SpanResolution, StructuralEditModel},
        unit::ByteUnit,
    },
};

fn bytes(start: u32, end: u32) -> BoundsSpan<texist::model::AbsolutePosition<ByteUnit>> {
    BoundsSpan::new(ByteUnit::position(start), ByteUnit::position(end))
}

fn check_lines(index: &AnchorFenwick2D, text: &str) {
    assert_eq!(index.size(), ByteUnit::size(text.len() as u32));
    let mut start = 0;
    for (i, line) in text.split('\n').enumerate() {
        let row = Row::new(i as u32);
        let end = start + line.len() as u32;
        assert_eq!(index.resolve_span(row), bytes(start, end));
        assert_eq!(
            index.resolve_position(row.start()),
            ByteUnit::position(start)
        );
        assert_eq!(index.resolve_position(row.end()), ByteUnit::position(end));
        for byte in start..=end {
            assert_eq!(index.line_at(ByteUnit::position(byte)), row);
            assert_eq!(
                index.resolve_position(Point::new(row, ByteUnit::size(byte - start))),
                ByteUnit::position(byte)
            );
        }
        assert_eq!(
            index.try_resolve_position(Point::new(row, ByteUnit::size(end - start + 1))),
            Err(PositionError::OutOfBounds)
        );
        start = end + 1;
    }
    let rows = text.split('\n').count() as u32;
    assert_eq!(index.line_count(), rows);
    assert_eq!(
        index.try_resolve_span(Row::new(rows)),
        Err(PositionError::OutOfBounds)
    );
}

#[test]
fn line_index_follows_edits_across_seams_and_empty_chunks() {
    let empty = AnchorFenwick1D::with_size(ByteUnit::size(0), ByteUnit::size(1));
    assert_eq!(empty.chunk_count(), 1);

    for chunk_size in [1, 2, 3, 5, 32] {
        let mut text = String::from("a\nβ\r\n\nxyz\n");
        let mut index = AnchorFenwick2D::from_text(&text, ByteUnit::size(chunk_size));
        let chunk_count = index.chunk_count();
        check_lines(&index, &text);

        for (start, end, inserted) in [(1, 1, "\n"), (2, 8, "λ\n"), (0, 2, ""), (0, 7, "")] {
            index
                .try_apply_structural_edit(
                    TextEdit::replace(
                        ByteUnit::position(start),
                        ByteUnit::offset((end - start) as i32),
                        inserted,
                    )
                    .structural_edit(),
                )
                .unwrap();
            text.replace_range(start as usize..end as usize, inserted);
            check_lines(&index, &text);
            assert_eq!(index.chunk_count(), chunk_count);
        }
        index.apply_structural_edit(
            TextEdit::<_, ByteUnit>::insert(Row::new(0).start(), "\nend").structural_edit(),
        );
        check_lines(&index, "\nend");
    }
}

#[test]
fn line_batches_use_snapshot_coordinates_and_preserve_state_on_rejection() {
    let mut index = AnchorFenwick2D::from_text("a\nb\nc\n", ByteUnit::size(2));
    let positions = [ByteUnit::position(4), ByteUnit::position(2)];
    let positions = PositionSliceBatch::new(&positions);
    index
        .try_apply_structural_batch(
            TextEditBatch::new(&positions, ByteUnit::offset(2), "x\n")
                .try_structural_edit()
                .unwrap(),
        )
        .unwrap();
    let duplicates = [ByteUnit::position(2); 2];
    let duplicates = PositionSliceBatch::new(&duplicates);
    let batch = TextEditBatch::new(&duplicates, ByteUnit::offset(0), "x\n");
    // SAFETY: Both snapshot ranges are empty and at the same position.
    unsafe { index.try_apply_structural_batch_unchecked(batch.try_structural_edit().unwrap()) }
        .unwrap();
    let expected = "a\nx\nx\nx\nx\n";
    check_lines(&index, expected);

    let overlap = [ByteUnit::position(1), ByteUnit::position(2)];
    let overlap = PositionSliceBatch::new(&overlap);
    assert_eq!(
        index.try_apply_structural_batch(
            TextEditBatch::new(&overlap, ByteUnit::offset(2), "x\n")
                .try_structural_edit()
                .unwrap(),
        ),
        Err(BatchStructuralOffsetEditError::OverlappingEdits)
    );
    assert_eq!(
        index.try_apply_structural_edit(StructuralEdit::insert(
            ByteUnit::position(0),
            ByteUnit::size(u32::MAX),
            Box::new([]),
        )),
        Err(StructuralOffsetEditError::SizeOverflow)
    );
    check_lines(&index, expected);
}

#[test]
fn line_edits_keep_anchor_cleanup_across_chunks() {
    let mut index = AnchorFenwick2D::from_text("ab\ncd\nef\n", ByteUnit::size(3));
    let endpoints = BoundsSpan::new(
        index.create_anchor(
            ByteUnit::position(1),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        index.create_anchor(
            ByteUnit::position(8),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    index.delete(ByteUnit::position(0), ByteUnit::offset(3));
    assert_eq!(
        index.try_resolve_span(endpoints),
        Err(PositionError::InvalidHandle)
    );
    check_lines(&index, "cd\nef\n");
}

#[test]
fn line_metadata_is_validated_by_2d_models_and_ignored_by_1d_models() {
    let text = "🙂\n";
    let edit = TextEdit::replace(ByteUnit::position(0), ByteUnit::offset(1), text);
    let metadata = edit.structural_edit();
    assert_eq!(&*metadata.new_lines, &[4]);
    assert_eq!(
        TextEdit::try_from_structural_edit(metadata, "🙂x"),
        Err(TextEditContentError::LineBreakMismatch)
    );

    let bad_metadata =
        StructuralEdit::insert(ByteUnit::position(0), ByteUnit::size(2), Box::new([1, 1]));
    let chunk_size = ByteUnit::size(1);
    let mut capl_1d = AnchorFenwick1D::with_size(ByteUnit::size(1), chunk_size);
    let mut bst_1d = StructuralAnchorBst1D::with_size(ByteUnit::size(1));
    capl_1d
        .try_apply_structural_edit(bad_metadata.clone())
        .unwrap();
    bst_1d
        .try_apply_structural_edit(bad_metadata.clone())
        .unwrap();
    assert_eq!(capl_1d.size(), ByteUnit::size(3));
    assert_eq!(bst_1d.size(), ByteUnit::size(3));

    let mut capl_2d = AnchorFenwick2D::from_text("a", chunk_size);
    let mut bst_2d = StructuralAnchorBst2D::with_root(StructuralSegment2D::from("a"));
    fn apply(
        model: &mut impl StructuralEditModel<AbsolutePosition<ByteUnit>, ByteUnit>,
        edit: StructuralEdit<AbsolutePosition<ByteUnit>, ByteUnit>,
    ) -> Result<(), StructuralOffsetEditError> {
        model.try_apply_structural_edit(edit)
    }
    let expected = Err(StructuralOffsetEditError::InvalidLineBreakOffsets);
    assert_eq!(apply(&mut capl_2d, bad_metadata.clone()), expected);
    assert_eq!(apply(&mut bst_2d, bad_metadata), expected);
    assert_eq!(capl_2d.size(), ByteUnit::size(1));
    assert_eq!(bst_2d.size(), ByteUnit::size(1));
    apply(&mut capl_2d, edit.structural_edit()).unwrap();
    apply(&mut bst_2d, edit.structural_edit()).unwrap();
    check_lines(&capl_2d, text);
    assert_eq!(
        bst_2d.resolve_position(Row::new(1).start()),
        ByteUnit::position(5)
    );

    let positions = [ByteUnit::position(5), ByteUnit::position(0)];
    let positions = PositionSliceBatch::new(&positions);
    let batch = TextEditBatch::new(&positions, ByteUnit::offset(0), "\n");
    let metadata = batch.try_structural_edit().unwrap();
    capl_2d
        .try_apply_structural_batch(metadata.clone())
        .unwrap();
    bst_2d.try_apply_structural_batch(metadata).unwrap();
    check_lines(&capl_2d, "\n🙂\n\n");
    assert_eq!(
        bst_2d.resolve_position(Row::new(3).start()),
        ByteUnit::position(7)
    );
}

#[test]
fn custom_text_chunks_share_anchor_and_edit_storage() {
    use std::ops::Range;
    use texist::{
        backends::{AnchorFenwickChunk, AnchorFenwickEditError},
        fenwick::FenwickChunk,
        model::anchor::AnchorAffinity,
    };

    struct TextChunk(String);

    impl FenwickChunk for TextChunk {
        type Summary = [u32; 2];

        fn summary(&self) -> Self::Summary {
            [
                self.0.len().try_into().unwrap(),
                self.0.bytes().filter(|&byte| byte == b'\n').count() as u32,
            ]
        }
    }

    impl AnchorFenwickChunk for TextChunk {
        fn byte_count(counts: &Self::Summary) -> u32 {
            counts[0]
        }

        fn is_split(&self, offset: u32) -> bool {
            self.0.is_char_boundary(offset as usize)
        }

        fn replace_bytes(&mut self, range: Range<u32>, replacement: Option<&Self>) {
            let text = replacement.map_or("", |chunk| chunk.0.as_str());
            self.0
                .replace_range(range.start as usize..range.end as usize, text);
        }
    }

    let mut rope = AnchorFenwick::from_chunks(["a🙂", "β\n", "tail"].map(|s| TextChunk(s.into())));
    let caret = rope
        .try_create_anchor(
            ByteUnit::position(8),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    assert_eq!(
        rope.try_replace_chunk_content(bytes(2, 7), &TextChunk("中".into())),
        Err(AnchorFenwickEditError::InvalidSplit),
    );
    assert_eq!(
        rope.try_resolve_anchor(caret).unwrap(),
        ByteUnit::position(8)
    );

    rope.try_replace_chunk_content(bytes(1, 7), &TextChunk("中".into()))
        .unwrap();
    let text: String = rope.chunks().map(|chunk| chunk.0.as_str()).collect();
    assert_eq!(text, "a中\ntail");
    assert_eq!(rope.size(), ByteUnit::size(text.len() as u32));
    assert_eq!(
        rope.try_resolve_anchor(caret).unwrap(),
        ByteUnit::position(5)
    );
    let (chunk, prefix) = rope.locate_by(0, true, |counts| counts[1]);
    assert_eq!((chunk, prefix), (2, 0));
    assert_eq!(rope.chunk(chunk).unwrap()[0].0, "\n");
    assert_eq!(rope.chunk_prefix(2), [5, 1]);
    assert_eq!(rope.chunk_count(), 3);
}
