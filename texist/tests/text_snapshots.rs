use texist::{
    backends::{
        SnapshotAdaptiveSumTreeRope1D, SnapshotAdaptiveSumTreeRope2D,
        SnapshotAnchoredAdaptiveSumTreeRope1D, SnapshotAnchoredAdaptiveSumTreeRope2D,
        SnapshotAnchoredFixedSumTreeRope1D, SnapshotAnchoredFixedSumTreeRope2D,
        SnapshotAnchoredRopeFenwick1D, SnapshotAnchoredRopeFenwick2D, SnapshotFixedSumTreeRope1D,
        SnapshotFixedSumTreeRope2D, SnapshotRopeBst1D, SnapshotRopeBst2D, SnapshotRopeFenwick1D,
        SnapshotRopeFenwick2D, TextSnapshot,
    },
    model::{
        BoundsSpan, EditText, PositionResolution, PositionSliceBatch, ReadTextSpan,
        ReplaceTextError, TextEdit, TextEditBatch, TextTransactionBuilder, WriteText,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor, DestroyAnchor},
        unit::{ByteUnit, CharUnit, Utf16Unit},
    },
};

fn assert_snapshot(snapshot: &TextSnapshot, expected: &str) {
    let mut bytes = Vec::new();
    snapshot.try_write_to(&mut bytes).unwrap();
    assert_eq!(bytes, expected.as_bytes());
}

#[test]
fn all_wrappers_preserve_old_text_across_edits_batches_and_transactions() {
    let original = format!("a🙂b{}z\n", "x".repeat(9000));
    let p = ByteUnit::position;
    let o = ByteUnit::offset;

    macro_rules! check {
        ($($wrapper:ty),+ $(,)?) => {$({
            let mut rope = <$wrapper>::from_text(original.as_str());
            let before = rope.snapshot();
            let removed = rope.apply_edit(TextEdit::replace(
                CharUnit::position(2), CharUnit::offset(-1), "é",
            ));
            assert_eq!(&*removed, "🙂");
            let positions = [p(4093), p(8190)];
            rope.apply_batch(TextEditBatch::new(&PositionSliceBatch::new(&positions), o(6), "λ"));
            let middle = rope.snapshot();

            let mut transaction = TextTransactionBuilder::new();
            transaction.push(TextEdit::replace(Utf16Unit::position(1), Utf16Unit::offset(1), "🙂"));
            transaction.push(TextEdit::insert(Utf16Unit::position(0), ">"));
            rope.apply_transaction(&transaction.build().unwrap());
            let after = rope.snapshot();

            assert_snapshot(&before, &original);
            let mid_expected = format!("aéb{}λ{}λ{}z\n", "x".repeat(4089), "x".repeat(4091), "x".repeat(808));
            assert_snapshot(&middle, &mid_expected);
            let expected = mid_expected.replacen("aé", ">a🙂", 1);
            assert_snapshot(&after, &expected);
            assert_eq!(
                rope.read_span(BoundsSpan::new(p(0), p(expected.len() as u32))),
                expected,
            );
            assert_eq!(
                rope.try_apply_edit(TextEdit::replace(p(4), o(0), "!")),
                Err(ReplaceTextError::InvalidSplit),
            );
            assert_snapshot(&rope.snapshot(), &expected);
        })+}
    }

    check!(
        SnapshotAdaptiveSumTreeRope1D,
        SnapshotAdaptiveSumTreeRope2D,
        SnapshotAnchoredAdaptiveSumTreeRope1D,
        SnapshotAnchoredAdaptiveSumTreeRope2D,
        SnapshotAnchoredFixedSumTreeRope1D,
        SnapshotAnchoredFixedSumTreeRope2D,
        SnapshotAnchoredRopeFenwick1D,
        SnapshotAnchoredRopeFenwick2D,
        SnapshotFixedSumTreeRope1D,
        SnapshotFixedSumTreeRope2D,
        SnapshotRopeBst1D,
        SnapshotRopeBst2D,
        SnapshotRopeFenwick1D,
        SnapshotRopeFenwick2D,
    );
}

#[test]
fn combined_wrappers_update_live_anchors_while_snapshots_keep_only_text() {
    macro_rules! check {
        ($($wrapper:ty),+ $(,)?) => {$({
            let mut rope = <$wrapper>::from_text("ab🙂c");
            let before = rope.snapshot();
            let anchor = rope.create_anchor(
                ByteUnit::position(2), AnchorAffinity::After, AnchorDeleteBehaviour::Collapse,
            );
            rope.apply_edit(TextEdit::replace(anchor.clone(), ByteUnit::offset(4), "z"));
            assert_eq!(rope.resolve_position(anchor.clone()), ByteUnit::position(3));
            rope.destroy_anchor(anchor);
            assert_snapshot(&before, "ab🙂c");
            let after = rope.snapshot();
            drop(rope.into_rope());
            assert_snapshot(&after, "abzc");
        })+}
    }

    check!(
        SnapshotAnchoredAdaptiveSumTreeRope2D,
        SnapshotAnchoredFixedSumTreeRope2D,
        SnapshotAnchoredRopeFenwick2D,
        SnapshotRopeBst2D,
    );
}
