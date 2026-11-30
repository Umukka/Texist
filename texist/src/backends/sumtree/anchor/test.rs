use crate::model::anchor::AnchorDeleteBehaviour;
use crate::model::unit::ByteUnit;

type BytePosition = AbsolutePosition<ByteUnit>;

use super::*;
use crate::model::SpanSliceBatch;
use crate::model::{BoundsSpan, ReadTextSpan, anchor::CreateAnchor};

#[test]
fn split_and_merge_preserve_dense_locations_in_the_reused_leaf() {
    let mut rope = AnchoredAdaptiveSumTreeRope2D::from_text("a".repeat(1536));
    let left = [2, 3, 4].map(|at| {
        rope.create_anchor(
            BytePosition::new(at),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
    });
    let right = rope.create_anchor(
        BytePosition::new(1408),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let original = left.map(|anchor| rope.anchors[anchor.0.get()]);

    rope.try_replace(
        BoundsSpan::new(BytePosition::new(768), BytePosition::new(768)),
        &"b".repeat(1536),
    )
    .unwrap();
    assert_eq!(rope.chunk_count(), 2);
    assert_eq!(rope.resolve_position(right), BytePosition::new(2944));
    assert_ne!(rope.anchors[right.0.get()].slot, original[0].slot);
    for (anchor, entry) in left.into_iter().zip(original) {
        let current = rope.anchors[anchor.0.get()];
        assert_eq!((current.slot, current.dense), (entry.slot, entry.dense));
    }

    rope.try_replace(
        BoundsSpan::new(BytePosition::new(256), BytePosition::new(2944)),
        "",
    )
    .unwrap();
    assert_eq!(rope.chunk_count(), 1);
    assert_eq!(rope.resolve_position(right), BytePosition::new(256));
    for (anchor, entry) in left.into_iter().zip(original) {
        let current = rope.anchors[anchor.0.get()];
        assert_eq!((current.slot, current.dense), (entry.slot, entry.dense));
    }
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
fn direct_locations_survive_swap_removal_and_cross_leaf_deletion() {
    let mut rope = AnchoredAdaptiveSumTreeRope2D::from_text("a".repeat(6144));
    let first = rope.create_anchor(
        pos(1),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let endpoints = BoundsSpan::new(
        rope.create_anchor(
            pos(10),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(
            pos(5200),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    let left = rope.create_anchor(
        pos(30),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let right = rope.create_anchor(
        pos(5400),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );

    rope.try_destroy_anchor(first).unwrap();
    assert_eq!(rope.anchors[left.0.get()].dense, 0);
    assert_eq!(rope.resolve_position(left), pos(30));

    rope.try_replace(span(8, 12), "").unwrap();
    assert!(
        rope.try_resolve_anchor::<ByteUnit>(endpoints.start)
            .is_err()
    );
    assert_eq!(rope.resolve_position(endpoints.end), pos(5196));
    assert_eq!(rope.resolve_position(left), pos(26));
    assert_eq!(rope.resolve_position(right), pos(5396));
}

#[test]
fn local_apl_handles_follow_splits_merges_and_snapshot_batches() {
    use crate::{backends::AnchorFenwick1D, model::TextSize};

    let mut text = "a".repeat(8192);
    let mut rope = AnchoredAdaptiveSumTreeRope2D::from_text(text.clone());
    let initial_chunks = rope.chunk_count();
    let mut reference =
        AnchorFenwick1D::with_size(TextSize::new(text.len() as u32), TextSize::new(u32::MAX));
    let mut anchors = Vec::new();
    for at in [0, 4095, 4096, 4097, 5000, 7000, 8100, 8192] {
        for affinity in [AnchorAffinity::Before, AnchorAffinity::After] {
            anchors.push((
                rope.create_anchor(pos(at), affinity, AnchorDeleteBehaviour::Destroy),
                reference.create_anchor(pos(at), affinity, AnchorDeleteBehaviour::Destroy),
            ));
        }
    }
    let endpoints = BoundsSpan::new(
        rope.create_anchor(
            pos(5000),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(
            pos(8100),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    let reference_endpoints = BoundsSpan::new(
        reference.create_anchor(
            pos(5000),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        reference.create_anchor(
            pos(8100),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    anchors.extend([
        (endpoints.start, reference_endpoints.start),
        (endpoints.end, reference_endpoints.end),
    ]);

    let check = |rope: &AnchoredAdaptiveSumTreeRope2D, reference: &AnchorFenwick1D, text: &str| {
        assert_eq!(rope.read_span(span(0, text.len())), text);
        for &(actual, expected) in &anchors {
            assert_eq!(
                rope.try_resolve_anchor::<ByteUnit>(actual).ok(),
                reference.try_resolve_anchor(expected).ok(),
            );
        }
    };

    let inserted = "λ".repeat(1550);
    rope.try_replace(span(4096, 4096), &inserted).unwrap();
    reference
        .try_replace_bounds(span(4096, 4096), TextSize::new(3100))
        .unwrap();
    text.insert_str(4096, &inserted);
    assert!(rope.chunk_count() > initial_chunks);
    check(&rope, &reference, &text);

    let spans = [
        span(300, 304),
        span(304, 308),
        span(8100, 8101),
        span(11000, 11002),
    ];
    let spans = SpanSliceBatch::new(&spans);
    rope.try_batch_replace(&spans, "é").unwrap();
    reference
        .try_batch_replace(&spans, TextSize::new(2))
        .unwrap();
    for range in [11000..11002, 8100..8101, 304..308, 300..304] {
        text.replace_range(range, "é");
    }
    check(&rope, &reference, &text);

    let end = text.len() - 16;
    rope.try_replace(span(16, end), "").unwrap();
    reference
        .try_replace_bounds(span(16, end), TextSize::new(0))
        .unwrap();
    text.replace_range(16..end, "");
    check(&rope, &reference, &text);
    assert_eq!(rope.chunk_count(), 1);
}
