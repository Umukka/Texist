use texist::model::anchor::AnchorDeleteBehaviour;
use texist::model::anchor::CreateAnchor;
use texist::{
    backends::{
        AnchoredFixedSumTreeRope1D, FixedSumTreeAnchor1D, FixedSumTreeAnchor2D, FixedSumTreeRope2D,
    },
    model::{
        BoundsSpan, EditText, LineStart, PositionSliceBatch, ReadTextSpan, Row, StructuralEdit,
        StructuralEditBatch, TextEdit, TextEditBatch, TextLineCount,
        anchor::{AnchorAffinity, PositionResolution, SpanResolution, StructuralEditModel},
        unit::{ByteUnit, CharUnit, Utf16Unit},
    },
};

#[test]
fn fixed_rope_splits_leaf_payloads_and_preserves_unicode_coordinates() {
    let mut rope = FixedSumTreeRope2D::with_chunk_size("a\nβ🙂\nz", ByteUnit::size(4));
    let slots = rope.chunk_count();
    let inserted = "🙂\né".repeat(1200);
    rope.apply_edit(TextEdit::<_, ByteUnit>::insert(
        ByteUnit::position(1),
        &inserted,
    ));
    assert_eq!(rope.chunk_count(), slots);
    assert!(rope.chunks().count() > slots);
    assert!(rope.chunks().all(|chunk| chunk.as_ref().len() <= 4096));
    assert_eq!(rope.line_count(), 1203);
    assert_eq!(rope.read_span(Row::new(1202)), "z");
    assert_eq!(
        PositionResolution::<LineStart, Utf16Unit>::resolve_position(&rope, Row::new(1).start()),
        Utf16Unit::position(4)
    );

    let mut expected = format!("a{inserted}\nβ🙂\nz");
    let expected_starts: Vec<u32> = std::iter::once(0)
        .chain(
            expected
                .encode_utf16()
                .enumerate()
                .filter_map(|(i, unit)| (unit == u16::from(b'\n')).then_some(i as u32 + 1)),
        )
        .collect();
    for rows in [0..rope.line_count(), 503..527, 1202..1203] {
        let mut actual = Vec::new();
        rope.visit_row_starts::<Utf16Unit>(rows.clone(), |at| actual.push(at.raw));
        assert_eq!(
            actual,
            expected_starts[rows.start as usize..rows.end as usize]
        );
    }
    let start = expected.floor_char_boundary(3000);
    let end = expected.len() - 1;
    assert_eq!(
        &*rope.apply_edit(TextEdit::replace(
            ByteUnit::position(start as u32),
            ByteUnit::offset((end - start) as i32),
            "猫\n",
        )),
        &expected[start..end],
    );
    expected.replace_range(start..end, "猫\n");
    assert_eq!(
        rope.chunks().map(AsRef::as_ref).collect::<String>(),
        expected
    );
}

#[test]
fn fixed_structural_indexes_keep_affinity_and_apply_line_metadata() {
    let mut byte_index = FixedSumTreeAnchor1D::with_size(ByteUnit::size(8), ByteUnit::size(4));
    let seam = ByteUnit::position(4);
    let left = byte_index
        .try_create_anchor(seam, AnchorAffinity::Before, AnchorDeleteBehaviour::Destroy)
        .unwrap();
    let right = byte_index
        .try_create_anchor(seam, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy)
        .unwrap();
    let positions = [seam, ByteUnit::position(1)];
    byte_index
        .try_apply_structural_batch(StructuralEditBatch::new(
            &PositionSliceBatch::new(&positions),
            ByteUnit::offset(0),
            ByteUnit::size(2),
            Box::new([]),
        ))
        .unwrap();
    assert_eq!(byte_index.resolve_position(left), ByteUnit::position(6));
    assert_eq!(byte_index.resolve_position(right), ByteUnit::position(8));
    assert_eq!(byte_index.chunk_count(), 2);

    let mut line_index = FixedSumTreeAnchor2D::from_text("abcd\nef", ByteUnit::size(2));
    let slots = line_index.chunk_count();
    line_index
        .try_apply_structural_edit(StructuralEdit::new(
            ByteUnit::position(1),
            ByteUnit::offset(4),
            ByteUnit::size(3),
            Box::new([0, 2]),
        ))
        .unwrap();
    assert_eq!(line_index.chunk_count(), slots);
    assert_eq!(line_index.line_count(), 3);
    assert_eq!(
        line_index.resolve_position(Row::new(2).start()),
        ByteUnit::position(4)
    );
    assert_eq!(
        line_index.resolve_position(Row::new(2).end()),
        ByteUnit::position(6)
    );
}

#[test]
fn fixed_anchored_rope_handles_survive_splits_and_follow_deletions() {
    let mut rope = AnchoredFixedSumTreeRope1D::with_chunk_size("abcdwxyz", ByteUnit::size(4));
    let slots = rope.chunk_count();
    let seam = ByteUnit::position(4);
    let left = rope
        .try_create_anchor(seam, AnchorAffinity::Before, AnchorDeleteBehaviour::Destroy)
        .unwrap();
    let right = rope
        .try_create_anchor(seam, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy)
        .unwrap();
    let endpoints = BoundsSpan::new(
        rope.create_anchor(
            ByteUnit::position(3),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(
            ByteUnit::position(7),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );

    let inserted = "🙂".repeat(1400);
    rope.apply_edit(TextEdit::<_, ByteUnit>::insert(seam, &inserted));
    assert_eq!(rope.chunk_count(), slots);
    assert!(rope.chunk(1).unwrap().len() > 1);
    assert_eq!(rope.try_resolve_anchor(left).unwrap(), seam);
    assert_eq!(
        PositionResolution::<_, CharUnit>::resolve_position(&rope, right),
        CharUnit::position(1404),
    );

    let positions = [ByteUnit::position(2), ByteUnit::position(0)];
    let removed = rope.apply_batch(TextEditBatch::new(
        &PositionSliceBatch::new(&positions),
        ByteUnit::offset(2),
        "X",
    ));
    assert_eq!(removed, ["cd".into(), "ab".into()]);
    assert!(SpanResolution::<_, ByteUnit>::try_resolve_span(&rope, endpoints).is_err());
    assert_eq!(
        rope.try_resolve_anchor(left),
        Err(texist::backends::AnchorFenwickEditError::InvalidHandle)
    );
    assert_eq!(
        rope.try_resolve_anchor(right).unwrap(),
        ByteUnit::position(2 + inserted.len() as u32)
    );
}
