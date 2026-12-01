#[path = "backend.rs"]
mod backend;
#[path = "cases.rs"]
mod cases;
#[path = "../memory.rs"]
mod memory;
#[path = "replay.rs"]
mod replay;
#[path = "trace.rs"]
mod trace;
#[path = "validate.rs"]
mod validate;

use std::{
    collections::BTreeMap,
    hint::black_box,
    time::{Duration, Instant},
};

use backend::{
    Backend, Core, CursorQueries, Texist, TexistAdaptiveSumTreeAnchor1D, TexistAnchorBst1D,
    TexistAnchorFenwick1D, TexistAnchorPool1D, TexistAnchoredAdaptiveSumTreeRope2D,
    TexistAnchoredFixedSumTreeRope2D, TexistAnchoredRopeFenwick2D, TexistFixedSumTreeAnchor1D,
};
use criterion::{BatchSize, BenchmarkId, Criterion, PlottingBackend, Throughput};
use replay::Replay;
use trace::{Case, Trace};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    None,
    Frame,
    Persistent,
}

fn bench<B: Backend>(
    criterion: &mut Criterion,
    suite: &str,
    case: Case,
    trace: &Trace,
    viewport: usize,
) {
    let mut group = criterion.benchmark_group(format!("{suite}/{}", case.name));
    group.throughput(Throughput::Elements(trace.actions.len() as u64));
    group.bench_function(B::NAME, |b| {
        b.iter_batched_ref(
            || Replay::<B, false>::new(trace, case.policy, viewport),
            |state| {
                for (index, action) in trace.actions.iter().enumerate() {
                    state.step(black_box(action), index);
                }
                black_box(&state.backend);
            },
            BatchSize::PerIteration,
        )
    });
    group.finish();
}

fn startup<B: Backend>(
    criterion: &mut Criterion,
    suite: &str,
    case: Case,
    trace: &Trace,
    viewport: usize,
) {
    criterion.bench_function(&format!("{suite}_setup/{}/{}", case.name, B::NAME), |b| {
        b.iter_batched(
            || (),
            |()| Replay::<B, false>::new(black_box(trace), case.policy, viewport),
            BatchSize::PerIteration,
        );
    });
}

fn resolve_features<B: Backend>(criterion: &mut Criterion, suite: &str, trace: &Trace) {
    let state = B::new(trace);
    let mut group = criterion.benchmark_group(format!("{suite}_uncached_feature_resolution"));
    group.throughput(Throughput::Elements((trace.features.len() * 5) as u64));
    group.bench_function(B::NAME, |b| {
        b.iter(|| {
            for f in black_box(&trace.features) {
                for id in [f.symbol, f.fold.0, f.fold.1, f.diagnostic.0, f.diagnostic.1] {
                    black_box(state.resolve(id));
                }
            }
        })
    });
    group.finish();
}

fn cursor_offsets(origin: usize, length: usize) -> [(&'static str, Vec<i32>); 3] {
    let radius = origin.min(length - origin).min(4096) as i64;
    let local = (0..256)
        .map(|index| ((index * 17 % 33) as i64 - 16).clamp(-radius, radius) as i32)
        .collect();
    let monotone = (0..256)
        .map(|index| (-radius + (index as i64 * radius * 2 / 255)) as i32)
        .collect();
    let mut state = 0x8a5c_31d7_u32;
    let scattered = (0..256)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((u64::from(state) % (length as u64 + 1)) as i64 - origin as i64)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        })
        .collect();
    [
        ("local_jitter", local),
        ("monotone", monotone),
        ("scattered", scattered),
    ]
}

fn bench_cursor_queries<B: CursorQueries>(
    criterion: &mut Criterion,
    suite: &str,
    case: Case,
    trace: &Trace,
) {
    let focus_id = trace.anchors.len() / 2;
    let offsets = cursor_offsets(trace.anchors[focus_id], trace.chars);
    let mut cursor_backend = B::new(trace);
    let mut group = criterion.benchmark_group(format!("{suite}_boundary_navigation/{}", case.name));
    for (pattern, offsets) in offsets {
        group.throughput(Throughput::Elements(offsets.len() as u64));
        group.bench_function(BenchmarkId::new(B::NAME, pattern), |b| {
            b.iter(|| black_box(cursor_backend.nearest_with_cursor(focus_id, &offsets)))
        });
    }
    group.finish();
}

fn durations(label: &str, samples: &mut [Duration]) {
    if samples.is_empty() {
        println!("  {label}: n=0");
        return;
    }
    samples.sort_unstable();
    let n = samples.len();
    let total = samples.iter().sum::<Duration>().as_secs_f64() * 1e6;
    let p = |p: usize| samples[(n * p).div_ceil(100) - 1].as_secs_f64() * 1e6;
    println!(
        "  {label}: n={n} total_us={total:.3} mean_us={:.3} p50_us={:.3} p90_us={:.3} p95_us={:.3} p99_us={:.3}",
        total / n as f64,
        p(50),
        p(90),
        p(95),
        p(99)
    );
}

fn profile<B: Backend>(case: Case, trace: &Trace, viewport: usize) {
    let mut actions: BTreeMap<&str, Vec<Duration>> = BTreeMap::new();
    for action in &trace.actions {
        actions
            .entry(action.label())
            .or_default()
            .push(Duration::ZERO);
    }
    for samples in actions.values_mut() {
        samples.clear();
    }
    let mut all_actions = Vec::with_capacity(trace.actions.len());
    let setup = Instant::now();
    let mut state = Replay::<B, true>::new(trace, case.policy, viewport);
    let setup = setup.elapsed();
    let started = Instant::now();
    for (index, action) in trace.actions.iter().enumerate() {
        let start = Instant::now();
        state.step(black_box(action), index);
        let elapsed = start.elapsed();
        actions.get_mut(action.label()).unwrap().push(elapsed);
        all_actions.push(elapsed);
    }
    let elapsed = started.elapsed();
    let c = &mut state.counts;
    println!(
        "PROFILE {} {} setup_us={:.3} replay_us={:.3} anchor_resolutions={} row_positions={} native_handle_lookups={} position_hits={} position_misses={} invalidations={} position_refreshes={} frame_builds={} frame_hits={} frame_invalidations={} frame_translations={}",
        case.name,
        B::NAME,
        setup.as_secs_f64() * 1e6,
        elapsed.as_secs_f64() * 1e6,
        c.resolutions,
        c.row_positions,
        c.handle_lookups,
        c.hits,
        c.misses,
        c.invalidations,
        c.refreshes,
        c.frame_builds,
        c.frame_hits,
        c.frame_invalidations,
        c.frame_translations
    );
    durations("all_actions", &mut all_actions);
    for (kind, samples) in &mut actions {
        durations(kind, samples);
    }
    durations("frame_prepare", &mut c.prepares);
    durations("frame_read_pass", &mut c.reads);
    durations("frame_rebuilt_end_to_end", &mut c.rebuilt_frames);
    durations("frame_reused_end_to_end", &mut c.reused_frames);
}

fn profile_latency<B: Backend>(
    suite: &str,
    case: Case,
    trace: &Trace,
    viewport: usize,
    runs: usize,
) {
    let mut samples: BTreeMap<&str, Vec<Duration>> = BTreeMap::new();
    for _ in 0..runs {
        let mut state = Replay::<B, true>::new(trace, case.policy, viewport);
        for (index, action) in trace.actions.iter().enumerate() {
            let start = Instant::now();
            state.step(black_box(action), index);
            let elapsed = start.elapsed();
            samples.entry(action.label()).or_default().push(elapsed);
            samples.entry("all_actions").or_default().push(elapsed);
        }
        let counts = state.counts;
        for (label, durations) in [
            ("frame_prepare", counts.prepares),
            ("frame_read_pass", counts.reads),
            ("frame_rebuilt_end_to_end", counts.rebuilt_frames),
            ("frame_reused_end_to_end", counts.reused_frames),
        ] {
            samples.entry(label).or_default().extend(durations);
        }
    }
    for (label, mut durations) in samples {
        let n = durations.len();
        if n == 0 {
            continue;
        }
        durations.sort_unstable();
        let percentile = |p: usize| durations[(n * p).div_ceil(100) - 1].as_secs_f64() * 1e6;
        println!(
            "{suite},{},{},{label},{n},{:.3},{:.3},{:.3},{:.3},{}",
            case.name,
            B::NAME,
            percentile(50),
            percentile(90),
            percentile(95),
            percentile(99),
            n < 100,
        );
    }
}

fn profile_memory<B: Backend>(case: Case, trace: &Trace, viewport: usize) {
    memory::profile(
        case.name,
        B::NAME,
        || Replay::<B, false>::new(trace, case.policy, viewport),
        |state| {
            for (index, action) in trace.actions.iter().enumerate() {
                state.step(black_box(action), index);
            }
            black_box(state);
        },
    );
}

struct SessionBackend {
    name: &'static str,
    new_replay: for<'a> fn(&'a Trace, Policy, usize) -> Box<dyn validate::ValidateReplay<'a> + 'a>,
    profile_memory: fn(Case, &Trace, usize),
    profile: fn(Case, &Trace, usize),
    profile_latency: fn(&str, Case, &Trace, usize, usize),
    bench: fn(&mut Criterion, &str, Case, &Trace, usize, bool),
}

impl SessionBackend {
    const fn new<B: Backend + 'static, const WITH_TEXT: bool>() -> Self {
        assert!(B::STORES_TEXT == WITH_TEXT);
        Self {
            name: B::NAME,
            new_replay: validate::replay::<B>,
            profile_memory: profile_memory::<B>,
            profile: profile::<B>,
            profile_latency: profile_latency::<B>,
            bench: bench_backend::<B>,
        }
    }
}

pub fn run<const ANCHOR_ONLY: bool>() {
    if ANCHOR_ONLY {
        run_suite::<false, TexistAnchorBst1D>(
            "editor-session-anchor-only",
            &[
                SessionBackend::new::<TexistAnchorBst1D, false>(),
                SessionBackend::new::<TexistAnchorFenwick1D, false>(),
                SessionBackend::new::<TexistAdaptiveSumTreeAnchor1D, false>(),
                SessionBackend::new::<TexistFixedSumTreeAnchor1D, false>(),
                SessionBackend::new::<TexistAnchorPool1D, false>(),
                SessionBackend::new::<Core<false>, false>(),
            ],
        );
    } else {
        run_suite::<true, Texist>(
            "editor-session-combined",
            &[
                SessionBackend::new::<Texist, true>(),
                SessionBackend::new::<TexistAnchoredRopeFenwick2D, true>(),
                SessionBackend::new::<TexistAnchoredAdaptiveSumTreeRope2D, true>(),
                SessionBackend::new::<TexistAnchoredFixedSumTreeRope2D, true>(),
                SessionBackend::new::<Core<true>, true>(),
            ],
        );
    }
}

fn run_suite<const WITH_TEXT: bool, A: CursorQueries>(suite: &str, backends: &[SessionBackend]) {
    let args: Vec<_> = std::env::args().collect();
    let validate_only = args.iter().any(|arg| arg == "--validate");
    let memory_only = args.iter().any(|arg| arg == "--profile-memory");
    let profile_only = args.iter().any(|arg| arg == "--profile-session");
    let latency_only = args.iter().any(|arg| arg == "--profile-latency");
    assert!(
        !latency_only || !(validate_only || memory_only || profile_only),
        "--profile-latency must run on its own"
    );
    let latency_runs = if latency_only {
        std::env::var("TEXIST_LATENCY_RUNS")
            .ok()
            .map_or(10, |value| {
                value
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .expect("TEXIST_LATENCY_RUNS must be a positive integer")
            })
    } else {
        0
    };
    let perf_backend = std::env::var("TEXIST_PERF_BACKEND").ok();
    let perf_filter = std::env::var("TEXIST_PERF_FILTER").ok();
    if let Some(name) = perf_backend.as_deref() {
        assert!(
            backends.iter().any(|backend| backend.name == name),
            "unknown TEXIST_PERF_BACKEND"
        );
        assert!(
            !validate_only && !memory_only && !profile_only && !latency_only,
            "TEXIST_PERF_BACKEND is only for Criterion hardware-counter runs"
        );
        assert!(perf_filter.is_some(), "TEXIST_PERF_FILTER must be set");
    }
    let viewport = std::env::var("TEXIST_VIEWPORT_LINES")
        .ok()
        .map_or(60, |value| {
            value
                .parse::<usize>()
                .expect("TEXIST_VIEWPORT_LINES must be a positive integer")
        });
    assert!(viewport > 0 && viewport <= 100_000);
    let selected = std::env::var("TEXIST_SESSION_CASE").ok();
    let mut criterion =
        (!validate_only && !profile_only && !memory_only && !latency_only).then(|| {
            Criterion::default()
                .plotting_backend(PlottingBackend::Plotters)
                .sample_size(10)
                .warm_up_time(Duration::from_secs(1))
                .measurement_time(Duration::from_secs(3))
                .configure_from_args()
        });
    let mut validated = Vec::new();
    for case in cases::cases() {
        if selected.as_deref().is_some_and(|name| name != case.name) {
            continue;
        }
        let mut trace = trace::build(case, viewport);
        if !WITH_TEXT {
            validate::prepare_row_windows(&mut trace, viewport);
        }
        let edits = trace
            .actions
            .iter()
            .filter(|a| matches!(a, trace::Action::Edit { .. }))
            .count();
        let frames: usize = trace
            .actions
            .iter()
            .filter_map(|a| match a {
                trace::Action::View { repeats, .. } => Some(repeats),
                _ => Option::None,
            })
            .sum();
        if !latency_only {
            println!(
                "SESSION {suite}/{} bytes={} lines={} retained_anchors={} view_local_carets=1 features={} actions={} edit_transactions={} frames={} viewport={} policy={:?}",
                case.name,
                trace.text.len(),
                trace.lines,
                trace.anchors.len(),
                trace.features.len(),
                trace.actions.len(),
                edits,
                frames,
                viewport,
                case.policy
            );
        }
        if perf_backend.is_none() {
            eprintln!("Validating {}", case.name);
            let mut states: Vec<_> = backends
                .iter()
                .map(|backend| (backend.new_replay)(&trace, case.policy, viewport))
                .collect();
            validate::validate(&trace, &mut states);
        }
        validated.push((case, trace));
    }
    assert!(!validated.is_empty(), "unknown TEXIST_SESSION_CASE");
    if let Some((_, control)) = validated
        .iter()
        .find(|(case, _)| case.name == "navigation_large")
    {
        for (_, density) in validated
            .iter()
            .filter(|(case, _)| case.name.starts_with("density_"))
        {
            assert!(
                density.text == control.text && density.actions == control.actions,
                "density cases must differ only in retained marks"
            );
        }
    }
    if validate_only {
        println!(
            "Validated {} session configurations against the reference editor.",
            validated.len()
        );
    }
    if latency_only && !args.iter().any(|arg| arg == "--latency-no-header") {
        println!("suite,fixture,backend,action,samples,p50_us,p90_us,p95_us,p99_us,p99_sparse");
    }
    for &(case, ref trace) in &validated {
        for lane in backends {
            if memory_only {
                (lane.profile_memory)(case, trace, viewport);
            }
            if latency_only {
                (lane.profile_latency)(suite, case, trace, viewport, latency_runs);
            }
            if profile_only {
                (lane.profile)(case, trace, viewport);
            }
        }
        if let Some(criterion) = &mut criterion {
            let backend = perf_backend.as_deref();
            let resolve = should_profile_resolution(backend, perf_filter.as_deref(), case.name);
            for lane in backends
                .iter()
                .filter(|lane| backend_selected(backend, lane.name))
            {
                (lane.bench)(criterion, suite, case, trace, viewport, resolve);
            }
            if matches!(case.name, "structural_medium" | "navigation_large")
                && backend_selected(backend, A::NAME)
            {
                bench_cursor_queries::<A>(criterion, suite, case, trace);
            }
        }
    }
    if let Some(criterion) = &mut criterion {
        criterion.final_summary();
    }
}

fn bench_backend<B: Backend>(
    criterion: &mut Criterion,
    suite: &str,
    case: Case,
    trace: &Trace,
    viewport: usize,
    resolve: bool,
) {
    bench::<B>(criterion, suite, case, trace, viewport);
    if matches!(
        case.name,
        "coding_small" | "structural_medium" | "navigation_large"
    ) {
        startup::<B>(criterion, suite, case, trace, viewport);
    }
    if resolve {
        resolve_features::<B>(criterion, suite, trace);
    }
}

fn backend_selected(requested: Option<&str>, backend: &str) -> bool {
    requested.is_none_or(|requested| requested == backend)
}

fn should_profile_resolution(backend: Option<&str>, filter: Option<&str>, case: &str) -> bool {
    if backend.is_none() {
        case == "navigation_large"
    } else {
        filter.is_some_and(|filter| {
            filter.contains("uncached_feature_resolution") || Some(filter) == backend
        }) && (case == "structural_medium"
            || case == "navigation_large"
            || case.starts_with("density_"))
    }
}
