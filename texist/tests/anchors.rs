//! Anchor identity, independent affinity, pair ownership, and query contracts.

use std::{
    collections::HashSet,
    panic::{AssertUnwindSafe, catch_unwind},
};
use texist::model::anchor::AnchorDeleteBehaviour;
use texist::{
    backends::{
        BstAnchor as Anchor, BstAnchorPair as Pair, StructuralAnchorBst1D, StructuralAnchorBst2D,
        StructuralSegment2D,
    },
    model::{
        AbsolutePosition, BatchStructuralOffsetEditError, BoundsSpan, Extent, OffsetSpan, Point,
        PositionSliceBatch, Row, SpanSliceBatch, TextEdit, TextEditBatch, TextOffset, TextSize,
        anchor::{
            AnchorAffinity, AnchorHandle, CoincidentAnchorAccess, CreateAnchor, CreatePair,
            DestroyAnchor, DestroyPair, PairAffinity, PairAnchors, PositionOperations,
            PositionQuery, PositionQueryResult, PositionResolution, SpanOperations, SpanQuery,
            SpanResolution, StructuralEditModel,
        },
        unit::ByteUnit,
    },
};

/// Construct a byte coordinate for tests with a numeric reference model.
fn pos(raw: u32) -> AbsolutePosition<ByteUnit> {
    AbsolutePosition::new(raw)
}

/// Construct byte bounds without changing their direction.
fn span(start: u32, end: u32) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
    BoundsSpan::new(pos(start), pos(end))
}

/// Resolve a live anchor in bytes; never call this with a destroyed handle.
fn resolve(model: &StructuralAnchorBst1D, anchor: Anchor) -> u32 {
    <StructuralAnchorBst1D as PositionResolution<Anchor, ByteUnit>>::resolve_position(model, anchor)
        .raw
}

/// Independent pair state preserves endpoint roles even if insertion reverses an empty pair.
struct ExpectedPair {
    handle: Pair,
    start: Anchor,
    end: Anchor,
    first: u32,
    last: u32,
    affinities: (AnchorAffinity, AnchorAffinity),
}

/// Replay pair ownership and edge affinity through insertion, deletion, replacement, and explicit destruction.
#[test]
fn deterministic_pair_lifecycle_matches_numeric_reference() {
    for seed in [5_u64, 31, 0x1234_abcd] {
        let mut state = seed;
        let mut next = |limit: u32| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((state >> 32) % u64::from(limit)) as u32
        };
        let mut model = StructuralAnchorBst1D::with_size(TextSize::new(24));
        let mut pairs: Vec<ExpectedPair> = Vec::new();
        let mut size = 24;
        for step in 0..300 {
            let a = next(size + 1);
            let b = next(size + 1);
            let (start, end) = (a.min(b), a.max(b));
            match next(5) {
                0 if pairs.len() < 10 => {
                    let affinity = if next(2) == 0 {
                        PairAffinity::Inner
                    } else {
                        PairAffinity::Outer
                    };
                    let handle = model.create_pair(
                        span(start, end),
                        affinity,
                        AnchorDeleteBehaviour::Destroy,
                    );
                    let anchors = model.pair_anchors(handle);
                    pairs.push(ExpectedPair {
                        handle,
                        start: anchors.start,
                        end: anchors.end,
                        first: start,
                        last: end,
                        affinities: affinity.anchors(),
                    });
                }
                1 if !pairs.is_empty() => {
                    let pair = pairs.swap_remove(next(pairs.len() as u32) as usize);
                    model.destroy_pair(pair.handle);
                }
                mode => {
                    let inserted = if mode == 2 { next(4) } else { 0 };
                    let (start, end) = if mode == 2 { (a, a) } else { (start, end) };
                    model.replace_span(span(start, end), TextSize::new(inserted));
                    if start != end {
                        let selected = |position, affinity| {
                            (start < position && position < end)
                                || (position == start && affinity == AnchorAffinity::After)
                                || (position == end && affinity == AnchorAffinity::Before)
                        };
                        pairs.retain(|pair| {
                            !selected(pair.first, pair.affinities.0)
                                && !selected(pair.last, pair.affinities.1)
                        });
                        for pair in &mut pairs {
                            if pair.first >= end {
                                pair.first -= end - start;
                            }
                            if pair.last >= end {
                                pair.last -= end - start;
                            }
                        }
                    }
                    for pair in &mut pairs {
                        if pair.first > start
                            || (pair.first == start && pair.affinities.0 == AnchorAffinity::After)
                        {
                            pair.first += inserted;
                        }
                        if pair.last > start
                            || (pair.last == start && pair.affinities.1 == AnchorAffinity::After)
                        {
                            pair.last += inserted;
                        }
                    }
                    size = size - (end - start) + inserted;
                }
            }
            assert_eq!(model.size(), TextSize::new(size));
            let expected = pairs
                .iter()
                .flat_map(|pair| [pair.start, pair.end])
                .collect::<HashSet<_>>();
            assert_eq!(
                live_anchors(&mut model),
                expected,
                "seed {seed}, step {step}"
            );
            for pair in &pairs {
                assert_eq!(resolve(&model, pair.start), pair.first);
                assert_eq!(resolve(&model, pair.end), pair.last);
                assert_eq!(model.anchor_pair(pair.start), Some(pair.handle));
                assert_eq!(model.anchor_pair(pair.end), Some(pair.handle));
            }
            for position in 0..=size {
                let result: PositionQueryResult<_, ByteUnit> = model.query_position(pos(position));
                let expected = pairs
                    .iter()
                    .filter(|pair| {
                        pair.first.min(pair.last) <= position
                            && position < pair.first.max(pair.last)
                    })
                    .map(|pair| pair.handle)
                    .collect::<HashSet<_>>();
                assert_eq!(
                    result.between.pairs.into_iter().collect::<HashSet<_>>(),
                    expected
                );
            }
        }
    }
}

/// Collect all live anchors, including those on the document-end boundary.
fn live_anchors(model: &mut StructuralAnchorBst1D) -> HashSet<Anchor> {
    let mut result: HashSet<_> = model
        .query_span_contains_anchors(span(0, model.size().raw))
        .0
        .into_iter()
        .collect();
    if let Some(at) = model.query_position_at(pos(model.size().raw)) {
        result.extend(model.coincident_anchors(at.anchors));
    }
    result
}

/// Cloning a location creates independent identity and independent stickiness.
#[test]
fn coincident_anchors_split_by_affinity_on_insertion() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(10));
    let before = model.create_anchor(
        pos(5),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    let after = model.create_anchor(
        before,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let before_clone = model.create_anchor(
        after,
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    assert_ne!(before, after);
    assert_eq!(
        model.coincident_anchors_of(before),
        model.coincident_anchors_of(after)
    );
    model.insert(before, TextSize::new(3));
    assert_eq!(
        (
            resolve(&model, before),
            resolve(&model, before_clone),
            resolve(&model, after)
        ),
        (5, 5, 8)
    );
    assert_eq!(
        model
            .coincident_anchors(model.coincident_anchors_of(before))
            .collect::<HashSet<_>>(),
        HashSet::from([before, before_clone])
    );
    assert_eq!(
        model
            .coincident_anchors(model.coincident_anchors_of(after))
            .collect::<Vec<_>>(),
        vec![after]
    );
    model.destroy_anchor(before);
    model.destroy_anchor(before_clone);
    assert_eq!(resolve(&model, after), 8);
    model.destroy_anchor(after);
    assert!(live_anchors(&mut model).is_empty());
    assert_eq!(model.size(), TextSize::new(13));
}

/// Deletion destroys selected anchors and complete owning pairs, including remote endpoints.
#[test]
fn deletion_affinity_edges_and_pair_ownership() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(10));
    let mut expected = HashSet::new();
    for position in 0..=10 {
        for affinity in [AnchorAffinity::Before, AnchorAffinity::After] {
            let anchor =
                model.create_anchor(pos(position), affinity, AnchorDeleteBehaviour::Destroy);
            let selected = (3 < position && position < 7)
                || (position == 3 && affinity == AnchorAffinity::After)
                || (position == 7 && affinity == AnchorAffinity::Before);
            if !selected {
                expected.insert(anchor);
            }
        }
    }
    let remote = model.create_pair(
        span(0, 5),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let remote_endpoints = model.pair_anchors(remote);
    let outer = model.create_pair(
        span(3, 7),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let outer_endpoints = model.pair_anchors(outer);
    let inner = model.create_pair(
        span(3, 7),
        PairAffinity::Inner,
        AnchorDeleteBehaviour::Destroy,
    );
    let inner_endpoints = model.pair_anchors(inner);
    expected.extend([outer_endpoints.start, outer_endpoints.end]);
    model.delete_span(span(7, 3));
    assert_eq!(model.size(), TextSize::new(6));
    assert_eq!(live_anchors(&mut model), expected);
    for destroyed in [
        remote_endpoints.start,
        remote_endpoints.end,
        inner_endpoints.start,
        inner_endpoints.end,
    ] {
        assert!(!expected.contains(&destroyed));
    }
    assert_eq!(resolve(&model, outer_endpoints.start), 3);
    assert_eq!(resolve(&model, outer_endpoints.end), 3);
    assert_eq!(
        model.coincident_anchors_of(outer_endpoints.start),
        model.coincident_anchors_of(outer_endpoints.end)
    );
    assert_eq!(model.anchor_pair(outer_endpoints.start), Some(outer));
    model.destroy_pair(outer);
    assert!(!live_anchors(&mut model).contains(&outer_endpoints.start));
}

/// Empty selections preserve identities; full deletion preserves only outward edge affinities.
#[test]
fn empty_and_full_document_deletion() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(8));
    let start = model.create_anchor(
        Anchor::START_SENTINEL,
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    let start_inside =
        model.create_anchor(start, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy);
    let end = model.create_anchor(
        Anchor::END_SENTINEL,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let end_inside =
        model.create_anchor(end, AnchorAffinity::Before, AnchorDeleteBehaviour::Destroy);
    model.delete_span(span(4, 4));
    assert_eq!(
        live_anchors(&mut model),
        HashSet::from([start, start_inside, end, end_inside])
    );
    model.delete_span(span(0, 8));
    assert_eq!(model.size(), TextSize::new(0));
    assert_eq!(live_anchors(&mut model), HashSet::from([start, end]));
    assert_eq!(
        model.coincident_anchors_of(start),
        model.coincident_anchors_of(end)
    );
    model.insert(start, TextSize::new(2));
    assert_eq!((resolve(&model, start), resolve(&model, end)), (0, 2));
    model.destroy_anchor(start);
    model.destroy_anchor(end);
    assert!(live_anchors(&mut model).is_empty());
}

/// Pair containment is half-open and independent of exact coincident groups.
#[test]
fn position_and_span_queries_obey_containment_contracts() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(12));
    let enclosing = model.create_pair(
        span(2, 10),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let contained = model.create_pair(
        span(4, 7),
        PairAffinity::Inner,
        AnchorDeleteBehaviour::Destroy,
    );
    let empty = model.create_pair(
        span(5, 5),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let at_five: PositionQueryResult<_, ByteUnit> = model.query_position(pos(5));
    assert_eq!(
        at_five.between.pairs.into_iter().collect::<HashSet<_>>(),
        HashSet::from([enclosing, contained])
    );
    assert!(at_five.at.is_some());
    let at_ten: PositionQueryResult<_, ByteUnit> = model.query_position(pos(10));
    assert!(at_ten.between.pairs.is_empty());
    let result = model.query_span(span(8, 3));
    assert_eq!(
        result.contains.pairs.0.into_iter().collect::<HashSet<_>>(),
        HashSet::from([contained, empty])
    );
    assert_eq!(result.between.pairs.as_ref(), &[enclosing]);
    let result = model.query_span(span(5, 5));
    assert!(result.contains.anchors.0.is_empty());
    assert!(result.contains.pairs.0.is_empty());
    assert_eq!(
        result.between.pairs.into_iter().collect::<HashSet<_>>(),
        HashSet::from([enclosing, contained])
    );
}

/// Relative spans share one base and preserve signed endpoint direction.
#[test]
fn offsets_extents_ordering_and_interval_operations() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(20));
    let late = model.create_anchor(
        pos(15),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let early = model.create_anchor(
        pos(4),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    assert!(model.is_lt_pos(early, late));
    let offsets = OffsetSpan::new(late, TextOffset::<ByteUnit>::new(-10), TextOffset::new(-3));
    let resolved = model.resolve_span(offsets.clone());
    assert_eq!((resolved.start.raw, resolved.end.raw), (5, 12));
    let extent = Extent {
        base: late,
        offset: TextOffset::<ByteUnit>::new(-5),
    };
    let resolved = model.resolve_span(extent.clone());
    assert_eq!((resolved.start.raw, resolved.end.raw), (15, 10));
    assert_eq!(model.resolve_span_size(extent).raw, 5);
    let pair = model.create_pair(offsets, PairAffinity::Inner, AnchorDeleteBehaviour::Destroy);
    let resolved: BoundsSpan<AbsolutePosition<ByteUnit>> = model.resolve_span(pair);
    assert_eq!((resolved.start.raw, resolved.end.raw), (5, 12));
    let common: Option<BoundsSpan<AbsolutePosition<ByteUnit>>> =
        model.resolve_intersection(BoundsSpan::new(early, late), model.pair_anchors(pair));
    let common = common.unwrap();
    assert_eq!((common.start.raw, common.end.raw), (5, 12));
    assert!(model.resolve_intersection(span(2, 4), span(4, 7)).is_none());
    let joined = model.resolve_union(span(4, 2), span(4, 7)).unwrap();
    assert_eq!((joined.start.raw, joined.end.raw), (2, 7));
    assert!(model.resolve_union(span(2, 3), span(4, 7)).is_none());
    assert_eq!(
        model
            .intersection_size(
                OffsetSpan::new(late, TextOffset::<ByteUnit>::new(-3), TextOffset::new(-8)),
                OffsetSpan::new(late, TextOffset::new(-6), TextOffset::new(-1))
            )
            .raw,
        3
    );
}

/// Snapshot batches resolve all inputs before edits can destroy the input anchors.
#[test]
fn batch_edits_use_original_positions() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(12));
    let anchors = vec![
        model.create_anchor(
            pos(2),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
        model.create_anchor(
            pos(8),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    ];
    let anchors = PositionSliceBatch::new(&anchors);
    <StructuralAnchorBst1D as StructuralEditModel<Anchor, ByteUnit>>::batch_apply_edit(
        &mut model,
        &anchors,
        TextOffset::new(2),
        TextSize::new(1),
    );
    assert_eq!(model.size(), TextSize::new(10));
    assert!(live_anchors(&mut model).is_empty());
}

#[test]
fn structural_edits_preserve_wide_and_opposing_deltas() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(20));
    let left = model.create_anchor(
        pos(10),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    let right = model.create_anchor(
        pos(16),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );

    model.insert(pos(2), TextSize::new(u32::MAX - 20));
    assert_eq!(model.size(), TextSize::new(u32::MAX));
    assert_eq!(resolve(&model, left), u32::MAX - 10);
    assert_eq!(resolve(&model, right), u32::MAX - 4);

    model.delete_span(span(1, u32::MAX - 11));
    assert_eq!(model.size(), TextSize::new(12));
    assert_eq!(resolve(&model, left), 2);
    assert_eq!(resolve(&model, right), 8);

    // The two leaf updates cancel at the document root, but move the right cut.
    let opposing = [span(3, 7), span(9, 11)];
    let opposing = SpanSliceBatch::new(&opposing);
    model.batch_replace(&opposing, TextSize::new(3));
    assert_eq!(model.size(), TextSize::new(12));
    assert_eq!(resolve(&model, left), 2);
    assert_eq!(resolve(&model, right), 7);

    let insertion = (1 << 30) + 1;
    let wide = [span(0, 0), span(0, 0), span(10, 10)];
    let wide = SpanSliceBatch::new(&wide);
    model.batch_replace(&wide, TextSize::new(insertion));
    assert_eq!(model.size(), TextSize::new(12 + 3 * insertion));
    assert_eq!(resolve(&model, left), 2 + 2 * insertion);
    assert_eq!(resolve(&model, right), 7 + 2 * insertion);
}

/// Row, point, and line forms support creation, spans, and normalized batch replacement.
#[test]
fn structural_2d_edits_and_position_forms() {
    let mut model = StructuralAnchorBst2D::with_root(StructuralSegment2D::from("ab\ncd\nef\n"));
    let start = model.create_anchor(
        Row::new(1).start(),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    let point = model.create_anchor(
        Point::<ByteUnit>::new(Row::new(1), TextSize::new(1)),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let pair = model.create_pair(
        Row::new(1),
        PairAffinity::Inner,
        AnchorDeleteBehaviour::Destroy,
    );
    let bounds: BoundsSpan<AbsolutePosition<ByteUnit>> = model.resolve_span(pair);
    assert_eq!((bounds.start.raw, bounds.end.raw), (3, 5));
    model.apply_structural_edit(TextEdit::<_, ByteUnit>::insert(point, "\nx").structural_edit());
    let resolved: AbsolutePosition<ByteUnit> = model.resolve_position(point);
    assert_eq!(resolved.raw, 6);
    model.replace(Row::new(0).start(), ByteUnit::offset(2), ByteUnit::size(1));
    let resolved: AbsolutePosition<ByteUnit> = model.resolve_position(start);
    assert_eq!(resolved.raw, 2);
    assert_eq!(model.size(), TextSize::new(10));
    let positions = [pos(0), pos(8)];
    let positions = PositionSliceBatch::new(&positions);
    model.batch_apply_edit(&positions, ByteUnit::offset(1), ByteUnit::size(0));
    assert_eq!(model.size(), TextSize::new(8));
}

/// Overlapping selections are rejected before text or anchor locations change.
#[test]
fn overlapping_batch_is_rejected_before_mutation() {
    let mut model = StructuralAnchorBst2D::with_root(StructuralSegment2D::from("abcdefgh"));
    let anchor = model.create_anchor(
        pos(6),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let positions = [pos(1), pos(3)];
    let positions = PositionSliceBatch::new(&positions);
    let batch = TextEditBatch::new(&positions, ByteUnit::offset(3), "x\n");
    assert_eq!(
        model.try_apply_structural_batch(batch.try_structural_edit().unwrap()),
        Err(BatchStructuralOffsetEditError::OverlappingEdits),
    );
    assert_eq!(model.size(), TextSize::new(8));
    let resolved: AbsolutePosition<ByteUnit> = model.resolve_position(anchor);
    assert_eq!(resolved.raw, 6);
}

#[test]
fn windowed_pair_queries_match_the_full_query_after_edits() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(200));
    let mut coordinates: Vec<_> = (0..25).map(|i| (i * 8, i * 8 + 4)).collect();
    coordinates.push((52, 46)); // Reversed endpoints.
    coordinates.push((49, 49)); // Empty pair inside the window.
    coordinates.push((64, 64)); // Empty pair on its exclusive end.
    coordinates.push((36, 80)); // Encloses the window but is not contained.
    let mut positions: Vec<_> = coordinates
        .iter()
        .flat_map(|&(a, b)| [pos(a), pos(b)])
        .collect();
    positions.sort_unstable_by_key(|p| p.raw);
    let indices = texist::model::SortedAbsolutePositionBatch::from_sorted(&positions);
    let mut anchors = vec![Anchor::START_SENTINEL; positions.len()];
    texist::model::anchor::BatchCreateAnchors::batch_create_anchors(
        &mut model,
        &indices,
        &mut anchors,
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    for (start, end) in coordinates {
        let at = |value| positions.partition_point(|p| p.raw < value);
        model.create_pair(
            BoundsSpan::new(anchors[at(start)], anchors[at(end)]),
            PairAffinity::Outer,
            AnchorDeleteBehaviour::Destroy,
        );
    }
    for anchor in anchors {
        model.destroy_anchor(anchor);
    }
    for window in [span(46, 64), span(48, 52), span(49, 49)] {
        let expected = model.query_span(window.clone()).contains.pairs.0;
        assert_eq!(model.query_span_contains_pairs(window.clone()).0, expected);
        assert_eq!(model.query_span_contains(window).pairs.0, expected);
    }
    model.delete_span(span(47, 53));
    model.insert(pos(22), TextSize::new(3));
    let window = span(48, 68);
    let expected = model.query_span(window.clone()).contains.pairs.0;
    assert_eq!(model.query_span_contains_pairs(window).0, expected);
}

#[test]
fn vacant_anchor_and_pair_handles_fail_before_pool_access() {
    let mut model = StructuralAnchorBst1D::with_size(TextSize::new(20));
    let live = model.create_anchor(
        pos(12),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let removed = model.create_anchor(
        pos(4),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    model.destroy_anchor(removed);
    assert!(catch_unwind(|| resolve(&model, removed)).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| model.destroy_anchor(removed))).is_err());
    assert_eq!(resolve(&model, live), 12);

    let pair = model.create_pair(
        span(3, 9),
        PairAffinity::Outer,
        AnchorDeleteBehaviour::Destroy,
    );
    let endpoints = model.pair_anchors(pair);
    assert!(catch_unwind(AssertUnwindSafe(|| model.destroy_anchor(endpoints.start))).is_err());
    assert_eq!(model.pair_anchors(pair), endpoints);

    model.destroy_pair(pair);
    assert!(catch_unwind(|| model.pair_anchors(pair)).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| model.destroy_pair(pair))).is_err());
    assert_eq!(resolve(&model, live), 12);
}
