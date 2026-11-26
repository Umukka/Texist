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
        AbsolutePosition, BoundsSpan, CursorMutAt, EditText, EditTextCursor, LoadFromReader,
        PositionSliceBatch, ReadTextSpan, TextCursor, TextEdit, TextEditBatch,
        unit::{ByteUnit, CharUnit},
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
    const BYTE_COORDINATES: bool = false;

    fn new(text: &str) -> Self;
    fn load_for_read_comparison(text: &str) -> (&'static str, Self) {
        ("from_text", Self::new(text))
    }
    fn replace(&mut self, range: Range<usize>, text: &str) -> Box<str>;
    fn replace_at_caret(&mut self, edits: &[SessionEdit<'_>]) {
        for edit in edits {
            let range = if Self::BYTE_COORDINATES {
                &edit.bytes[0]
            } else {
                &edit.scalars[0]
            };
            black_box(self.replace(range.clone(), edit.text));
        }
    }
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

            fn replace_at_caret(&mut self, edits: &[SessionEdit<'_>]) {
                replay_at_caret(self, edits);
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

// These ropes expose byte offsets but do not index Unicode scalar offsets.
macro_rules! byte_backend {
    ($rope:ty, $name:literal, $replace:ident, $line:ident, $read:expr) => {
        impl Backend for $rope {
            const NAME: &'static str = $name;
            const BYTE_COORDINATES: bool = true;

            fn new(text: &str) -> Self {
                Self::from(text)
            }

            fn replace(&mut self, range: Range<usize>, text: &str) -> Box<str> {
                let deleted = self.read(range.clone()).into_boxed_str();
                <$rope>::$replace(self, range, text);
                deleted
            }

            fn replace_batch(&mut self, ranges: &[Range<usize>], text: &str) -> Vec<Box<str>> {
                let deleted = ranges
                    .iter()
                    .map(|range| self.read(range.clone()).into_boxed_str())
                    .collect();
                for range in ranges.iter().rev() {
                    <$rope>::$replace(self, range.clone(), text);
                }
                deleted
            }

            fn read(&self, range: Range<usize>) -> String {
                ($read)(self, range)
            }

            fn row_starts(&self, rows: Range<usize>, out: &mut Vec<usize>) {
                out.extend(rows.map(|row| self.$line(row)));
            }
        }
    };
}

byte_backend!(
    crop::Rope,
    "crop",
    replace,
    byte_of_line,
    |rope: &crop::Rope, range| { rope.byte_slice(range).to_string() }
);
byte_backend!(
    xi_rope::Rope,
    "xi_rope",
    edit,
    offset_of_line,
    |rope: &xi_rope::Rope, range| { rope.slice_to_cow(range).into_owned() }
);

struct SessionEdit<'a> {
    scalars: Box<[Range<usize>]>,
    bytes: Box<[Range<usize>]>,
    text: &'a str,
    caret_run_len: usize,
}

impl SessionEdit<'_> {
    fn continues_at_caret(&self, caret: usize) -> bool {
        matches!(self.bytes.as_ref(), [range] if range.start == caret || range.end == caret)
    }

    fn caret_after(&self) -> usize {
        self.bytes[0].start + self.text.len()
    }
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
                scalars: changes.iter().map(|change| change.chars.clone()).collect(),
                bytes: changes.iter().map(|change| change.bytes.clone()).collect(),
                text,
                caret_run_len: 1,
            });
        }
    }
    for i in (1..edits.len()).rev() {
        let previous = &edits[i - 1];
        if previous.bytes.len() == 1 && edits[i].continues_at_caret(previous.caret_after()) {
            edits[i - 1].caret_run_len += edits[i].caret_run_len;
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

fn replay_at_caret(rope: &mut impl CursorMutAt<CharUnit>, edits: &[SessionEdit<'_>]) {
    let start = CharUnit::position(edits[0].scalars[0].start as u32);
    let mut cursor = rope.cursor_mut_at(start).unwrap();
    for edit in edits {
        let range = &edit.bytes[0];
        let caret = cursor.byte_position().raw as usize;
        let width = i32::try_from(range.len()).expect("edit width fits i32");
        let offset = if caret == range.start {
            width
        } else {
            assert_eq!(caret, range.end);
            -width
        };
        black_box(
            cursor
                .try_replace(ByteUnit::offset(offset), edit.text)
                .unwrap(),
        );
    }
}

fn replay<B: Backend>(rope: &mut B, mut edits: &[SessionEdit<'_>]) {
    while let Some((edit, rest)) = edits.split_first() {
        if edit.caret_run_len > 1 {
            let (run, rest) = edits.split_at(edit.caret_run_len);
            rope.replace_at_caret(run);
            edits = rest;
            continue;
        }
        let ranges = if B::BYTE_COORDINATES {
            &edit.bytes
        } else {
            &edit.scalars
        };
        match ranges.as_ref() {
            [] => {}
            [range] => {
                black_box(rope.replace(range.clone(), edit.text));
            }
            ranges => {
                black_box(rope.replace_batch(ranges, edit.text));
            }
        }
        edits = rest;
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
        rope.read(
            0..if B::BYTE_COORDINATES {
                trace.expected.len()
            } else {
                trace.final_chars
            }
        ),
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
    starts: &[(usize, usize)],
) {
    let rope = B::new(source);
    let mut out = Vec::with_capacity(ROWS_PER_WINDOW);
    for window in windows {
        out.clear();
        rope.row_starts(window.clone(), &mut out);
        let expected: Vec<_> = starts[window.clone()]
            .iter()
            .map(
                |&(scalar, byte)| {
                    if B::BYTE_COORDINATES { byte } else { scalar }
                },
            )
            .collect();
        assert_eq!(out, expected, "{} row starts", B::NAME);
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
            rope.read(if B::BYTE_COORDINATES {
                bytes.clone()
            } else {
                scalars.clone()
            }),
            source[bytes.clone()],
            "{} range read",
            B::NAME
        );
    }
    group.bench_function(BenchmarkId::from_parameter(B::NAME), |b| {
        b.iter(|| {
            for (scalars, bytes) in black_box(ranges) {
                black_box(rope.read(if B::BYTE_COORDINATES {
                    bytes.clone()
                } else {
                    scalars.clone()
                }));
            }
        });
    });
}

macro_rules! rope_backends {
    ($apply:ident $(, $args:tt)*) => {
        $apply!([RopeBst2D, AdaptiveSumTreeRope2D, FixedSumTreeRope2D, RopeFenwick2D, LineIndex, Rope, crop::Rope, xi_rope::Rope] $(, $args)*)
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
    let reads: Vec<_> = queries
        .reads
        .iter()
        .map(|range| {
            if B::BYTE_COORDINATES {
                byte_offset(source, range.start)..byte_offset(source, range.end)
            } else {
                range.clone()
            }
        })
        .collect();
    memory::profile(
        &format!("editor-session-rope-only/range_reads/{case}"),
        B::NAME,
        || B::new(source),
        |rope| {
            for range in &reads {
                black_box(rope.read(range.clone()));
            }
        },
    );
}

fn bench_document(c: &mut Criterion, trace: &trace::Trace, case: &str, queries: &Queries) {
    let source = trace.text.as_str();
    let starts: Vec<_> = std::iter::once((0, 0))
        .chain(
            source
                .char_indices()
                .enumerate()
                .filter_map(|(i, (byte, ch))| (ch == '\n').then_some((i + 1, byte + 1))),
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
    let end = if B::BYTE_COORDINATES {
        source.len()
    } else {
        source.chars().count()
    };
    assert_eq!(pasted.read(0..end), source, "{}", B::NAME);
    let ranges: Vec<_> = ranges
        .iter()
        .map(|range| {
            if B::BYTE_COORDINATES {
                byte_offset(source, range.start)..byte_offset(source, range.end)
            } else {
                range.clone()
            }
        })
        .collect();
    for (layout, rope) in [(loaded_label, &loaded), ("after_paste", &pasted)] {
        group.bench_function(BenchmarkId::new(B::NAME, layout), |b| {
            b.iter(|| {
                for range in black_box(&ranges) {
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
                    | "steady_state"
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
