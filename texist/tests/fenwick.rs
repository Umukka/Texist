use texist::model::anchor::AnchorDeleteBehaviour;
use texist::{
    backends::{
        AnchorFenwick1D, AnchorFenwickAnchor as Anchor, AnchorFenwickEditError as EditError,
    },
    model::{
        AbsolutePosition, BoundsSpan, SpanSliceBatch, TextSize,
        anchor::{
            AnchorAffinity::{After, Before},
            AnchorHandle, CoincidentAnchorAccess, CreateAnchor, CreatePair, PairAffinity,
            PairAnchors, SpanResolution,
        },
        unit::ByteUnit,
    },
};

type Position = AbsolutePosition<ByteUnit>;
type Model = AnchorFenwick1D;

fn span(start: u32, end: u32) -> BoundsSpan<Position> {
    BoundsSpan::new(Position::new(start), Position::new(end))
}

#[test]
fn edits_preserve_both_affinities_across_empty_chunks() {
    let mut model = Model::with_size(TextSize::new(20), TextSize::new(5));
    let before = model.create_anchor(Position::new(5), Before, AnchorDeleteBehaviour::Destroy);
    let after = model.create_anchor(Position::new(15), After, AnchorDeleteBehaviour::Destroy);
    let covered = [
        model.create_anchor(Position::new(5), After, AnchorDeleteBehaviour::Destroy),
        model.create_anchor(Position::new(10), Before, AnchorDeleteBehaviour::Destroy),
        model.create_anchor(Position::new(10), After, AnchorDeleteBehaviour::Destroy),
        model.create_anchor(Position::new(15), Before, AnchorDeleteBehaviour::Destroy),
    ];

    model.delete_span(span(5, 15));
    assert_eq!(model.chunk_count(), 4);
    for anchor in covered {
        assert_eq!(
            model.try_resolve_anchor(anchor),
            Err(EditError::InvalidHandle)
        );
    }
    let group = model.coincident_anchors_of(after);
    assert_eq!(
        model.coincident_anchors(group).collect::<Vec<_>>(),
        [before, after]
    );

    model.insert(Position::new(5), TextSize::new(3));
    assert_eq!(model.try_resolve_anchor(before), Ok(Position::new(5)));
    assert_eq!(model.try_resolve_anchor(after), Ok(Position::new(8)));

    let bof = model.create_anchor(Position::new(0), Before, AnchorDeleteBehaviour::Destroy);
    let eof = model.create_anchor(Position::new(13), After, AnchorDeleteBehaviour::Destroy);
    model.delete_span(span(0, 13));
    model.insert(Position::new(0), TextSize::new(8));
    assert_eq!(model.try_resolve_anchor(bof), Ok(Position::new(0)));
    assert_eq!(model.try_resolve_anchor(eof), Ok(Position::new(8)));
    assert_eq!(
        model.try_resolve_anchor(Anchor::END_SENTINEL),
        Ok(Position::new(8))
    );
}

#[test]
fn pair_ownership_crosses_chunks_and_removes_the_other_endpoint() {
    let mut model = Model::with_size(TextSize::new(40), TextSize::new(10));
    let standalone = model.create_anchor(Position::new(2), Before, AnchorDeleteBehaviour::Destroy);
    let pair = model.create_pair(
        span(10, 34),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let bounds = model.pair_anchors(pair);
    model.try_destroy_anchor(standalone).unwrap();
    assert_eq!(model.anchor_pair(bounds.start), Some(pair));
    assert_eq!(model.anchor_pair(bounds.end), Some(pair));
    assert_eq!(
        model.try_destroy_anchor(bounds.start),
        Err(EditError::PairOwnedAnchor)
    );
    model.insert(Position::new(20), TextSize::new(3));
    assert_eq!(model.resolve_span(pair), span(10, 37));
    model.delete_span(span(9, 11));
    assert_eq!(
        model.try_resolve_anchor(bounds.start),
        Err(EditError::InvalidHandle)
    );
    assert_eq!(
        model.try_resolve_anchor(bounds.end),
        Err(EditError::InvalidHandle)
    );
    assert_eq!(model.try_destroy_pair(pair), Err(EditError::InvalidHandle));

    let pair = model.create_pair(
        span(15, 25),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    model.delete_span(span(10, 30));
    assert_eq!(model.try_destroy_pair(pair), Err(EditError::InvalidHandle));
}

#[test]
fn batches_match_one_chunk_at_touching_ranges_and_duplicate_insertions() {
    let plan = [
        span(15, 15),
        span(4, 8),
        span(8, 10),
        span(4, 4),
        span(15, 15),
    ];
    let plan = SpanSliceBatch::new(&plan);
    for chunk_size in [1, 4, 5, 7, 20, 30] {
        let mut flat = AnchorFenwick1D::with_size(TextSize::new(20), TextSize::new(20));
        let mut chunked = Model::with_size(TextSize::new(20), TextSize::new(chunk_size));
        let anchors: Vec<_> = (0..=20)
            .flat_map(|at| [Before, After].map(move |affinity| (Position::new(at), affinity)))
            .map(|(at, bias)| {
                (
                    flat.create_anchor(at, bias, AnchorDeleteBehaviour::Destroy),
                    chunked.create_anchor(at, bias, AnchorDeleteBehaviour::Destroy),
                )
            })
            .collect();

        flat.try_batch_replace(&plan, TextSize::new(3)).unwrap();
        chunked.try_batch_replace(&plan, TextSize::new(3)).unwrap();
        assert_eq!(flat.size(), chunked.size());
        for (flat_anchor, chunked_anchor) in anchors {
            assert_eq!(
                flat.try_resolve_anchor(flat_anchor).ok(),
                chunked.try_resolve_anchor(chunked_anchor).ok(),
                "initial chunk size {chunk_size}",
            );
        }
    }
}

#[test]
fn rejected_batches_preserve_state_and_large_replacements_do_not_overflow() {
    let mut model = Model::with_size(TextSize::new(9), TextSize::new(3));
    let anchor = model.create_anchor(Position::new(9), After, AnchorDeleteBehaviour::Destroy);
    let overlap = [span(1, 5), span(3, 7)];
    let overlap = SpanSliceBatch::new(&overlap);
    assert_eq!(
        model.try_batch_replace(&overlap, TextSize::new(1)),
        Err(EditError::OverlappingEdits)
    );
    assert_eq!(
        model.try_replace_bounds(span(9, 9), TextSize::new(u32::MAX)),
        Err(EditError::SizeOverflow)
    );
    assert_eq!(model.try_resolve_anchor(anchor), Ok(Position::new(9)));
    model
        .try_replace_bounds(span(1, 9), TextSize::new(u32::MAX - 1))
        .unwrap();
    assert_eq!(
        model.try_resolve_anchor(anchor),
        Ok(Position::new(u32::MAX))
    );

    let mut empty = Model::with_size(TextSize::new(0), TextSize::new(6));
    assert_eq!(empty.chunk_count(), 1);
    let before = empty.create_anchor(Position::new(0), Before, AnchorDeleteBehaviour::Destroy);
    let after = empty.create_anchor(Position::new(0), After, AnchorDeleteBehaviour::Destroy);
    empty.insert(Position::new(0), TextSize::new(1));
    assert_eq!(empty.try_resolve_anchor(before), Ok(Position::new(0)));
    assert_eq!(empty.try_resolve_anchor(after), Ok(Position::new(1)));
}
