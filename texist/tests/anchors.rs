//! Anchor identity, independent affinity, and query contracts.

use std::{
    collections::HashSet,
    panic::{AssertUnwindSafe, catch_unwind},
};
use texist::model::anchor::AnchorDeleteBehaviour;
use texist::{
    backends::{
        BstAnchor as Anchor, StructuralAnchorBst1D, StructuralAnchorBst2D, StructuralSegment2D,
    },
    model::{
        AbsolutePosition, BatchStructuralOffsetEditError, BoundsSpan, Extent, Point,
        PositionSliceBatch, Row, SpanSliceBatch, TextEdit, TextEditBatch, TextOffset, TextSize,
        anchor::{
            AnchorAffinity, AnchorHandle, CoincidentAnchorAccess, CreateAnchor, DestroyAnchor,
            PositionOperations, PositionQuery, PositionResolution, SpanOperations, SpanQuery,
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

#[test]
fn deterministic_anchor_lifecycle_matches_numeric_reference() {
    for seed in [5_u64, 31, 0x1234_abcd] {
        let mut state = seed;
        let mut next = |limit: u32| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((state >> 32) % u64::from(limit)) as u32
        };
        let mut model = StructuralAnchorBst1D::with_size(TextSize::new(24));
        let mut anchors = Vec::new();
        let mut size = 24;
        for step in 0..300 {
            let a = next(size + 1);
            let b = next(size + 1);
            let (start, end) = (a.min(b), a.max(b));
            match next(5) {
                0 if anchors.len() < 20 => {
                    let affinity = if next(2) == 0 {
                        AnchorAffinity::Before
                    } else {
                        AnchorAffinity::After
                    };
                    let anchor =
                        model.create_anchor(pos(a), affinity, AnchorDeleteBehaviour::Destroy);
                    anchors.push((anchor, a, affinity));
                }
                1 if !anchors.is_empty() => {
                    let (anchor, _, _) = anchors.swap_remove(next(anchors.len() as u32) as usize);
                    model.destroy_anchor(anchor);
                }
                mode => {
                    let (start, end, inserted) = if mode == 2 {
                        (a, a, next(4))
                    } else {
                        (start, end, 0)
                    };
                    model.replace_span(span(start, end), TextSize::new(inserted));
                    if start != end {
                        anchors.retain(|&(_, position, affinity)| {
                            !((start < position && position < end)
                                || (position == start && affinity == AnchorAffinity::After)
                                || (position == end && affinity == AnchorAffinity::Before))
                        });
                    }
                    for (_, position, affinity) in &mut anchors {
                        if *position >= end {
                            *position -= end - start;
                        }
                        if *position > start
                            || (*position == start && *affinity == AnchorAffinity::After)
                        {
                            *position += inserted;
                        }
                    }
                    size = size - (end - start) + inserted;
                }
            }
            assert_eq!(model.size().raw, size);
            assert_eq!(
                live_anchors(&mut model),
                anchors.iter().map(|&(anchor, _, _)| anchor).collect(),
                "seed {seed}, step {step}"
            );
            for &(anchor, position, _) in &anchors {
                assert_eq!(resolve(&model, anchor), position);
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

/// Deletion destroys covered anchors according to affinity.
#[test]
fn deletion_respects_independent_anchor_affinities() {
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
    model.delete_span(span(7, 3));
    assert_eq!(model.size(), TextSize::new(6));
    assert_eq!(live_anchors(&mut model), expected);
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
    let offsets = BoundsSpan::new(
        Extent::new(late, TextOffset::<ByteUnit>::new(-10)),
        Extent::new(late, TextOffset::new(-3)),
    );
    let resolved = model.resolve_span(offsets.clone());
    assert_eq!((resolved.start.raw, resolved.end.raw), (5, 12));
    let extent = Extent {
        base: late,
        offset: TextOffset::<ByteUnit>::new(-5),
    };
    let resolved = model.resolve_span(extent.clone());
    assert_eq!((resolved.start.raw, resolved.end.raw), (15, 10));
    assert_eq!(model.resolve_span_size(extent).raw, 5);
    let resolved = model.resolve_span(offsets);
    let pair = BoundsSpan::new(
        model.create_anchor(
            resolved.start,
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
        model.create_anchor(
            resolved.end,
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    let resolved: BoundsSpan<AbsolutePosition<ByteUnit>> = model.resolve_span(pair.clone());
    assert_eq!((resolved.start.raw, resolved.end.raw), (5, 12));
    let common: Option<BoundsSpan<AbsolutePosition<ByteUnit>>> =
        model.resolve_intersection(BoundsSpan::new(early, late), pair);
    let common = common.unwrap();
    assert_eq!((common.start.raw, common.end.raw), (5, 12));
    assert!(model.resolve_intersection(span(2, 4), span(4, 7)).is_none());
    let joined = model.resolve_union(span(4, 2), span(4, 7)).unwrap();
    assert_eq!((joined.start.raw, joined.end.raw), (2, 7));
    assert!(model.resolve_union(span(2, 3), span(4, 7)).is_none());
    assert_eq!(
        model
            .intersection_size(
                Extent::new(late, TextOffset::<ByteUnit>::new(-3)),
                Extent::new(late, TextOffset::new(-6))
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
    let row: BoundsSpan<AbsolutePosition<ByteUnit>> = model.resolve_span(Row::new(1));
    let pair = BoundsSpan::new(
        model.create_anchor(
            row.start,
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
        model.create_anchor(
            row.end,
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    let bounds: BoundsSpan<AbsolutePosition<ByteUnit>> = model.resolve_span(pair.clone());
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
fn vacant_anchor_handles_fail_before_pool_access() {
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
}
