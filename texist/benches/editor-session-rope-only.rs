//! Text storage and queries with no application anchors or editor replay.

mod memory;

use std::{fmt::Write, hint::black_box, ops::Range, time::Duration};

use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, PlottingBackend, Throughput,
    measurement::WallTime,
};
use editor_core::LineIndex;
use ropey::Rope;
use texist::{
    model::{AbsolutePosition, BoundsSpan, ReadTextSpan, unit::CharUnit},
    rope::{bst::RopeBst2D, sumtree_rope::SumTreeRope},
};

trait Backend: Sized {
    const NAME: &'static str;

    fn new(text: &str) -> Self;
    fn replace(&mut self, range: Range<usize>, text: &str);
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

            fn replace(&mut self, range: Range<usize>, text: &str) {
                <$rope>::replace_or_panic(self, span(range), text);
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

texist_backend!(SumTreeRope, "texist_sumtree");
texist_backend!(RopeBst2D, "texist_rope_bst");

impl Backend for LineIndex {
    const NAME: &'static str = "editor_core_line_index";

    fn new(text: &str) -> Self {
        Self::from_text(text)
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        if !range.is_empty() {
            self.delete(range.start, range.len());
        }
        if !text.is_empty() {
            self.insert(range.start, text);
        }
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

    fn replace(&mut self, range: Range<usize>, text: &str) {
        if !range.is_empty() {
            self.remove(range.clone());
        }
        if !text.is_empty() {
            self.insert(range.start, text);
        }
    }

    fn read(&self, range: Range<usize>) -> String {
        self.slice(range).into()
    }

    fn row_starts(&self, rows: Range<usize>, out: &mut Vec<usize>) {
        out.extend(rows.map(|row| self.line_to_char(row)));
    }
}

struct Edit {
    range: Range<usize>,
    text: &'static str,
}

struct EditTrace {
    edits: Vec<Edit>,
    expected: String,
    final_chars: usize,
}

fn edit_trace(source: &str, mut chars: usize, distributed: bool) -> EditTrace {
    let mut edits = Vec::new();
    let mut expected = source.to_owned();
    let middle = chars / 2;
    let mut seed = 17u32;
    for step in 0..256 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let (removed, text) = match step % 8 {
            0..=2 => (0, "λ"),
            3..=4 => (1, ""),
            5..=6 => (3, "名🙂"),
            _ if distributed => (180, "    let result = \"é🙂\";\n"),
            _ => (0, "\n    "),
        };
        let start = if distributed {
            seed as usize % (chars - removed + 1)
        } else {
            middle + step
        };
        let end = start + removed;
        let byte_start = byte_offset(&expected, start);
        let byte_end = byte_start + byte_offset(&expected[byte_start..], removed);
        expected.replace_range(byte_start..byte_end, text);
        edits.push(Edit {
            range: start..end,
            text,
        });
        chars = chars - removed + text.chars().count();
    }
    EditTrace {
        edits,
        expected,
        final_chars: chars,
    }
}

fn byte_offset(text: &str, scalar: usize) -> usize {
    text.char_indices()
        .nth(scalar)
        .map_or(text.len(), |(byte, _)| byte)
}

fn replay<B: Backend>(rope: &mut B, edits: &[Edit]) {
    for edit in edits {
        rope.replace(edit.range.clone(), edit.text);
    }
}

fn bench_edits<B: Backend>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    source: &str,
    trace: &EditTrace,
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

fn bench_rows<B: Backend>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    source: &str,
    windows: &[Range<usize>],
    starts: &[usize],
) {
    let rope = B::new(source);
    let mut out = Vec::with_capacity(60);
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

macro_rules! bench_backends {
    ($bench:ident($($arg:expr),+)) => {
        if backend_selected(RopeBst2D::NAME) {
            $bench::<RopeBst2D>($($arg),+);
        }
        if backend_selected(SumTreeRope::NAME) {
            $bench::<SumTreeRope>($($arg),+);
        }
        if backend_selected(LineIndex::NAME) {
            $bench::<LineIndex>($($arg),+);
        }
        if backend_selected(Rope::NAME) {
            $bench::<Rope>($($arg),+);
        }
    };
}

fn backend_selected(name: &str) -> bool {
    std::env::var("TEXIST_PERF_BACKEND").map_or(true, |selected| selected == name)
}

fn profile_document<B: Backend>(source: &str, lines: usize, chars: usize) {
    for (name, distributed) in [("local_edits", false), ("distributed_edits", true)] {
        let trace = edit_trace(source, chars, distributed);
        memory::profile(
            &format!("editor-session-rope-only/{name}/{lines}_lines"),
            B::NAME,
            || B::new(source),
            |rope| replay(rope, &trace.edits),
        );
    }
    memory::profile(
        &format!("editor-session-rope-only/row_starts/{lines}_lines"),
        B::NAME,
        || (B::new(source), Vec::with_capacity(60)),
        |(rope, out)| {
            for i in 0..32 {
                let start = i * (lines + 1 - 60) / 31;
                out.clear();
                rope.row_starts(start..start + 60, out);
                black_box(&out);
            }
        },
    );
    memory::profile(
        &format!("editor-session-rope-only/range_reads/{lines}_lines"),
        B::NAME,
        || B::new(source),
        |rope| {
            for i in 0..64 {
                let start = i * (chars - 2048) / 63;
                black_box(rope.read(start..start + [64, 256, 2048][i % 3]));
            }
        },
    );
}

fn bench_document(c: &mut Criterion, source: &str, lines: usize) {
    let chars = source.chars().count();
    for (name, distributed) in [("local_edits", false), ("distributed_edits", true)] {
        let trace = edit_trace(source, chars, distributed);
        let mut group = c.benchmark_group(format!("editor-session-rope-only/{name}/{lines}_lines"));
        group.throughput(Throughput::Elements(trace.edits.len() as u64));
        bench_backends!(bench_edits(&mut group, source, &trace));
    }

    let starts: Vec<_> = std::iter::once(0)
        .chain(
            source
                .chars()
                .enumerate()
                .filter_map(|(i, ch)| (ch == '\n').then_some(i + 1)),
        )
        .collect();
    let windows: Vec<_> = (0..32)
        .map(|i| {
            let start = i * (starts.len() - 60) / 31;
            start..start + 60
        })
        .collect();
    let mut group = c.benchmark_group(format!("editor-session-rope-only/row_starts/{lines}_lines"));
    group.throughput(Throughput::Elements(windows.len() as u64 * 60));
    bench_backends!(bench_rows(&mut group, source, &windows, &starts));
    group.finish();

    let ranges: Vec<_> = (0..64)
        .map(|i| {
            let width = [64, 256, 2048][i % 3];
            let start = i * (chars - 2048) / 63;
            let end = start + width;
            (
                start..end,
                byte_offset(source, start)..byte_offset(source, end),
            )
        })
        .collect();
    let mut group = c.benchmark_group(format!(
        "editor-session-rope-only/range_reads/{lines}_lines"
    ));
    group.throughput(Throughput::Elements(ranges.len() as u64));
    bench_backends!(bench_reads(&mut group, source, &ranges));
}

fn main() {
    let memory_only = std::env::args().any(|arg| arg == "--profile-memory");
    if let Ok(selected) = std::env::var("TEXIST_PERF_BACKEND") {
        assert!(
            [
                RopeBst2D::NAME,
                SumTreeRope::NAME,
                LineIndex::NAME,
                Rope::NAME
            ]
            .contains(&selected.as_str()),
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

    for lines in [10_000, 100_000] {
        let mut source = String::new();
        for line in 0..lines {
            writeln!(source, "    let value_{line} = \"café λ🙂\"; // row {line}").unwrap();
        }
        if let Some(criterion) = &mut criterion {
            bench_document(criterion, &source, lines);
        } else {
            let chars = source.chars().count();
            bench_backends!(profile_document(&source, lines, chars));
        }
    }
    if let Some(criterion) = criterion {
        criterion.final_summary();
    }
}
