//! Measure coordinate work over the functions visible in an editor viewport.

use std::{cmp::Ordering, hint::black_box};

use criterion::{BenchmarkGroup, BenchmarkId, Criterion, measurement::WallTime};
use editor_core::{AnchorBias, LineIndex};
use texist::{
    anchor::bst::structural::{StructuralAnchorBst2D, StructuralSegment2D},
    model::{
        BoundsSpan, Extent, OffsetSpan, Point, Row, TextOffset, TextPosition, TextSpan,
        anchor::{
            CreatePair, PairAffinity, PositionOperations, PositionResolution, SpanOperations,
            SpanResolution,
        },
        unit::ByteUnit,
    },
};

use super::fixture::{Bounds, Document, Position, core_marks, texist_marks};

type Model = StructuralAnchorBst2D;
type Endpoints = (u32, u32);
type Group<'a> = BenchmarkGroup<'a, WallTime>;

fn endpoints(bounds: Bounds) -> Endpoints {
    (bounds.start.raw, bounds.end.raw)
}

fn extent<P: TextPosition>(base: P, offset: i32) -> Extent<P, ByteUnit> {
    Extent {
        base,
        offset: TextOffset::new(offset),
    }
}

fn window<P: TextPosition>(base: P, start: i32, end: i32) -> OffsetSpan<P, ByteUnit> {
    OffsetSpan::new(base, TextOffset::new(start), TextOffset::new(end))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PositionAction {
    Jump,
    Compare,
    Same,
    Changed,
    Before,
    After,
    AtOrBefore,
    AtOrAfter,
}

impl PositionAction {
    const ALL: [Self; 8] = [
        Self::Jump,
        Self::Compare,
        Self::Same,
        Self::Changed,
        Self::Before,
        Self::After,
        Self::AtOrBefore,
        Self::AtOrAfter,
    ];

    fn texist<P: TextPosition>(self, model: &mut Model, first: P, second: P) -> PositionResult
    where
        Model: PositionResolution<P, ByteUnit> + PositionOperations<P>,
    {
        let result = match self {
            Self::Jump => {
                let at: Position = model.resolve_position(first);
                return PositionResult::Offset(at.raw);
            }
            Self::Compare => return PositionResult::Order(model.compare_pos(first, second)),
            Self::Same => model.is_eq_pos(first, second),
            Self::Changed => model.is_ne_pos(first, second),
            Self::Before => model.is_lt_pos(first, second),
            Self::After => model.is_gt_pos(first, second),
            Self::AtOrBefore => model.is_le_pos(first, second),
            Self::AtOrAfter => model.is_ge_pos(first, second),
        };
        PositionResult::Predicate(result)
    }

    fn core<K: Ord>(self, keys: (K, K), resolve: impl FnOnce(K) -> u32) -> PositionResult {
        let (first, second) = keys;
        let result = match self {
            Self::Jump => return PositionResult::Offset(resolve(first)),
            Self::Compare => return PositionResult::Order(first.cmp(&second)),
            Self::Same => first == second,
            Self::Changed => first != second,
            Self::Before => first < second,
            Self::After => first > second,
            Self::AtOrBefore => first <= second,
            Self::AtOrAfter => first >= second,
        };
        PositionResult::Predicate(result)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PositionResult {
    Offset(u32),
    Order(Ordering),
    Predicate(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpanAction {
    Reveal,
    Width,
    PaintOverlap,
    OverlapWidth,
    MergeDamage,
    MergedWidth,
}

impl SpanAction {
    const ALL: [Self; 6] = [
        Self::Reveal,
        Self::Width,
        Self::PaintOverlap,
        Self::OverlapWidth,
        Self::MergeDamage,
        Self::MergedWidth,
    ];

    fn texist<S: TextSpan>(self, model: &mut Model, first: S, second: S) -> SpanResult
    where
        Model: SpanResolution<S, ByteUnit> + SpanOperations<S, ByteUnit>,
    {
        match self {
            Self::Reveal => SpanResult::Bounds(Some(endpoints(model.resolve_span(first)))),
            Self::Width => SpanResult::Width(model.resolve_span_size(first).raw),
            Self::PaintOverlap => {
                SpanResult::Bounds(model.resolve_intersection(first, second).map(endpoints))
            }
            Self::OverlapWidth => SpanResult::Width(model.intersection_size(first, second).raw),
            Self::MergeDamage => {
                SpanResult::Bounds(model.resolve_union(first, second).map(endpoints))
            }
            Self::MergedWidth => SpanResult::Width(model.union_size(first, second).raw),
        }
    }

    // One coordinate space per request. For same-origin spans this can be the
    // local offsets, so width-only requests never need a document coordinate.
    fn core(
        self,
        first: Endpoints,
        second: impl FnOnce() -> Endpoints,
        origin: impl FnOnce() -> u32,
    ) -> SpanResult {
        let width = |(start, end): Endpoints| start.abs_diff(end);
        let result = match self {
            Self::Reveal => Some(first),
            Self::Width => return SpanResult::Width(width(first)),
            Self::PaintOverlap | Self::OverlapWidth => intersection(first, second()),
            Self::MergeDamage | Self::MergedWidth => union(first, second()),
        };
        if matches!(self, Self::OverlapWidth | Self::MergedWidth) {
            SpanResult::Width(result.map_or(0, width))
        } else {
            SpanResult::Bounds(result.map(|(start, end)| {
                let origin = origin();
                (origin + start, origin + end)
            }))
        }
    }
}

// The viewport's two line blocks overlap. Their row order identifies
// the result endpoints before either implementation asks for offsets.
fn line_block_result(action: SpanAction, row: u32, resolve: impl Fn(u32) -> u32) -> SpanResult {
    let (start, end) = match action {
        SpanAction::Reveal | SpanAction::Width => (row, row + 2),
        SpanAction::PaintOverlap | SpanAction::OverlapWidth => (row + 1, row + 2),
        SpanAction::MergeDamage | SpanAction::MergedWidth => (row, row + 3),
    };
    let bounds = (resolve(start), resolve(end));
    match action {
        SpanAction::Width | SpanAction::OverlapWidth | SpanAction::MergedWidth => {
            SpanResult::Width(bounds.0.abs_diff(bounds.1))
        }
        _ => SpanResult::Bounds(Some(bounds)),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SpanResult {
    Bounds(Option<Endpoints>),
    Width(u32),
}

fn normalized((start, end): Endpoints) -> Endpoints {
    (start.min(end), start.max(end))
}

fn intersection(first: Endpoints, second: Endpoints) -> Option<Endpoints> {
    let (a, b) = normalized(first);
    let (c, d) = normalized(second);
    let (start, end) = (a.max(c), b.min(d));
    (start < end).then_some((start, end))
}

fn union(first: Endpoints, second: Endpoints) -> Option<Endpoints> {
    let (a, b) = normalized(first);
    let (c, d) = normalized(second);
    match (a == b, c == d) {
        (true, true) => Some((a.min(c), a.min(c))),
        (true, false) => Some((c, d)),
        (false, true) => Some((a, b)),
        (false, false) => (a.max(c) <= b.min(d)).then_some((a.min(c), b.max(d))),
    }
}

fn position_case<P: TextPosition, K: Ord>(
    group: Option<&mut Group<'_>>,
    label: &str,
    model: &mut Model,
    inputs: impl Iterator<Item = (P, P, K, K)>,
    resolve: impl Fn(K) -> u32,
) where
    Model: PositionResolution<P, ByteUnit> + PositionOperations<P>,
    K: Clone,
{
    let inputs: Vec<_> = inputs.collect();
    for (first, second, left, right) in &inputs {
        for action in PositionAction::ALL {
            assert_eq!(
                action.texist(model, first.clone(), second.clone()),
                action.core((left.clone(), right.clone()), &resolve),
                "{label}/{action:?}",
            );
        }
    }
    let Some(group) = group else { return };
    let mut results = Vec::with_capacity(inputs.len());
    group.bench_function(BenchmarkId::new(label, "texist"), |b| {
        b.iter(|| {
            results.clear();
            for (index, (first, second, _, _)) in black_box(&inputs).iter().enumerate() {
                let action = PositionAction::ALL[index % PositionAction::ALL.len()];
                results.push(action.texist(model, first.clone(), second.clone()));
            }
            black_box(&results);
        });
    });
    group.bench_function(BenchmarkId::new(label, "editor_core"), |b| {
        b.iter(|| {
            results.clear();
            for (index, (_, _, left, right)) in black_box(&inputs).iter().enumerate() {
                let action = PositionAction::ALL[index % PositionAction::ALL.len()];
                results.push(action.core((left.clone(), right.clone()), &resolve));
            }
            black_box(&results);
        });
    });
}

fn span_case<S: TextSpan, C>(
    group: Option<&mut Group<'_>>,
    label: &str,
    model: &mut Model,
    inputs: impl Iterator<Item = (S, S, C)>,
    core: impl Fn(SpanAction, &C) -> SpanResult,
) where
    Model: SpanResolution<S, ByteUnit> + SpanOperations<S, ByteUnit>,
{
    let inputs: Vec<_> = inputs.collect();
    for (first, second, coordinates) in &inputs {
        for action in SpanAction::ALL {
            assert_eq!(
                action.texist(model, first.clone(), second.clone()),
                core(action, coordinates),
                "{label}/{action:?}",
            );
        }
    }
    let Some(group) = group else { return };
    let mut results = Vec::with_capacity(inputs.len());
    group.bench_function(BenchmarkId::new(label, "texist"), |b| {
        b.iter(|| {
            results.clear();
            for (index, (first, second, _)) in black_box(&inputs).iter().enumerate() {
                let action = SpanAction::ALL[index % SpanAction::ALL.len()];
                results.push(action.texist(model, first.clone(), second.clone()));
            }
            black_box(&results);
        });
    });
    group.bench_function(BenchmarkId::new(label, "editor_core"), |b| {
        b.iter(|| {
            results.clear();
            for (index, (_, _, coordinates)) in black_box(&inputs).iter().enumerate() {
                let action = SpanAction::ALL[index % SpanAction::ALL.len()];
                results.push(core(action, coordinates));
            }
            black_box(&results);
        });
    });
}

pub fn bench(mut criterion: Option<&mut Criterion>, name: &str, doc: &Document) {
    let positions = doc.outline_positions();
    let mut model = Model::with_root(StructuralSegment2D::from(doc.text.as_str()));
    let marks = texist_marks(&mut model, &positions);
    let core = core_marks(&positions, AnchorBias::Right);
    let lines = LineIndex::from_text(&doc.text);
    let line_offset =
        |row: u32, column: usize| lines.position_to_char_offset(row as usize, column) as u32;

    // Two adjacent viewport-sized sections of source. Compare adjacent
    // outline entries, or two endpoints in the same visible function.
    let first = doc.functions.len() / 2 - 8;
    let visible = first..first + 16;

    let mut group = criterion
        .as_deref_mut()
        .map(|c| c.benchmark_group(format!("viewport_positions/{name}")));
    macro_rules! positions {
        ($label:literal, |$i:ident| $inputs:expr, $resolve:expr) => {
            position_case(
                group.as_mut(),
                $label,
                &mut model,
                visible.clone().map(|$i| $inputs),
                $resolve,
            );
        };
    }
    positions!(
        "outline_anchor",
        |i| {
            let start = 2 * i;
            let (left, right) = match i % 3 {
                0 => (start, start),
                1 => (start, start + 1),
                _ => (start + 1, start),
            };
            (
                marks[left],
                marks[right],
                core[left].offset as u32,
                core[right].offset as u32,
            )
        },
        |at| at
    );
    positions!(
        "parser_offset",
        |i| {
            let a = doc.functions[i].start;
            let b = doc.functions[i].caret;
            (Position::new(a), Position::new(b), a, b)
        },
        |at| at
    );
    positions!(
        "symbol_column_from_anchor",
        |i| {
            let start = 2 * i;
            let offsets = (3, 7 + (i % 3) as i32);
            let base = core[start].offset as u32;
            (
                extent(marks[start], offsets.0),
                extent(marks[start], offsets.1),
                (offsets.0, base),
                (offsets.1, base),
            )
        },
        |(offset, base): (i32, u32)| base.checked_add_signed(offset).unwrap()
    );
    positions!(
        "symbol_column_from_offset",
        |i| {
            let a = doc.functions[i].start;
            let offsets = (3, 7 + (i % 3) as i32);
            (
                extent(Position::new(a), offsets.0),
                extent(Position::new(a), offsets.1),
                (offsets.0, a),
                (offsets.1, a),
            )
        },
        |(offset, base): (i32, u32)| base.checked_add_signed(offset).unwrap()
    );
    positions!(
        "line_starts",
        |i| {
            let (a, b) = (doc.functions[i].row, doc.functions[i + 1].row);
            (Row::new(a).start(), Row::new(b).start(), a, b)
        },
        |row| line_offset(row, 0)
    );
    positions!(
        "line_ends",
        |i| {
            let (a, b) = (doc.functions[i].row, doc.functions[i + 1].row);
            (Row::new(a).end(), Row::new(b).end(), a, b)
        },
        |row| line_offset(row, usize::MAX)
    );
    positions!(
        "diagnostic_points",
        |i| {
            let row = doc.functions[i].row;
            let (a, b) = (3, 7 + i % 3);
            (
                Point::new(Row::new(row), a as u32),
                Point::new(Row::new(row), b as u32),
                (row, a),
                (row, b),
            )
        },
        |(row, col)| line_offset(row, col)
    );
    drop(group);

    let mut group = criterion.map(|c| c.benchmark_group(format!("viewport_spans/{name}")));
    macro_rules! spans {
        ($label:literal, |$i:ident| $inputs:expr, $core:expr) => {
            span_case(
                group.as_mut(),
                $label,
                &mut model,
                visible.clone().map(|$i| $inputs),
                $core,
            );
        };
    }
    let absolute = |action: SpanAction, &(first, second): &(Endpoints, Endpoints)| {
        action.core(first, || second, || 0)
    };
    let relative = |action: SpanAction, &(first, second, at): &(Endpoints, Endpoints, u32)| {
        action.core(first, || second, || at)
    };
    let outline = |i: usize| {
        let a = 2 * i;
        let b = if i % 3 == 0 { a + 2 } else { a };
        ((a, a + 1), (b, b + 1))
    };
    let offsets = |(a, b): (usize, usize)| (core[a].offset as u32, core[b].offset as u32);
    spans!(
        "outline_anchor_bounds",
        |i| {
            let (a, b) = outline(i);
            (
                BoundsSpan::new(marks[a.0], marks[a.1]),
                BoundsSpan::new(marks[b.0], marks[b.1]),
                (offsets(a), offsets(b)),
            )
        },
        absolute
    );
    let pairs: Vec<_> = marks
        .chunks_exact(2)
        .skip(first)
        .take(17)
        .map(|m| model.create_pair(BoundsSpan::new(m[0], m[1]), PairAffinity::Outer))
        .collect();
    spans!(
        "fold_pairs",
        |i| {
            let (a, b) = outline(i);
            (pairs[i - first], pairs[b.0 / 2 - first], (a, b))
        },
        |action: SpanAction, &(a, b)| action.core(offsets(a), || offsets(b), || 0)
    );
    spans!(
        "parser_bounds",
        |i| {
            let start = doc.functions[i].start;
            let caret = doc.functions[i].caret;
            let a = (start + 3, caret);
            let b = (start + 7, doc.functions[i].end);
            (
                BoundsSpan::new(Position::new(a.0), Position::new(a.1)),
                BoundsSpan::new(Position::new(b.0), Position::new(b.1)),
                (a, b),
            )
        },
        absolute
    );

    let columns = |i: usize| (6 + (i % 3) as u32, 8 + (i % 5) as u32);
    spans!(
        "selection_extent_anchor",
        |i| {
            let (a, b) = columns(i);
            let base = marks[2 * i];
            (
                extent(base, a as i32),
                extent(base, b as i32),
                ((0, a), (0, b), core[2 * i].offset as u32),
            )
        },
        relative
    );
    spans!(
        "selection_extent_offset",
        |i| {
            let (a, b) = columns(i);
            let at = doc.functions[i].start;
            (
                extent(Position::new(at), a as i32),
                extent(Position::new(at), b as i32),
                ((0, a), (0, b), at),
            )
        },
        relative
    );
    spans!(
        "highlight_window_anchor",
        |i| {
            let (a, b) = columns(i);
            let base = marks[2 * i];
            (
                window(base, 3, a as i32),
                window(base, 5, b as i32),
                ((3, a), (5, b), core[2 * i].offset as u32),
            )
        },
        relative
    );
    spans!(
        "highlight_window_offset",
        |i| {
            let (a, b) = columns(i);
            let at = doc.functions[i].start;
            (
                window(Position::new(at), 3, a as i32),
                window(Position::new(at), 5, b as i32),
                ((3, a), (5, b), at),
            )
        },
        relative
    );
    spans!(
        "token_bounds_from_anchor",
        |i| {
            let (a, b) = columns(i);
            let base = marks[2 * i];
            (
                BoundsSpan::new(extent(base, 3), extent(base, a as i32)),
                BoundsSpan::new(extent(base, 5), extent(base, b as i32)),
                ((3, a), (5, b), core[2 * i].offset as u32),
            )
        },
        relative
    );
    spans!(
        "token_bounds_from_offset",
        |i| {
            let (a, b) = columns(i);
            let at = doc.functions[i].start;
            let base = Position::new(at);
            (
                BoundsSpan::new(extent(base, 3), extent(base, a as i32)),
                BoundsSpan::new(extent(base, 5), extent(base, b as i32)),
                ((3, a), (5, b), at),
            )
        },
        relative
    );

    spans!(
        "whole_rows",
        |i| {
            let row = doc.functions[i].row;
            let next = row + u32::from(i % 3 == 0);
            (Row::new(row), Row::new(next), (row, next))
        },
        |action: SpanAction, &(a, b)| {
            let row = |row| (line_offset(row, 0), line_offset(row, usize::MAX));
            if a != b {
                match action {
                    SpanAction::PaintOverlap | SpanAction::MergeDamage => {
                        return SpanResult::Bounds(None);
                    }
                    SpanAction::OverlapWidth | SpanAction::MergedWidth => {
                        return SpanResult::Width(0);
                    }
                    _ => {}
                }
            }
            let first = row(a);
            action.core(first, || first, || 0)
        }
    );
    spans!(
        "line_prefixes",
        |i| {
            let row = doc.functions[i].row;
            let (a, b) = columns(i);
            (
                Point::new(Row::new(row), a),
                Point::new(Row::new(row), b),
                (row, a, b),
            )
        },
        |action: SpanAction, &(row, a, b)| action.core((0, a), || (0, b), || line_offset(row, 0))
    );
    spans!(
        "line_start_bounds",
        |i| {
            let row = doc.functions[i].row;
            let start = |row| Row::new(row).start();
            (
                BoundsSpan::new(start(row), start(row + 2)),
                BoundsSpan::new(start(row + 1), start(row + 3)),
                row,
            )
        },
        |action: SpanAction, &row| line_block_result(action, row, |row| line_offset(row, 0))
    );
    spans!(
        "line_end_bounds",
        |i| {
            let row = doc.functions[i].row;
            let end = |row| Row::new(row).end();
            (
                BoundsSpan::new(end(row), end(row + 2)),
                BoundsSpan::new(end(row + 1), end(row + 3)),
                row,
            )
        },
        |action: SpanAction, &row| line_block_result(action, row, |row| line_offset(
            row,
            usize::MAX
        ))
    );
    spans!(
        "diagnostic_point_bounds",
        |i| {
            let row = doc.functions[i].row;
            let (a, b) = columns(i);
            let point = |col| Point::new(Row::new(row), col);
            (
                BoundsSpan::new(point(3), point(a)),
                BoundsSpan::new(point(5), point(b)),
                (row, a, b),
            )
        },
        |action: SpanAction, &(row, a, b)| action.core((3, a), || (5, b), || line_offset(row, 0))
    );
}
