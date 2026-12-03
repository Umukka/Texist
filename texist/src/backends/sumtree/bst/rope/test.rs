use super::{
    RopeBst1D, RopeBst2D,
    segment::{RopeSegment1D, RopeSegment2D},
};
use crate::model::anchor::AnchorDeleteBehaviour;
use crate::{
    backends::{AnchorBst, BstAnchor as Anchor, StructuralSegment2D, TextMetadata},
    model::{
        AbsolutePosition, BoundsSpan, Extent, Point, PositionSliceBatch, ReadTextPosition,
        ReadTextSpan, Row, SpanSliceBatch, TextOffset, TextSize,
        anchor::{
            AnchorAffinity, AnchorHandle, CoincidentAnchorAccess, CreateAnchor, DestroyAnchor,
            PositionQuery, PositionResolution, SpanOperations, SpanQuery, SpanResolution,
            StructuralEditModel,
        },
        unit::{ByteUnit, CharUnit, TextUnit, Utf16Unit},
    },
    sumtree::{
        Segment,
        bst::{BytePosition, LineLookup, TextSegment},
    },
};
use std::{
    collections::HashSet,
    panic::{AssertUnwindSafe, catch_unwind},
};

/// Construct a byte position at a known String boundary.
fn pos(raw: usize) -> AbsolutePosition<ByteUnit> {
    AbsolutePosition::new(raw as u32)
}

/// Construct byte bounds, preserving reversed-input test cases.
fn span(start: usize, end: usize) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
    BoundsSpan::new(pos(start), pos(end))
}

/// Enumerate scalar byte boundaries including EOF.
fn boundaries(text: &str) -> Vec<usize> {
    text.char_indices()
        .map(|(byte, _)| byte)
        .chain([text.len()])
        .collect()
}

/// Read all text through unitless sentinel bounds rather than rebuilding it from test metadata.
fn text<const MAX_WEIGHT: u32>(rope: &AnchorBst<RopeSegment2D, MAX_WEIGHT>) -> String {
    rope.read_span(BoundsSpan::new(
        Anchor::START_SENTINEL,
        Anchor::END_SENTINEL,
    ))
}

/// Validate full reads, every row, and three independently counted size/line coordinate systems.
fn assert_text<const MAX_WEIGHT: u32>(rope: &AnchorBst<RopeSegment2D, MAX_WEIGHT>, expected: &str) {
    assert_eq!(text(rope), expected);
    assert_eq!(
        rope.size_in::<ByteUnit>(),
        TextSize::new(expected.len() as u32)
    );
    assert_eq!(
        rope.size_in::<CharUnit>(),
        TextSize::new(expected.chars().count() as u32)
    );
    assert_eq!(
        rope.size_in::<Utf16Unit>(),
        TextSize::new(expected.encode_utf16().count() as u32)
    );
    let mut prefix = 0;
    for (row, content) in expected.split('\n').enumerate() {
        let row = Row::new(row as u32);
        assert_eq!(rope.read_span(row), content);
        macro_rules! check_line {
            ($unit:ty, $count:expr) => {{
                let count = $count;
                let start: AbsolutePosition<$unit> = rope.resolve_position(row.start());
                let end: AbsolutePosition<$unit> = rope.resolve_position(row.end());
                assert_eq!(start.raw, count(&expected[..prefix]) as u32);
                assert_eq!(end.raw, count(&expected[..prefix + content.len()]) as u32);
                let point = Point::<$unit>::new(row, TextSize::new(count(content) as u32));
                let point_pos: AbsolutePosition<$unit> = rope.resolve_position(point);
                assert_eq!(point_pos.raw, end.raw);
                assert_eq!(rope.read_span(point), content);
            }};
        }
        check_line!(ByteUnit, |s: &str| s.len());
        check_line!(CharUnit, |s: &str| s.chars().count());
        check_line!(Utf16Unit, |s: &str| s.encode_utf16().count());
        prefix += content.len() + 1;
    }
}

#[test]
fn bounded_rope_edits_preserve_mixed_affinity_and_unicode_rows() {
    let mut expected = "aé🙂\n".repeat(200);
    let mut rope = AnchorBst::<RopeSegment2D, 100>::from_text(expected.clone());
    let before = rope
        .try_create_anchor(
            pos(80),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let after = rope
        .try_create_anchor(
            pos(80),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let inserted = "界🙂\n".repeat(32);
    rope.try_insert(pos(80), &inserted).unwrap();
    expected.insert_str(80, &inserted);
    assert_eq!(rope.resolve_position(before), pos(80));
    assert_eq!(rope.resolve_position(after), pos(80 + inserted.len()));
    assert_text(&rope, &expected);

    let end = 80 + inserted.len() + 480;
    rope.try_replace(span(80, end), "é\n🙂").unwrap();
    expected.replace_range(80..end, "é\n🙂");
    assert_eq!(rope.resolve_position(before), pos(80));
    assert_text(&rope, &expected);
}

/// Summaries and content compose correctly at every Unicode scalar split position.
#[test]
fn rope_segments_split_merge_mutate_and_convert_units() {
    let original = "aé🙂\n界\r\nx\n";
    for text in ["", "\n", "aé界🙂\r", "aé🙂\n界\r\n🙂é", original] {
        let summary = RopeSegment2D::from(text).summary();
        assert_eq!(summary.size, TextMetadata::from_text(text));
        assert_eq!(
            summary.row,
            text.bytes().filter(|&b| b == b'\n').count() as u32
        );
        let trailing = text.rsplit_once('\n').map_or(text, |(_, tail)| tail);
        assert_eq!(summary.trailing, TextMetadata::from_text(trailing));
    }
    for at in boundaries(original) {
        let (left, right) = RopeSegment2D::from(original).split(at as u32);
        assert_eq!(left.as_str(), &original[..at]);
        assert_eq!(right.as_str(), &original[at..]);
        let merged = RopeSegment2D::merge(left, right);
        assert_eq!(merged.as_str(), original);
        assert_eq!(merged.summary(), RopeSegment2D::from(original).summary());
        let (left, right) = RopeSegment1D::from(original).split(at as u32);
        assert_eq!(RopeSegment1D::merge(left, right).into_string(), original);
    }
    for (chars, at) in boundaries(original).into_iter().enumerate() {
        let segment = RopeSegment2D::from(original);
        assert_eq!(
            <RopeSegment2D as BytePosition<CharUnit>>::byte_position(&segment, chars as u32),
            at as u32
        );
        let utf16 = original[..at].encode_utf16().count() as u32;
        assert_eq!(
            <RopeSegment2D as BytePosition<Utf16Unit>>::byte_position(&segment, utf16),
            at as u32
        );
    }
    let mut segment = RopeSegment2D::from(original);
    let mut expected = original.to_owned();
    let end = original.find('\n').unwrap();
    segment.mutate((1..end as u32, "Ω\n🙂".to_owned()));
    expected.replace_range(1..end, "Ω\n🙂");
    assert_eq!(segment.as_str(), expected);
    assert_eq!(segment.summary().size, TextMetadata::from_text(&expected));
    assert_eq!(
        segment.summary(),
        RopeSegment2D::from(expected.as_str()).summary()
    );
}

/// Structural LF offsets preserve their byte-only semantics, including splits inside multibyte text.
#[test]
fn structural_segments_match_string_line_metadata() {
    let original = "é\n🙂x\n";
    for at in 0..=original.len() {
        let (left, right) = StructuralSegment2D::from(original).split(at as u32);
        assert_eq!(
            StructuralSegment2D::merge(left, right),
            StructuralSegment2D::from(original)
        );
    }
    let mut segment = StructuralSegment2D::from(original);
    let mut expected = original.to_owned();
    segment.mutate((0..2, StructuralSegment2D::from("\na")));
    expected.replace_range(0..2, "\na");
    assert_eq!(segment, StructuralSegment2D::from(expected.as_str()));
    let rows: Vec<_> = expected.split('\n').collect();
    let mut prefix = 0;
    for (row, content) in rows.iter().enumerate() {
        assert_eq!(
            <StructuralSegment2D as LineLookup<ByteUnit>>::line_start(&segment, row as u32),
            prefix
        );
        assert_eq!(
            <StructuralSegment2D as LineLookup<ByteUnit>>::line_end(&segment, row as u32),
            prefix + content.len() as u32
        );
        prefix += content.len() as u32 + 1;
    }
}

/// Every unit and every scalar-aligned subspan remains readable across retained cuts.
#[test]
fn reads_cross_leaf_boundaries_and_handle_all_native_units() {
    let original = "aé🙂\n界x\n";
    let mut rope = RopeBst2D::from_text(original);
    let mut anchors = Vec::new();
    for at in boundaries(original) {
        anchors.push(rope.create_anchor(
            pos(at),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ));
    }
    assert_text(&rope, original);
    for (at, &byte) in original.as_bytes().iter().enumerate() {
        let value: ByteUnit = rope.read_position(pos(at));
        assert_eq!(value.to_raw(), byte);
    }
    for (at, ch) in original.chars().enumerate() {
        let value: CharUnit = rope.read_position(AbsolutePosition::<CharUnit>::new(at as u32));
        assert_eq!(value.to_raw(), ch);
    }
    for (at, unit) in original.encode_utf16().enumerate() {
        let value: Utf16Unit = rope.read_position(AbsolutePosition::<Utf16Unit>::new(at as u32));
        assert_eq!(value.to_raw(), unit);
    }
    for a in boundaries(original) {
        for b in boundaries(original) {
            let expected = &original[a.min(b)..a.max(b)];
            assert_eq!(rope.read_span(span(a, b)), expected);
            let chars = BoundsSpan::new(
                AbsolutePosition::<CharUnit>::new(original[..a].chars().count() as u32),
                AbsolutePosition::<CharUnit>::new(original[..b].chars().count() as u32),
            );
            assert_eq!(rope.read_span(chars), expected);
            let utf16 = BoundsSpan::new(
                AbsolutePosition::<Utf16Unit>::new(original[..a].encode_utf16().count() as u32),
                AbsolutePosition::<Utf16Unit>::new(original[..b].encode_utf16().count() as u32),
            );
            assert_eq!(rope.read_span(utf16), expected);
        }
    }
    let mut buffer = "prefix:".to_owned();
    rope.read_span_into(span(1, original.len()), &mut buffer);
    assert_eq!(buffer, format!("prefix:{}", &original[1..]));
    let base = anchors[3];
    let relative = Extent::new(base, TextOffset::<ByteUnit>::new(-6));
    assert_eq!(rope.read_span(relative), "é🙂");
    assert_eq!(rope.read_span(Row::new(1)), "界x");
    for anchor in anchors {
        rope.destroy_anchor(anchor);
    }
    assert_text(&rope, original);
}

/// String reads require scalar boundaries, while native UTF-16 unit reads accept low surrogates.
#[test]
fn invalid_string_boundaries_and_eof_unit_reads_are_rejected() {
    let rope = RopeBst2D::from_text("é🙂");
    assert!(catch_unwind(AssertUnwindSafe(|| rope.read_span(span(1, 2)))).is_err());
    let invalid = BoundsSpan::new(
        AbsolutePosition::<Utf16Unit>::new(1),
        AbsolutePosition::new(2),
    );
    assert!(catch_unwind(AssertUnwindSafe(|| rope.read_span(invalid))).is_err());
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _: ByteUnit = rope.read_position(pos(6));
        }))
        .is_err()
    );
    let low: Utf16Unit = rope.read_position(AbsolutePosition::<Utf16Unit>::new(2));
    assert_eq!(low.to_raw(), "🙂".encode_utf16().nth(1).unwrap());
}

/// Both rope dimensions share edit and snapshot-batch behavior across coordinate units.
#[test]
fn rope_edit_adapters_use_snapshot_coordinates_and_native_units() {
    macro_rules! exercise {
        ($rope:ty) => {{
            let mut rope = <$rope>::from_text("aé🙂b\nc");
            rope.insert_or_panic::<CharUnit, _>(CharUnit::position(2), "界");
            assert_eq!(
                rope.read_span(BoundsSpan::new(
                    Anchor::START_SENTINEL,
                    Anchor::END_SENTINEL
                )),
                "aé界🙂b\nc"
            );
            rope.replace_or_panic::<Utf16Unit, _>(
                BoundsSpan::new(Utf16Unit::position(3), Utf16Unit::position(5)),
                "Z",
            );
            assert_eq!(
                rope.read_span(BoundsSpan::new(
                    Anchor::START_SENTINEL,
                    Anchor::END_SENTINEL
                )),
                "aé界Zb\nc"
            );
            let positions = vec![pos(0), pos(8)];
            let positions = PositionSliceBatch::new(&positions);
            rope.batch_apply_edit_or_panic::<ByteUnit, _>(&positions, TextOffset::new(0), "!");
            assert_eq!(
                rope.read_span(BoundsSpan::new(
                    Anchor::START_SENTINEL,
                    Anchor::END_SENTINEL
                )),
                "!aé界Zb!\nc"
            );
            let spans = vec![span(0, 1), span(8, 10)];
            let spans = SpanSliceBatch::new(&spans);
            rope.batch_replace_or_panic::<ByteUnit, _>(&spans, "");
            assert_eq!(
                rope.read_span(BoundsSpan::new(
                    Anchor::START_SENTINEL,
                    Anchor::END_SENTINEL
                )),
                "aé界Z\nc"
            );
        }};
    }
    exercise!(RopeBst1D);
    exercise!(RopeBst2D);
}

/// A batch spanning several leaves updates line summaries and retained cuts once
/// while keeping touching edits and duplicate insertions in snapshot order.
#[test]
fn batch_edits_inside_leaves_match_snapshot_string_replacements() {
    let original = "abé🙂cd\nwxyz\nαβγδ\nqrs";
    let bytes = boundaries(original);
    let mut rope = RopeBst2D::from_text(original);
    let marks: Vec<_> = [7, 12, 17]
        .into_iter()
        .map(|at| {
            rope.create_anchor(
                pos(bytes[at]),
                AnchorAffinity::After,
                AnchorDeleteBehaviour::Destroy,
            )
        })
        .collect();
    let pair = BoundsSpan::new(
        rope.create_anchor(
            marks[0],
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(
            marks[2],
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    let edits = [(13, 15), (8, 9), (2, 4), (8, 8), (9, 11), (8, 8), (20, 20)];
    let replacement = "🧪\n";
    let utf16_at = |at| {
        AbsolutePosition::<Utf16Unit>::new(original[..bytes[at]].encode_utf16().count() as u32)
    };
    let spans = edits.map(|(start, end)| BoundsSpan::new(utf16_at(end), utf16_at(start)));
    let spans = SpanSliceBatch::new(&spans);
    rope.batch_replace_or_panic::<Utf16Unit, _>(&spans, replacement);

    let mut expected = original.to_owned();
    let mut sorted = edits;
    sorted.sort_unstable();
    for (start, end) in sorted.into_iter().rev() {
        expected.replace_range(bytes[start]..bytes[end], replacement);
    }
    assert_text(&rope, &expected);
    let shifted = |at| {
        let mut offset = bytes[at];
        for (start, end) in edits {
            if end <= at {
                offset = offset - (bytes[end] - bytes[start]) + replacement.len();
            }
        }
        offset as u32
    };
    for (anchor, original) in marks.into_iter().zip([7, 12, 17]) {
        let actual: AbsolutePosition<ByteUnit> = rope.resolve_position(anchor);
        assert_eq!(actual.raw, shifted(original));
    }
    let actual: BoundsSpan<AbsolutePosition<ByteUnit>> = rope.resolve_span(pair.clone());
    assert_eq!(
        (actual.start.raw, actual.end.raw),
        (shifted(7), shifted(17))
    );
}

#[test]
fn batch_plans_unicode_boundaries_before_mutation() {
    let mut rope = RopeBst2D::from_text("a🙂bcd");
    // Position 2 falls between the two UTF-16 code units of the emoji.
    let at = AbsolutePosition::<Utf16Unit>::new;
    let spans = [BoundsSpan::new(at(4), at(5)), BoundsSpan::new(at(1), at(2))];
    let spans = SpanSliceBatch::new(&spans);
    assert!(catch_unwind(AssertUnwindSafe(|| rope.batch_replace_or_panic::<Utf16Unit, _>(&spans, "x"))).is_err());
    assert_text(&rope, "a🙂bcd");
}

/// A small reproducible generator keeps failures replayable without external dependencies.
struct Generator(u64);

impl Generator {
    /// Advance the generator and choose an index from a nonempty range.
    fn index(&mut self, length: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % length as u64) as usize
    }
}

/// The reference model stores only identities, byte positions, and independent affinities.
struct ExpectedAnchor {
    handle: Anchor,
    byte: usize,
    affinity: AnchorAffinity,
}

/// Apply insertion semantics to the independent numeric reference model.
fn reference_insert(anchors: &mut [ExpectedAnchor], at: usize, length: usize) {
    for anchor in anchors {
        if anchor.byte > at || (anchor.byte == at && anchor.affinity == AnchorAffinity::After) {
            anchor.byte += length;
        }
    }
}

/// Remove selected identities and translate surviving positions through deletion.
fn reference_delete(anchors: &mut Vec<ExpectedAnchor>, start: usize, end: usize) {
    if start == end {
        return;
    }
    anchors.retain(|anchor| {
        !(start < anchor.byte && anchor.byte < end
            || anchor.byte == start && anchor.affinity == AnchorAffinity::After
            || anchor.byte == end && anchor.affinity == AnchorAffinity::Before)
    });
    for anchor in anchors {
        if anchor.byte >= end {
            anchor.byte -= end - start;
        }
    }
}

/// Replay Unicode edits and anchor lifecycle operations against an independent String and numeric model.
#[test]
fn deterministic_edit_sequences_match_string_and_anchor_reference_models() {
    for seed in [1, 17, 0x1234_5678, 0xdead_beef] {
        let mut rng = Generator(seed);
        let mut expected = "aé\n🙂z\n".to_owned();
        let mut rope = RopeBst2D::from_text(expected.clone());
        let mut anchors: Vec<ExpectedAnchor> = Vec::new();
        for step in 0..400 {
            let points = boundaries(&expected);
            let a = points[rng.index(points.len())];
            let b = points[rng.index(points.len())];
            let (start, end) = (a.min(b), a.max(b));
            let replacement = ["", "a", "é", "🙂", "\n", "x\n界", "\r\n"][rng.index(7)];
            match rng.index(6) {
                0 if anchors.len() < 18 => {
                    let affinity = if rng.index(2) == 0 {
                        AnchorAffinity::Before
                    } else {
                        AnchorAffinity::After
                    };
                    let handle =
                        rope.create_anchor(pos(a), affinity, AnchorDeleteBehaviour::Destroy);
                    anchors.push(ExpectedAnchor {
                        handle,
                        byte: a,
                        affinity,
                    });
                }
                1 => {
                    match step % 3 {
                        0 => rope.insert_or_panic::<ByteUnit, _>(pos(a), replacement),
                        1 => rope.insert_or_panic::<CharUnit, _>(
                            CharUnit::position(expected[..a].chars().count() as u32),
                            replacement,
                        ),
                        _ => rope.insert_or_panic::<Utf16Unit, _>(
                            Utf16Unit::position(expected[..a].encode_utf16().count() as u32),
                            replacement,
                        ),
                    }
                    expected.insert_str(a, replacement);
                    reference_insert(&mut anchors, a, replacement.len());
                }
                2 => {
                    match step % 3 {
                        0 => rope.delete_or_panic::<ByteUnit, _>(span(start, end)),
                        1 => rope.delete_or_panic::<CharUnit, _>(BoundsSpan::new(
                            CharUnit::position(expected[..start].chars().count() as u32),
                            CharUnit::position(expected[..end].chars().count() as u32),
                        )),
                        _ => rope.delete_or_panic::<Utf16Unit, _>(BoundsSpan::new(
                            Utf16Unit::position(expected[..start].encode_utf16().count() as u32),
                            Utf16Unit::position(expected[..end].encode_utf16().count() as u32),
                        )),
                    }
                    expected.replace_range(start..end, "");
                    reference_delete(&mut anchors, start, end);
                }
                3 => {
                    match step % 3 {
                        0 => rope.replace_or_panic::<ByteUnit, _>(span(end, start), replacement),
                        1 => rope.replace_or_panic::<CharUnit, _>(
                            BoundsSpan::new(
                                CharUnit::position(expected[..end].chars().count() as u32),
                                CharUnit::position(expected[..start].chars().count() as u32),
                            ),
                            replacement,
                        ),
                        _ => {
                            rope.replace_or_panic::<Utf16Unit, _>(
                                BoundsSpan::new(
                                    Utf16Unit::position(
                                        expected[..end].encode_utf16().count() as u32
                                    ),
                                    Utf16Unit::position(
                                        expected[..start].encode_utf16().count() as u32
                                    ),
                                ),
                                replacement,
                            )
                        }
                    }
                    expected.replace_range(start..end, replacement);
                    reference_delete(&mut anchors, start, end);
                    reference_insert(&mut anchors, start, replacement.len());
                }
                _ if !anchors.is_empty() => {
                    let index = rng.index(anchors.len());
                    let anchor = anchors.swap_remove(index);
                    rope.destroy_anchor(anchor.handle);
                }
                _ => {}
            }
            assert_eq!(
                text(&rope),
                expected,
                "text mismatch for seed {seed}, step {step}"
            );
            assert_text(&rope, &expected);
            for anchor in &anchors {
                let byte: AbsolutePosition<ByteUnit> = rope.resolve_position(anchor.handle);
                let chars: AbsolutePosition<CharUnit> = rope.resolve_position(anchor.handle);
                let utf16: AbsolutePosition<Utf16Unit> = rope.resolve_position(anchor.handle);
                assert_eq!(byte.raw as usize, anchor.byte, "seed {seed}, step {step}");
                assert_eq!(chars.raw as usize, expected[..anchor.byte].chars().count());
                assert_eq!(
                    utf16.raw as usize,
                    expected[..anchor.byte].encode_utf16().count()
                );
                let group = rope
                    .coincident_anchors(rope.coincident_anchors_of(anchor.handle))
                    .collect::<HashSet<_>>();
                let expected_group = anchors
                    .iter()
                    .filter(|other| other.byte == anchor.byte)
                    .map(|other| other.handle)
                    .collect::<HashSet<_>>();
                assert_eq!(
                    group, expected_group,
                    "group mismatch for seed {seed}, step {step}"
                );
            }
            let mut actual = rope
                .query_span_contains_anchors(span(0, expected.len()))
                .0
                .into_iter()
                .collect::<HashSet<_>>();
            if let Some(at) = rope.query_position_at(pos(expected.len())) {
                actual.extend(rope.coincident_anchors(at.anchors));
            }
            assert_eq!(
                actual,
                anchors
                    .iter()
                    .map(|anchor| anchor.handle)
                    .collect::<HashSet<_>>()
            );
        }
    }
}

/// New 2D representations work as query, comparison, creation, and span-operation inputs.
#[test]
fn line_point_and_nested_extent_coverage() {
    let mut rope = RopeBst2D::from_text("ab\n界🙂x\nz");
    let row = Row::new(1);
    let anchor = rope.create_anchor(
        Point::<CharUnit>::new(row, TextSize::new(1)),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let relative = Extent {
        base: row.start(),
        offset: TextOffset::<CharUnit>::new(2),
    };
    let nested = Extent {
        base: relative.clone(),
        offset: TextOffset::<CharUnit>::new(-1),
    };
    let nested_anchor = rope.create_anchor(
        nested,
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    let byte: AbsolutePosition<ByteUnit> = rope.resolve_position(nested_anchor);
    assert_eq!(byte.raw, 6);
    let query = rope
        .query_position_at(Point::<CharUnit>::new(row, TextSize::new(1)))
        .unwrap();
    assert_eq!(
        rope.coincident_anchors(query.anchors)
            .collect::<HashSet<_>>(),
        HashSet::from([anchor, nested_anchor])
    );
    assert_eq!(
        rope.read_span(BoundsSpan::new(row.start(), Row::new(2).start())),
        "界🙂x\n"
    );
    let bounds = rope.resolve_span(BoundsSpan::new(
        Extent::new(row.start(), TextOffset::<CharUnit>::new(1)),
        Extent::new(row.start(), TextOffset::new(3)),
    ));
    let anchored = BoundsSpan::new(
        rope.create_anchor(
            bounds.start,
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(
            bounds.end,
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    assert_eq!(rope.read_span(anchored), "🙂x");
    let common: Option<BoundsSpan<AbsolutePosition<CharUnit>>> = rope.resolve_intersection(
        Point::new(row, TextSize::new(2)),
        Point::new(row, TextSize::new(3)),
    );
    let common = common.unwrap();
    assert_eq!((common.start.raw, common.end.raw), (3, 5));
    assert_eq!(
        rope.intersection_size(
            Point::<CharUnit>::new(row, TextSize::new(2)),
            Point::new(row, TextSize::new(3))
        )
        .raw,
        2
    );
    let row_query =
        <RopeBst2D as SpanQuery<Row, CharUnit>>::query_span_contains_anchors(&mut rope, row);
    assert!(row_query.0.contains(&anchor));
    let resolved: BoundsSpan<AbsolutePosition<CharUnit>> =
        rope.resolve_span(BoundsSpan::new(relative.clone(), relative));
    assert_eq!(resolved.start.raw, resolved.end.raw);
}

#[test]
fn point_bounds_preserve_direction_and_validate_columns_across_rope_leaves() {
    let mut rope = RopeBst2D::from_text("ab\n界🙂xyz\n\nq");
    for byte in [2, 6, 10, 13] {
        rope.create_anchor(
            pos(byte),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        );
    }
    let point = |row, col| Point::<Utf16Unit>::new(Row::new(row), TextSize::new(col));
    let on_row = |from, to| BoundsSpan::new(point(1, from), point(1, to));
    let absolute = |start, end| {
        BoundsSpan::new(
            AbsolutePosition::<Utf16Unit>::new(start),
            AbsolutePosition::new(end),
        )
    };
    let first = on_row(5, 1);
    let second = on_row(2, 6);
    assert_eq!(rope.resolve_span(first.clone()), absolute(8, 4));
    assert_eq!(
        rope.resolve_intersection(first.clone(), second.clone()),
        Some(absolute(5, 8))
    );
    assert_eq!(rope.intersection_size(first.clone(), second.clone()).raw, 3);
    assert_eq!(
        rope.resolve_union(first.clone(), second.clone()),
        Some(absolute(4, 9))
    );
    assert_eq!(rope.union_size(first, second).raw, 5);
    assert_eq!(rope.resolve_intersection(on_row(0, 2), on_row(2, 3)), None);
    assert_eq!(
        rope.resolve_union(on_row(1, 1), on_row(5, 5)),
        Some(absolute(4, 4))
    );
    assert_eq!(
        rope.resolve_intersection(
            BoundsSpan::new(point(0, 1), point(1, 3)),
            BoundsSpan::new(point(1, 2), point(3, 1)),
        ),
        Some(absolute(5, 6))
    );
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            rope.resolve_intersection(on_row(0, 1), on_row(7, 8))
        }))
        .is_err()
    );
}

#[test]
fn extent_bounds_share_a_base_without_changing_span_algebra() {
    let mut rope = RopeBst2D::from_text("0123456789abcdefghij");
    let anchor = rope.create_anchor(
        pos(8),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let other = rope.create_anchor(
        pos(11),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    let at = |base, offset| Extent {
        base,
        offset: TextOffset::<ByteUnit>::new(offset),
    };
    let from_anchor = |start, end| BoundsSpan::new(at(anchor, start), at(anchor, end));
    let first = from_anchor(3, -3);
    let second = from_anchor(-1, 4);
    assert_eq!(rope.resolve_span(first.clone()), span(11, 5));
    assert_eq!(
        rope.resolve_intersection(first.clone(), second.clone()),
        Some(span(7, 11))
    );
    assert_eq!(rope.intersection_size(first.clone(), second.clone()).raw, 4);
    assert_eq!(
        rope.resolve_union(first.clone(), second.clone()),
        Some(span(5, 12))
    );
    assert_eq!(rope.union_size(first.clone(), second).raw, 7);
    assert_eq!(
        rope.resolve_intersection(first, BoundsSpan::new(at(anchor, 0), at(other, 2))),
        Some(span(8, 11))
    );
    assert_eq!(
        rope.resolve_union(from_anchor(-2, -2), from_anchor(2, 2)),
        Some(span(6, 6))
    );
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            rope.resolve_intersection(from_anchor(-10, -9), from_anchor(1, 2))
        }))
        .is_err()
    );
}

#[test]
fn mixed_batch_handles_anchor_destruction_between_leaf_runs() {
    let original = "0123456789012345678901234567890123456789";
    let setup = || {
        let mut rope = RopeBst2D::from_text(original);
        let removed = BoundsSpan::new(
            rope.create_anchor(
                pos(10),
                AnchorAffinity::Before,
                AnchorDeleteBehaviour::Destroy,
            ),
            rope.create_anchor(
                pos(27),
                AnchorAffinity::After,
                AnchorDeleteBehaviour::Destroy,
            ),
        );
        let before = rope.create_anchor(
            pos(18),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        );
        let after = rope.create_anchor(
            pos(18),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        );
        (rope, [before, after], removed)
    };
    let edits = [
        (2, 3),
        (5, 6),
        (9, 11),
        (18, 18),
        (18, 18),
        (26, 29),
        (32, 34),
        (36, 37),
    ];
    let replacement = "🧪\n";
    let (mut singles, single_marks, _) = setup();
    for (start, end) in edits.into_iter().rev() {
        singles.replace_or_panic::<ByteUnit, _>(span(start, end), replacement);
    }
    let expected = text(&singles);
    let spans = edits.map(|(a, b)| span(a, b));
    let spans = SpanSliceBatch::new(&spans);
    for checked in [false, true] {
        let (mut batch, batch_marks, removed) = setup();
        if checked {
            batch.try_batch_replace(&spans, replacement).unwrap();
        } else {
            batch.batch_replace_or_panic::<ByteUnit, _>(&spans, replacement);
        }
        assert_text(&batch, &expected);
        for (a, b) in batch_marks.into_iter().zip(single_marks) {
            let actual: AbsolutePosition<ByteUnit> = batch.resolve_position(a);
            assert_eq!(actual, singles.resolve_position(b));
        }
        assert!(
            PositionResolution::<_, ByteUnit>::try_resolve_position(&batch, removed.start).is_err()
        );
        assert!(
            PositionResolution::<_, ByteUnit>::try_resolve_position(&batch, removed.end).is_err()
        );
    }
}

#[test]
fn viewport_rows_and_manual_anchor_snapshot_preserve_caller_order() {
    let mut rope = RopeBst2D::from_text("ab\n界🙂\n\n猫x\nz\n");
    let first = rope.create_anchor(
        pos(3),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let second = rope.create_anchor(
        pos(10),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    rope.create_anchor(
        pos(12),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );

    let mut starts = Vec::new();
    rope.visit_row_starts(1..6, |at: AbsolutePosition<Utf16Unit>| starts.push(at.raw));
    assert_eq!(starts, [3, 7, 8, 11, 13]);
    rope.visit_row_starts(6..6, |_: AbsolutePosition<Utf16Unit>| panic!("empty range"));
    let mut frame = vec![pos(42)];
    for anchor in [second, first, second] {
        frame.push(rope.resolve_position(anchor));
    }
    assert_eq!(frame, [pos(42), pos(10), pos(3), pos(10)]);
}

#[test]
fn leaf_replacements_keep_before_cut_anchors_and_refresh_changed_metadata() {
    let original = "abcdefgh\nijklm\nno";
    let mut rope = RopeBst2D::from_text(original);
    let caret = rope.create_anchor(
        pos(2),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    );
    let later = rope.create_anchor(
        pos(14),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let pair = BoundsSpan::new(
        rope.create_anchor(
            caret,
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(later, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy),
    );
    let edits = [span(2, 4), span(6, 8), span(10, 12)];
    let edits = SpanSliceBatch::new(&edits);

    rope.batch_replace_or_panic::<ByteUnit, _>(&edits, "XY");
    assert_text(&rope, "abXYefXY\niXYlm\nno");
    assert_eq!(rope.resolve_span(pair.clone()), span(2, 14));

    // Equal byte lengths can still change line metadata and Unicode counts.
    rope.replace_or_panic::<ByteUnit, _>(span(2, 4), "\nQ");
    assert_text(&rope, "ab\nQefXY\niXYlm\nno");
    assert_eq!(rope.resolve_span(pair.clone()), span(2, 14));
    rope.replace_or_panic::<ByteUnit, _>(span(2, 4), "é");
    assert_text(&rope, "abéefXY\niXYlm\nno");
    assert_eq!(rope.resolve_span(pair.clone()), span(2, 14));
}

#[test]
fn checked_deletion_rejects_seam_overflow_before_removing_anchors() {
    use crate::{
        backends::BackendEditError as EditError,
        model::{EditText, ReplaceTextError, TextEdit},
    };

    let mut rope = RopeBst2D::from_text("abcdefg");
    let mut left = Vec::new();
    let mut right = Vec::new();
    for _ in 0..32_767 {
        left.push(
            rope.try_create_anchor(
                pos(1),
                AnchorAffinity::Before,
                AnchorDeleteBehaviour::Destroy,
            )
            .unwrap(),
        );
        right.push(
            rope.try_create_anchor(
                pos(5),
                AnchorAffinity::After,
                AnchorDeleteBehaviour::Destroy,
            )
            .unwrap(),
        );
    }
    left.push(
        rope.try_create_anchor(
            pos(1),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap(),
    );
    let interior = rope
        .try_create_anchor(
            pos(3),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let endpoints = BoundsSpan::new(
        rope.create_anchor(
            pos(2),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        rope.create_anchor(
            pos(6),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );
    assert_eq!(
        rope.try_delete(span(1, 5)),
        Err(EditError::ReferenceOverflow)
    );
    assert_eq!(
        EditText::try_apply_edit(&mut rope, TextEdit::new(pos(1), ByteUnit::offset(4), ""),),
        Err(ReplaceTextError::StorageLimit)
    );
    assert_eq!(text(&rope), "abcdefg");
    assert_eq!(rope.resolve_position(interior), pos(3));
    assert_eq!(rope.resolve_span(endpoints.clone()), span(2, 6));
    assert!(left.iter().all(|&a| rope.resolve_position(a) == pos(1)));
    assert!(right.iter().all(|&a| rope.resolve_position(a) == pos(5)));

    let tail = [span(1, 5), span(7, 7)];
    let tail = SpanSliceBatch::new(&tail);
    assert_eq!(
        rope.try_batch_replace(&tail, "x"),
        Err(EditError::ReferenceOverflow)
    );
    assert_eq!(text(&rope), "abcdefgx");
    rope.try_destroy_anchor(left.pop().unwrap()).unwrap();
    rope.try_delete(span(1, 5)).unwrap();
    assert_eq!(text(&rope), "afgx");
    assert!(
        left.into_iter()
            .chain(right)
            .all(|a| rope.resolve_position(a) == pos(1))
    );
    assert_eq!(
        rope.try_destroy_anchor(interior),
        Err(EditError::InvalidHandle)
    );
    assert_eq!(
        rope.try_destroy_anchor(endpoints.start),
        Err(EditError::InvalidHandle)
    );
    assert_eq!(rope.resolve_position(endpoints.end), pos(2));
}

#[test]
fn checked_creation_and_edits_report_unicode_and_batch_errors() {
    use crate::{
        backends::BackendEditError as EditError,
        model::{
            BatchTextEditError, EditText, ReplaceTextError, SortedAbsolutePositionBatch, TextEdit,
            TextEditBatch,
        },
    };

    let mut rope = RopeBst2D::from_text("a🙂bc");
    let utf16 = AbsolutePosition::<Utf16Unit>::new;
    let midpoint = utf16(2);
    assert_eq!(rope.try_insert(midpoint, "x"), Err(EditError::InvalidSplit));
    assert_eq!(
        rope.try_replace(BoundsSpan::new(utf16(0), midpoint), "x"),
        Err(EditError::InvalidSplit)
    );
    assert_eq!(
        rope.try_delete(BoundsSpan::new(utf16(0), midpoint)),
        Err(EditError::InvalidSplit)
    );
    assert_eq!(
        rope.try_replace(span(0, 99), "x"),
        Err(EditError::OutOfBounds)
    );

    let overlapping = [span(0, 5), span(1, 6)];
    let overlapping = SpanSliceBatch::new(&overlapping);
    assert_eq!(
        rope.try_batch_replace(&overlapping, "x"),
        Err(EditError::OverlappingEdits)
    );
    assert_eq!(
        EditText::try_apply_batch(
            &mut rope,
            TextEditBatch::new(
                &PositionSliceBatch::new(&[pos(0), pos(1)]),
                ByteUnit::offset(5),
                "x"
            ),
        ),
        Err(BatchTextEditError::OverlappingEdits)
    );
    assert_eq!(
        EditText::try_apply_batch(
            &mut rope,
            TextEditBatch::new(
                &PositionSliceBatch::new(&[pos(0)]),
                ByteUnit::offset(99),
                "x",
            ),
        ),
        Err(BatchTextEditError::Edit(ReplaceTextError::OutOfBounds))
    );

    let original = rope
        .try_create_anchor(
            pos(1),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    // The endpoint paths diverge at the retained cut. The invalid right
    // endpoint must be detected before that interior anchor is destroyed.
    assert_eq!(
        rope.try_delete(BoundsSpan::new(utf16(0), midpoint)),
        Err(EditError::InvalidSplit)
    );
    assert_eq!(rope.resolve_position(original), pos(1));
    let batch = vec![utf16(1), midpoint, utf16(4)];
    let batch = SortedAbsolutePositionBatch::from_sorted(&batch);
    let mut output = [Anchor::START_SENTINEL; 3];
    assert_eq!(
        rope.try_batch_create_anchors(
            &batch,
            &mut output,
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy
        ),
        Err(EditError::InvalidSplit)
    );
    assert_eq!(output, [Anchor::START_SENTINEL; 3]);
    assert_eq!(
        rope.coincident_anchors(rope.coincident_anchors_of(original))
            .len(),
        1
    );
    assert_eq!(text(&rope), "a🙂bc");
    let edit = TextEdit::new(utf16(3), Utf16Unit::offset(-2), "é");
    EditText::try_apply_edit(&mut rope, edit).unwrap();
    assert_eq!(text(&rope), "aébc");
    assert_eq!(rope.resolve_position(original), pos(1));
}

#[test]
fn bulk_subdivision_preserves_unicode_lines_duplicates_and_existing_cuts() {
    use crate::{backends::StructuralAnchorBst2D, model::SortedAbsolutePositionBatch};

    let original = "α\n🙂br\n\nTail";
    let byte_cuts = [0, 2, 3, 3, 7, 8, 10, original.len()];
    let mut rope = RopeBst2D::from_text(original);
    let mut structural = StructuralAnchorBst2D::with_root(StructuralSegment2D::from(original));
    let existing_rope = rope.create_anchor(
        pos(8),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let existing_structural = structural.create_anchor(
        pos(8),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let utf16_batch = byte_cuts
        .iter()
        .map(|&byte| {
            AbsolutePosition::<Utf16Unit>::new(original[..byte].encode_utf16().count() as u32)
        })
        .collect::<Vec<_>>();
    let utf16_batch = SortedAbsolutePositionBatch::from_sorted(&utf16_batch);
    let byte_batch = byte_cuts.iter().copied().map(pos).collect::<Vec<_>>();
    let byte_batch = SortedAbsolutePositionBatch::from_sorted(&byte_batch);
    let mut rope_anchors = [Anchor::START_SENTINEL; 8];
    let mut structural_anchors = [Anchor::START_SENTINEL; 8];
    rope.try_batch_create_anchors(
        &utf16_batch,
        &mut rope_anchors,
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Destroy,
    )
    .unwrap();
    structural
        .try_batch_create_anchors(
            &byte_batch,
            &mut structural_anchors,
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();

    for ((rope_anchor, structural_anchor), byte) in rope_anchors
        .into_iter()
        .zip(structural_anchors)
        .zip(byte_cuts)
    {
        assert_eq!(rope.resolve_position(rope_anchor), pos(byte));
        assert_eq!(structural.resolve_position(structural_anchor), pos(byte));
    }
    assert_eq!(
        rope.coincident_anchors_of(rope_anchors[5]),
        rope.coincident_anchors_of(existing_rope)
    );
    assert_eq!(
        structural.coincident_anchors_of(structural_anchors[5]),
        structural.coincident_anchors_of(existing_structural)
    );
    assert_ne!(rope_anchors[2], rope_anchors[3]);
    assert_eq!(
        rope.coincident_anchors_of(rope_anchors[2]),
        rope.coincident_anchors_of(rope_anchors[3])
    );
    assert_text(&rope, original);

    // Replace within the same leaf in both backends, introducing a new row
    // and shifting the existing EOF anchor.
    let mut expected = original.to_owned();
    expected.replace_range(12..13, "\n界");
    rope.try_replace(span(12, 13), "\n界").unwrap();
    structural.apply_structural_edit(
        crate::model::TextEdit::replace(ByteUnit::position(12), ByteUnit::offset(1), "\n界")
            .structural_edit(),
    );
    assert_text(&rope, &expected);
    for row in 0..expected.split('\n').count() as u32 {
        let row = Row::new(row);
        let actual: AbsolutePosition<ByteUnit> = structural.resolve_position(row.start());
        assert_eq!(rope.resolve_position(row.start()), actual);
    }
    assert_eq!(
        structural.resolve_position(structural_anchors[7]),
        pos(expected.len())
    );
}
