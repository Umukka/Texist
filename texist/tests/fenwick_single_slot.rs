use texist::model::anchor::AnchorDeleteBehaviour;
use texist::{
    backends::{
        AnchorFenwick1D, AnchorFenwickAnchor as Anchor, AnchorFenwickEditError as EditError,
    },
    model::{
        AbsolutePosition, BoundsSpan, SpanSliceBatch, TextSize,
        anchor::{
            AnchorAffinity::{After, Before},
            AnchorHandle, CreateAnchor, CreatePair, PairAffinity, PairAnchors, SpanResolution,
        },
        unit::ByteUnit,
    },
};

fn pos(at: u32) -> AbsolutePosition<ByteUnit> {
    AbsolutePosition::new(at)
}

fn span(a: u32, b: u32) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
    BoundsSpan::new(pos(a), pos(b))
}

#[test]
fn packed_removal_repairs_handles_and_pair_ownership() {
    let mut apl = AnchorFenwick1D::with_size(TextSize::new(20), TextSize::new(20));
    let before = apl.create_anchor(pos(5), Before, AnchorDeleteBehaviour::Destroy);
    let after = apl.create_anchor(pos(5), After, AnchorDeleteBehaviour::Destroy);
    let pair = apl.create_pair(
        span(6, 18),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let pair_bounds = apl.pair_anchors(pair);
    let last = apl.create_anchor(pos(20), After, AnchorDeleteBehaviour::Destroy);
    assert_eq!(
        apl.try_destroy_anchor(pair_bounds.end),
        Err(EditError::PairOwnedAnchor)
    );

    apl.insert(pos(5), TextSize::new(2));
    assert_eq!(apl.try_resolve_anchor(before), Ok(pos(5)));
    assert_eq!(apl.try_resolve_anchor(after), Ok(pos(7)));
    assert_eq!(apl.resolve_span(pair), span(8, 20));
    apl.delete_span(span(5, 9));
    assert_eq!(apl.try_resolve_anchor(before), Ok(pos(5)));
    for removed in [after, pair_bounds.start, pair_bounds.end] {
        assert_eq!(
            apl.try_resolve_anchor(removed),
            Err(EditError::InvalidHandle)
        );
    }
    assert_eq!(apl.try_destroy_pair(pair), Err(EditError::InvalidHandle));
    assert_eq!(apl.try_resolve_anchor(last), Ok(pos(18)));
    assert_eq!(apl.try_resolve_anchor(Anchor::END_SENTINEL), Ok(pos(18)));

    let next = apl.create_anchor(pos(3), After, AnchorDeleteBehaviour::Destroy);
    assert_eq!(apl.try_resolve_anchor(next), Ok(pos(3)));
    assert_eq!(apl.try_resolve_anchor(last), Ok(pos(18)));
}

#[test]
fn batched_replacements_match_right_to_left_edits_at_every_boundary() {
    let fixtures: &[&[(u32, u32)]] = &[
        &[(8, 10), (4, 8), (4, 4), (15, 15), (15, 15)],
        &[(0, 2), (2, 4), (4, 4), (8, 10), (10, 20)],
        &[(0, 0), (0, 0), (20, 20)],
        &[(0, 20)],
    ];
    for &ranges in fixtures {
        for length in [0, 1, 4] {
            let mut batch = AnchorFenwick1D::with_size(TextSize::new(20), TextSize::new(20));
            let mut sequential = AnchorFenwick1D::with_size(TextSize::new(20), TextSize::new(20));
            let anchors: Vec<_> = (0..=20)
                .flat_map(|at| [Before, After].map(|bias| (at, bias)))
                .map(|(at, bias)| {
                    (
                        batch.create_anchor(pos(at), bias, AnchorDeleteBehaviour::Destroy),
                        sequential.create_anchor(pos(at), bias, AnchorDeleteBehaviour::Destroy),
                    )
                })
                .collect();
            let plan = ranges.iter().map(|&(a, b)| span(a, b)).collect::<Vec<_>>();
            let plan = SpanSliceBatch::new(&plan);
            let length = TextSize::new(length);
            batch.try_batch_replace(&plan, length).unwrap();
            let mut ordered = ranges.to_vec();
            ordered.sort_unstable();
            for (a, b) in ordered.into_iter().rev() {
                sequential.try_replace_bounds(span(a, b), length).unwrap();
            }
            assert_eq!(batch.size(), sequential.size(), "{ranges:?}");
            for (left, right) in anchors {
                assert_eq!(
                    batch.try_resolve_anchor(left),
                    sequential.try_resolve_anchor(right),
                    "{ranges:?}"
                );
            }
        }
    }
}

#[test]
fn rejected_batch_preserves_existing_anchors() {
    let mut apl = AnchorFenwick1D::with_size(TextSize::new(8), TextSize::new(8));
    let old = apl.create_anchor(pos(5), After, AnchorDeleteBehaviour::Destroy);
    let edits = [span(1, 6), span(3, 5)];
    let edits = SpanSliceBatch::new(&edits);
    assert_eq!(
        apl.try_batch_replace(&edits, TextSize::new(1)),
        Err(EditError::OverlappingEdits)
    );
    assert_eq!(apl.size(), TextSize::new(8));
    assert_eq!(apl.try_resolve_anchor(old), Ok(pos(5)));
    assert_eq!(
        apl.try_replace_bounds(span(9, 9), TextSize::new(1)),
        Err(EditError::OutOfBounds)
    );
    assert_eq!(
        apl.try_replace_bounds(span(0, 0), TextSize::new(u32::MAX)),
        Err(EditError::SizeOverflow)
    );
    assert_eq!(apl.try_resolve_anchor(old), Ok(pos(5)));
}

#[test]
fn pair_cleanup_crosses_anchor_pages_in_one_slot() {
    let mut model = AnchorFenwick1D::with_size(TextSize::new(20), TextSize::new(20));
    let mut coincident: Vec<_> = (0..255)
        .map(|_| model.create_anchor(pos(12), After, AnchorDeleteBehaviour::Destroy))
        .collect();
    let pair = model.create_pair(
        span(1, 18),
        PairAffinity::Inner,
        AnchorDeleteBehaviour::Destroy,
    );
    let endpoints = model.pair_anchors(pair);
    coincident.extend(
        (0..345).map(|_| model.create_anchor(pos(12), After, AnchorDeleteBehaviour::Destroy)),
    );

    model
        .try_replace_bounds(span(0, 2), TextSize::new(0))
        .unwrap();
    assert!(model.try_resolve_span(pair).is_err());
    assert_eq!(
        model.try_resolve_anchor(endpoints.end),
        Err(EditError::InvalidHandle)
    );
    for anchor in coincident {
        assert_eq!(model.try_resolve_anchor(anchor), Ok(pos(10)));
        model.try_destroy_anchor(anchor).unwrap();
    }
    assert_eq!(model.chunk_count(), 1);
}
