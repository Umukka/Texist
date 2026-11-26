//! Text storage and queries with no application anchors or editor replay.

#[path = "editor_session/cases.rs"]
mod cases;
mod memory;
#[allow(dead_code)]
#[path = "editor_session/trace.rs"]
mod trace;

use std::{hint::black_box, ops::Range, time::Duration};

use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, PlottingBackend, Throughput,
    measurement::WallTime,
};
use editor_core::LineIndex;
use ropey::Rope;
use texist::{
    backends::{AdaptiveSumTreeRope2D, FixedSumTreeRope2D, RopeBst2D, RopeFenwick2D},
    model::{
        AbsolutePosition, BoundsSpan, EditText, LoadFromReader, PositionSliceBatch, ReadTextSpan,
        TextEdit, TextEditBatch, unit::CharUnit,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Policy {
    None,
    Frame,
    Persistent,
}

trait Backend: Sized {
    const NAME: &'static str;

    fn new(text: &str) -> Self;
    fn load_for_read_comparison(text: &str) -> (&'static str, Self) {
        ("from_text", Self::new(text))
    }
    fn replace(&mut self, range: Range<usize>, text: &str) -> Box<str>;
    fn replace_batch(&mut self, ranges: &[Range<usize>], text: &str) -> Vec<Box<str>>;
    fn read(&self, range: Range<usize>) -> String;
    fn row_starts(&self, rows: Range<usize>, out: &mut Vec<usize>);
}

fn span(range: Range<usize>) -> BoundsSpan<AbsolutePosition<CharUnit>> {
    BoundsSpan::new(
        AbsolutePosition::new(range.start as u32),
        AbsolutePosition::new(range.end as u32),
    )
}

macro_rules! texist_backend {
    ($rope:ty, $name:literal) => {
        impl Backend for $rope {
            const NAME: &'static str = $name;

            fn new(text: &str) -> Self {
                Self::from_text(text)
            }

            fn load_for_read_comparison(text: &str) -> (&'static str, Self) {
                (
                    "from_reader",
                    Self::try_from_reader(text.as_bytes()).unwrap(),
                )
            }

            fn replace(&mut self, range: Range<usize>, text: &str) -> Box<str> {
                self.apply_edit(TextEdit::new(
                    CharUnit::position(range.start as u32),
                    CharUnit::offset(i32::try_from(range.len()).expect("edit width fits i32")),
                    text,
                ))
            }

            fn replace_batch(&mut self, ranges: &[Range<usize>], text: &str) -> Vec<Box<str>> {
                let width = ranges[0].len();
                debug_assert!(ranges.iter().all(|range| range.len() == width));
                let starts = ranges
                    .iter()
                    .map(|range| CharUnit::position(range.start as u32))
                    .collect::<Box<[_]>>();
                let starts = PositionSliceBatch::new(&starts);
                self.apply_batch(TextEditBatch::new(
                    &starts,
                    CharUnit::offset(i32::try_from(width).expect("edit width fits i32")),
                    text,
                ))
            }

            fn read(&self, range: Range<usize>) -> String {
                self.read_span(span(range))
            }

            fn row_starts(&self, rows: Range<usize>, out: &mut Vec<usize>) {
                self.visit_row_starts::<CharUnit>(rows.start as u32..rows.end as u32, |p| {
                    out.push(p.raw as usize);
                });
            }
        }
    };
}

texist_backend!(AdaptiveSumTreeRope2D, "texist_adaptive_sumtree_rope");
texist_backend!(FixedSumTreeRope2D, "texist_fixed_sumtree_rope");
texist_backend!(RopeFenwick2D, "texist_rope_fenwick");
texist_backend!(RopeBst2D, "texist_rope_bst");

impl Backend for LineIndex {
    const NAME: &'static str = "editor_core_line_index";

    fn new(text: &str) -> Self {
        Self::from_text(text)
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> Box<str> {
        let deleted = self.get_range(range.start, range.len()).into_boxed_str();
        if !range.is_empty() {
            self.delete(range.start, range.len());
        }
        if !text.is_empty() {
            self.insert(range.start, text);
        }
        deleted
    }

    fn replace_batch(&mut self, ranges: &[Range<usize>], text: &str) -> Vec<Box<str>> {
        let deleted = ranges
            .iter()
            .map(|range| self.get_range(range.start, range.len()).into_boxed_str())
            .collect::<Vec<_>>();
        for range in ranges.iter().rev() {
            if !range.is_empty() {
                self.delete(range.start, range.len());
            }
            if !text.is_empty() {
                self.insert(range.start, text);
            }
        }
        deleted
    }

    fn read(&self, range: Range<usize>) -> String {
        self.get_range(range.start, range.len())
    }

    fn row_starts(&self, rows: Range<usize>, out: &mut Vec<usize>) {
        out.extend(rows.map(|row| self.position_to_char_offset(row, 0)));
    }
}

impl Backend for Rope {
    const NAME: &'static str = "ropey";

    fn new(text: &str) -> Self {
        Self::from_str(text)
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> Box<str> {
        let deleted = self.slice(range.clone()).to_string().into_boxed_str();
        if !range.is_empty() {
            self.remove(range.clone());
        }
        if !text.is_empty() {
            self.insert(range.start, text);
        }
        deleted
    }

    fn replace_batch(&mut self, ranges: &[Range<usize>], text: &str) -> Vec<Box<str>> {
        let deleted = ranges
            .iter()
            .map(|range| self.slice(range.clone()).to_string().into_boxed_str())
            .collect::<Vec<_>>();
        for range in ranges.iter().rev() {
            if !range.is_empty() {
                self.remove(range.clone());
            }
            if !text.is_empty() {
                self.insert(range.start, text);
            }
        }
        deleted
    }

    fn read(&self, range: Range<usize>) -> String {
        self.slice(range).into()
    }

    fn row_starts(&self, rows: Range<usize>, out: &mut Vec<usize>) {
        out.extend(rows.map(|row| self.line_to_char(row)));
    }
}

struct SessionEdit<'a> {
    ranges: Box<[Range<usize>]>,
    text: &'a str,
}

struct EditTrace<'a> {
    edits: Vec<SessionEdit<'a>>,
    expected: String,
    final_chars: usize,
}

fn edit_trace(trace: &trace::Trace) -> EditTrace<'_> {
    let mut edits = Vec::new();
    let mut expected = trace.text.clone();
    for action in &trace.actions {
        if let trace::Action::Edit {
            edits: changes,
            text,
            ..
        } = action
        {
            for change in changes.iter().rev() {
                expected.replace_range(change.bytes.clone(), text);
            }
            edits.push(SessionEdit {
                ranges: changes.iter().map(|change| change.chars.clone()).collect(),
                text,
            });
        }
    }
    let final_chars = expected.chars().count();
    EditTrace {
        edits,
        expected,
        final_chars,
    }
}

fn byte_offset(text: &str, scalar: usize) -> usize {
    text.char_indices()
        .nth(scalar)
        .map_or(text.len(), |(byte, _)| byte)
}

fn replay<B: Backend>(rope: &mut B, edits: &[SessionEdit<'_>]) {
    for edit in edits {
        match edit.ranges.as_ref() {
            [] => {}
            [range] => {
                black_box(rope.replace(range.clone(), edit.text));
            }
            ranges => {
                black_box(rope.replace_batch(ranges, edit.text));
            }
        }
    }
}

fn bench_edits<B: Backend>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    source: &str,
    trace: &EditTrace<'_>,
) {
    let mut rope = B::new(source);
    replay(&mut rope, &trace.edits);
    assert_eq!(
        rope.read(0..trace.final_chars),
        trace.expected,
        "{} edit replay",
        B::NAME
    );

    group.bench_function(BenchmarkId::from_parameter(B::NAME), |b| {
        b.iter_batched_ref(
            || B::new(source),
            |rope| {
                replay(rope, black_box(&trace.edits));
                black_box(rope);
            },
            BatchSize::PerIteration,
        );
    });
}

fn profile_memory<B: Backend>(case: &str, source: &str, trace: &EditTrace<'_>) {
    memory::profile(
        &format!("editor-session-rope-only/{case}"),
        B::NAME,
        || B::new(source),
        |rope| replay(rope, &trace.edits),
    );
}

fn bench_rows<B: Backend>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    source: &str,
    windows: &[Range<usize>],
    starts: &[usize],
) {
    let rope = B::new(source);
    let mut out = Vec::with_capacity(ROWS_PER_WINDOW);
    for window in windows {
        out.clear();
        rope.row_starts(window.clone(), &mut out);
        assert_eq!(out, starts[window.clone()], "{} row starts", B::NAME);
    }
    group.bench_function(BenchmarkId::from_parameter(B::NAME), |b| {
        b.iter(|| {
            for rows in black_box(windows) {
                out.clear();
                rope.row_starts(rows.clone(), &mut out);
                black_box(&out);
            }
        });
    });
}

fn bench_reads<B: Backend>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    source: &str,
    ranges: &[(Range<usize>, Range<usize>)],
) {
    let rope = B::new(source);
    for (scalars, bytes) in ranges {
        assert_eq!(
            rope.read(scalars.clone()),
            source[bytes.clone()],
            "{} range read",
            B::NAME
        );
    }
    group.bench_function(BenchmarkId::from_parameter(B::NAME), |b| {
        b.iter(|| {
            for (scalars, _) in black_box(ranges) {
                black_box(rope.read(scalars.clone()));
            }
        });
    });
}

macro_rules! rope_backends {
    ($apply:ident $(, $args:tt)*) => {
        $apply!([RopeBst2D, AdaptiveSumTreeRope2D, FixedSumTreeRope2D, RopeFenwick2D, LineIndex, Rope] $(, $args)*)
    };
}

macro_rules! run_selected {
    ([$($backend:ty),+], $bench:ident, $args:tt) => {
        $(if backend_selected(<$backend>::NAME) {
            run_selected!(@call $backend, $bench, $args);
        })+
    };
    (@call $backend:ty, $bench:ident, ($($arg:expr),+)) => {
        $bench::<$backend>($($arg),+)
    };
}

macro_rules! bench_backends {
    ($bench:ident $args:tt) => {
        rope_backends!(run_selected, $bench, $args)
    };
}

macro_rules! backend_names {
    ([$($backend:ty),+]) => {
        [$(<$backend>::NAME),+]
    };
}

fn backend_selected(name: &str) -> bool {
    std::env::var("TEXIST_PERF_BACKEND").map_or(true, |selected| selected == name)
}

const ROWS_PER_WINDOW: usize = 60;

struct Queries {
    windows: [Range<usize>; 32],
    reads: [Range<usize>; 64],
}

impl Queries {
    fn new(lines: usize, chars: usize) -> Self {
        Self {
            windows: std::array::from_fn(|i| {
                let start = i * (lines - ROWS_PER_WINDOW) / 31;
                start..start + ROWS_PER_WINDOW
            }),
            reads: std::array::from_fn(|i| {
                let start = i * (chars - 2048) / 63;
                start..start + [64, 256, 2048][i % 3]
            }),
        }
    }
}

fn profile_document<B: Backend>(source: &str, case: &str, queries: &Queries) {
    memory::profile(
        &format!("editor-session-rope-only/row_starts/{case}"),
        B::NAME,
        || (B::new(source), Vec::with_capacity(ROWS_PER_WINDOW)),
        |(rope, out)| {
            for rows in &queries.windows {
                out.clear();
                rope.row_starts(rows.clone(), out);
                black_box(&out);
            }
        },
    );
    memory::profile(
        &format!("editor-session-rope-only/range_reads/{case}"),
        B::NAME,
        || B::new(source),
        |rope| {
            for range in &queries.reads {
                black_box(rope.read(range.clone()));
            }
        },
    );
}

fn bench_document(c: &mut Criterion, trace: &trace::Trace, case: &str, queries: &Queries) {
    let source = trace.text.as_str();
    let starts: Vec<_> = std::iter::once(0)
        .chain(
            source
                .chars()
                .enumerate()
                .filter_map(|(i, ch)| (ch == '\n').then_some(i + 1)),
        )
        .collect();
    assert_eq!(starts.len(), trace.lines, "fixture line count");
    let mut group = c.benchmark_group(format!("editor-session-rope-only/row_starts/{case}"));
    group.throughput(Throughput::Elements(
        (queries.windows.len() * ROWS_PER_WINDOW) as u64,
    ));
    bench_backends!(bench_rows(&mut group, source, &queries.windows, &starts));
    group.finish();

    let ranges: Vec<_> = queries
        .reads
        .iter()
        .map(|range| {
            (
                range.clone(),
                byte_offset(source, range.start)..byte_offset(source, range.end),
            )
        })
        .collect();
    let mut group = c.benchmark_group(format!("editor-session-rope-only/range_reads/{case}"));
    group.throughput(Throughput::Elements(ranges.len() as u64));
    bench_backends!(bench_reads(&mut group, source, &ranges));
}

fn bench_paste_reads<B: Backend>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    paste: &str,
    source: &str,
    ranges: &[Range<usize>],
) {
    let (loaded_label, loaded) = B::load_for_read_comparison(source);
    let mut pasted = B::new("[]");
    assert!(pasted.replace(1..1, paste).is_empty());
    let end = source.chars().count();
    assert_eq!(pasted.read(0..end), source, "{}", B::NAME);
    for (layout, rope) in [(loaded_label, &loaded), ("after_paste", &pasted)] {
        group.bench_function(BenchmarkId::new(B::NAME, layout), |b| {
            b.iter(|| {
                for range in black_box(ranges) {
                    black_box(rope.read(range.clone()));
                }
            });
        });
    }
}

fn main() {
    let memory_only = std::env::args().any(|arg| arg == "--profile-memory");
    if let Ok(selected) = std::env::var("TEXIST_PERF_BACKEND") {
        assert!(
            rope_backends!(backend_names).contains(&selected.as_str()),
            "unknown TEXIST_PERF_BACKEND"
        );
        assert!(!memory_only, "TEXIST_PERF_BACKEND cannot profile memory");
    }
    let mut criterion = (!memory_only).then(|| {
        Criterion::default()
            .plotting_backend(PlottingBackend::Plotters)
            .sample_size(10)
            .warm_up_time(Duration::from_secs(1))
            .measurement_time(Duration::from_secs(3))
            .configure_from_args()
    });

    let traces: Vec<_> = cases::cases()
        .into_iter()
        .filter(|case| {
            matches!(
                case.name,
                "coding_small"
                    | "coding_medium_persistent"
                    | "structural_medium"
                    | "navigation_large"
            )
        })
        .map(|case| (case, trace::build(case, 60)))
        .collect();
    for (case, trace) in &traces {
        let edits = edit_trace(trace);
        if let Some(criterion) = &mut criterion {
            let mut group =
                criterion.benchmark_group(format!("editor-session-rope-only/{}", case.name));
            group.throughput(Throughput::Elements(edits.edits.len() as u64));
            bench_backends!(bench_edits(&mut group, &trace.text, &edits));
            group.finish();
        } else {
            bench_backends!(profile_memory(case.name, &trace.text, &edits));
        }
    }
    for name in ["coding_small", "structural_medium", "navigation_large"] {
        let (case, trace) = traces
            .iter()
            .find(|(case, _)| case.name == name)
            .expect("representative rope query case");
        let queries = Queries::new(trace.lines, trace.chars);
        if let Some(criterion) = &mut criterion {
            bench_document(criterion, trace, case.name, &queries);
        } else {
            bench_backends!(profile_document(&trace.text, case.name, &queries));
        }
    }
    if let Some(mut criterion) = criterion {
        let paste = "let note = \"café🙂\";\n".repeat(16_384);
        let source = format!("[{paste}]");
        let chars = source.chars().count();
        let ranges: [_; 64] = std::array::from_fn(|i| {
            let start = chars - 4096 + i * 63;
            start..start + 16
        });
        let mut group = criterion.benchmark_group("editor-session-rope-only/paste_tail_reads");
        group.throughput(Throughput::Elements(ranges.len() as u64));
        bench_backends!(bench_paste_reads(&mut group, &paste, &source, &ranges));
        group.finish();
        criterion.final_summary();
    }
}
