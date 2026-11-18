//! Clip diagnostics to wrapped rows of a localization file.

use std::{fmt::Write, hint::black_box};

use criterion::Criterion;
use editor_core::LineIndex;
use texist::{
    bst::{LineLookup, SizeIn},
    model::{
        AbsolutePosition, BoundsSpan, Point, Row,
        anchor::SpanOperations,
        unit::{CharUnit, TextUnit, Utf16Unit},
    },
    rope::{RopeBST2D, RopeSegment2D, RopeSegmentSummary2D},
};

use super::fixture::texist_marks;

struct Columns<U: TextUnit> {
    diagnostic: BoundsSpan<Point<U>>,
    segment: BoundsSpan<Point<U>>,
}

type Clip = Option<(u32, u32)>;

fn clip_texist<U: TextUnit>(model: &mut RopeBST2D, input: &Columns<U>) -> Clip
where
    RopeBST2D: SpanOperations<BoundsSpan<Point<U>>, U>,
{
    let bounds: BoundsSpan<AbsolutePosition<U>> =
        model.resolve_intersection(input.diagnostic.clone(), input.segment.clone())?;
    Some((bounds.start.raw, bounds.end.raw))
}

// The diagnostics and the wrapped segment belong to the same row. Clip in
// line-relative coordinates, loading the global row start only for a hit.
fn clip_columns<U: TextUnit>(input: &Columns<U>, line_start: impl FnOnce(u32) -> u32) -> Clip {
    let start = input.diagnostic.start.col.max(input.segment.start.col);
    let end = input.diagnostic.end.col.min(input.segment.end.col);
    (start < end).then(|| {
        let line_start = line_start(input.diagnostic.start.row.get());
        (line_start + start, line_start + end)
    })
}

fn diagnostic_case<U: TextUnit>(
    criterion: Option<&mut Criterion>,
    name: &str,
    editor_core_lane: &str,
    model: &mut RopeBST2D,
    requests: &[Columns<U>],
    line_start: impl Fn(u32) -> u32,
    reference: impl Fn(u32) -> u32,
) where
    RopeBST2D: SpanOperations<BoundsSpan<Point<U>>, U>,
    RopeSegment2D: LineLookup<U>,
    RopeSegmentSummary2D: SizeIn<U>,
{
    let first = requests.first().unwrap().diagnostic.start.row.get();
    let last = requests.last().unwrap().diagnostic.start.row.get();
    let mut row_starts = Vec::with_capacity(requests.len() + 1);
    let clip_window = |model: &RopeBST2D,
                       requests: &[Columns<U>],
                       row_starts: &mut Vec<u32>,
                       clips: &mut Vec<Clip>| {
        row_starts.clear();
        // Include the following row start to validate every column.
        model.visit_row_starts(first..last + 2, |start: AbsolutePosition<U>| {
            row_starts.push(start.raw)
        });
        for request in requests {
            let index = (request.diagnostic.start.row.get() - first) as usize;
            let start = row_starts[index];
            let width = row_starts[index + 1] - start - 1;
            let max = request.diagnostic.end.col.max(request.segment.end.col);
            assert!(max <= width, "column is out of bounds");
            clips.push(clip_columns(request, |_| start));
        }
    };
    let mut expected_clips = Vec::with_capacity(requests.len());
    clip_window(model, requests, &mut row_starts, &mut expected_clips);
    for (request, window_clip) in requests.iter().zip(expected_clips) {
        let expected = clip_columns(request, &reference);
        assert_eq!(window_clip, expected);
        assert_eq!(clip_columns(request, &line_start), expected);
        assert_eq!(clip_texist(model, request), expected);
    }
    let Some(criterion) = criterion else { return };
    let mut group = criterion.benchmark_group(name);
    let mut clips = Vec::with_capacity(requests.len());
    group.bench_function("texist_rope", |b| {
        b.iter(|| {
            clips.clear();
            clips.extend(
                black_box(requests)
                    .iter()
                    .map(|request| clip_texist(model, request)),
            );
            black_box(&clips);
        });
    });
    group.bench_function("texist_row_window", |b| {
        b.iter(|| {
            clips.clear();
            clip_window(model, black_box(requests), &mut row_starts, &mut clips);
            black_box(&clips);
        });
    });
    group.bench_function("texist_cached_row_window", |b| {
        b.iter(|| {
            clips.clear();
            let starts = black_box(&row_starts);
            clips.extend(
                black_box(requests)
                    .iter()
                    .map(|request| clip_columns(request, |row| starts[(row - first) as usize])),
            );
            black_box(&clips);
        });
    });
    group.bench_function(editor_core_lane, |b| {
        b.iter(|| {
            clips.clear();
            clips.extend(
                black_box(requests)
                    .iter()
                    .map(|request| clip_columns(request, &line_start)),
            );
            black_box(&clips);
        });
    });
}

pub fn bench(mut criterion: Option<&mut Criterion>) {
    let mut text = String::new();
    let mut row_bytes = Vec::new();
    let mut utf16_starts = Vec::new();
    let mut utf16_end = 0;
    let mut scalar = Vec::new();
    let mut utf16 = Vec::new();
    for i in 0..480 {
        row_bytes.push(text.len() as u32);
        utf16_starts.push(utf16_end);
        let value = ["İstanbul 🌉", "東京 🗼", "München 🚆", "القاهرة 🌙"][i % 4];
        let prefix = format!("city_{i} = \"{value} ");
        let placeholder = ["{region_code}", "{name}", "{city_id}"][i % 3];
        let line_start = text.len();
        writeln!(text, "{prefix}{placeholder} — online\"").unwrap();
        utf16_end += text[line_start..].encode_utf16().count() as u32;
        if (225..249).contains(&i) {
            // Horizontal clipping of an unknown placeholder diagnostic. Rows
            // in the viewport have different text and code-unit widths.
            let row = Row::new(i as u32);
            let wrapping = [
                prefix.len() - 1,
                prefix.len() + 3,
                prefix.len() + placeholder.len() + 1,
            ][i % 3];
            let line = &text[line_start..];
            let columns = |count: fn(&str) -> usize| {
                [
                    wrapping,
                    line.len() - 1,
                    prefix.len(),
                    prefix.len() + placeholder.len(),
                ]
                .map(|end| count(&line[..end]) as u32)
            };
            let [wrap, end, from, to] = columns(|text| text.chars().count());
            let point = |col| Point::<CharUnit>::new(row, col);
            scalar.push(Columns {
                diagnostic: BoundsSpan::new(point(from), point(to)),
                segment: BoundsSpan::new(point(wrap), point(end)),
            });
            let [wrap, end, from, to] = columns(|text| text.encode_utf16().count());
            let point = |col| Point::<Utf16Unit>::new(row, col);
            utf16.push(Columns {
                diagnostic: BoundsSpan::new(point(from), point(to)),
                segment: BoundsSpan::new(point(wrap), point(end)),
            });
        }
    }

    let mut model = RopeBST2D::from_text(text.as_str());
    // Retain bookmarks at section starts, like a localization editor's outline.
    let bookmarks: Vec<_> = row_bytes.iter().copied().step_by(12).collect();
    let _anchors = texist_marks(&mut model, &bookmarks);
    let lines = LineIndex::from_text(&text);
    diagnostic_case(
        criterion.as_deref_mut(),
        "clip_unicode_diagnostics/scalars",
        "editor_core_line_index",
        &mut model,
        &scalar,
        |row| lines.position_to_char_offset(row as usize, 0) as u32,
        |row| text[..row_bytes[row as usize] as usize].chars().count() as u32,
    );
    diagnostic_case(
        criterion,
        "clip_unicode_diagnostics/utf16",
        "editor_core_cached_row_starts",
        &mut model,
        &utf16,
        |row| utf16_starts[row as usize],
        |row| {
            text[..row_bytes[row as usize] as usize]
                .encode_utf16()
                .count() as u32
        },
    );
}
