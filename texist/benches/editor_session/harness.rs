#[path = "backend.rs"]
mod backend;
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

use backend::{Backend, ChunkedApl, Core, CursorQueries, Texist, TexistAnchor, TexistLocalAplRope};
use criterion::{BatchSize, BenchmarkId, Criterion, PlottingBackend, Throughput};
use replay::Replay;
use trace::{Case, Session, Trace};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    None,
    Frame,
    Persistent,
}

fn cases() -> Vec<Case> {
    use {Policy::*, Session::*};
    let mut cases = vec![
        Case {
            name: "coding_small",
            lines: 801,
            density: 400,
            session: Coding,
            frames: Option::None,
            policy: Persistent,
        },
        Case {
            name: "structural_medium",
            lines: 10_000,
            density: 10_000,
            session: Intensive,
            frames: Option::None,
            policy: Persistent,
        },
        Case {
            name: "navigation_large",
            lines: 100_000,
            density: 100_000,
            session: Navigation,
            frames: Option::None,
            policy: Persistent,
        },
    ];
    let coding = Case {
        name: "coding_medium_persistent",
        lines: 10_000,
        density: 1_000,
        session: Coding,
        frames: Option::None,
        policy: Persistent,
    };
    cases.extend([
        coding,
        Case {
            name: "coding_medium_no_reuse",
            policy: None,
            ..coding
        },
        Case {
            name: "coding_medium_frame_local",
            policy: Frame,
            ..coding
        },
    ]);
    for (name, frames) in [
        ("ratio_01", 1),
        ("ratio_02", 2),
        ("ratio_05", 5),
        ("ratio_10", 10),
        ("ratio_30", 30),
    ] {
        cases.push(Case {
            name,
            frames: Some(frames),
            ..coding
        });
    }
    let large = cases[2];
    for (name, density) in [
        ("density_100", 100),
        ("density_1000", 1_000),
        ("density_10000", 10_000),
    ] {
        cases.push(Case {
            name,
            density,
            ..large
        });
    }
    // navigation_large is also the 100,000-anchor control in the density sweep.
    cases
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
        "  {label}: n={n} total_us={total:.3} mean_us={:.3} p50_us={:.3} p95_us={:.3} p99_us={:.3}",
        total / n as f64,
        p(50),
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
        "PROFILE {} {} setup_us={:.3} replay_us={:.3} anchor_resolutions={} row_positions={} native_handle_lookups={} position_hits={} position_misses={} invalidations={} position_refreshes={} position_rebases={} frame_builds={} frame_hits={} frame_invalidations={} frame_translations={}",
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
        c.rebases,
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

pub fn run<const ANCHOR_ONLY: bool>() {
    if ANCHOR_ONLY {
        run_pair::<TexistAnchor, Core<false>>("editor-session-anchor-only", true);
    } else {
        run_pair::<Texist, Core<true>>("editor-session-combined", false);
    }
}

fn run_pair<A: Backend, B: Backend>(suite: &str, anchor_only: bool) {
    let args: Vec<_> = std::env::args().collect();
    let validate_only = args.iter().any(|arg| arg == "--validate");
    let memory_only = args.iter().any(|arg| arg == "--profile-memory");
    let profile_only = args.iter().any(|arg| arg == "--profile-session");
    let perf_backend = std::env::var("TEXIST_PERF_BACKEND").ok();
    let perf_filter = std::env::var("TEXIST_PERF_FILTER").ok();
    if let Some(name) = perf_backend.as_deref() {
        let available = if anchor_only {
            [A::NAME, B::NAME, ChunkedApl::NAME]
        } else {
            [A::NAME, B::NAME, TexistLocalAplRope::NAME]
        };
        assert!(available.contains(&name), "unknown TEXIST_PERF_BACKEND");
        assert!(
            !validate_only && !memory_only && !profile_only,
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
    let mut criterion = (!validate_only && !profile_only && !memory_only).then(|| {
        Criterion::default()
            .plotting_backend(PlottingBackend::Plotters)
            .sample_size(10)
            .warm_up_time(Duration::from_secs(1))
            .measurement_time(Duration::from_secs(3))
            .configure_from_args()
    });
    let mut validated = Vec::new();
    for case in cases() {
        if selected.as_deref().is_some_and(|name| name != case.name) {
            continue;
        }
        let mut trace = trace::build(case, viewport);
        if !A::STORES_TEXT {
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
        if perf_backend.is_none() {
            eprintln!("Validating {}", case.name);
            validate::validate::<A, B>(&trace, case.policy, viewport);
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
    for (case, trace) in &validated {
        let case = *case;
        if memory_only {
            profile_memory::<A>(case, trace, viewport);
            profile_memory::<B>(case, trace, viewport);
            if anchor_only {
                profile_memory::<ChunkedApl>(case, trace, viewport);
            }
        }
        if profile_only {
            profile::<A>(case, trace, viewport);
            profile::<B>(case, trace, viewport);
            if !A::STORES_TEXT {
                profile::<ChunkedApl>(case, trace, viewport);
            }
        }
        let resolution_profile_case =
            should_profile_resolution(perf_backend.as_deref(), perf_filter.as_deref(), case.name);
        if let Some(criterion) = &mut criterion {
            if backend_selected(perf_backend.as_deref(), A::NAME) {
                bench::<A>(criterion, suite, case, trace, viewport);
            }
            if backend_selected(perf_backend.as_deref(), B::NAME) {
                bench::<B>(criterion, suite, case, trace, viewport);
            }
            if !A::STORES_TEXT && backend_selected(perf_backend.as_deref(), ChunkedApl::NAME) {
                bench::<ChunkedApl>(criterion, suite, case, trace, viewport);
            }
            if matches!(
                case.name,
                "coding_small" | "structural_medium" | "navigation_large"
            ) {
                if backend_selected(perf_backend.as_deref(), A::NAME) {
                    startup::<A>(criterion, suite, case, trace, viewport);
                }
                if backend_selected(perf_backend.as_deref(), B::NAME) {
                    startup::<B>(criterion, suite, case, trace, viewport);
                }
                if !A::STORES_TEXT && backend_selected(perf_backend.as_deref(), ChunkedApl::NAME) {
                    startup::<ChunkedApl>(criterion, suite, case, trace, viewport);
                }
            }
            if resolution_profile_case {
                if backend_selected(perf_backend.as_deref(), A::NAME) {
                    resolve_features::<A>(criterion, suite, trace);
                }
                if backend_selected(perf_backend.as_deref(), B::NAME) {
                    resolve_features::<B>(criterion, suite, trace);
                }
                if !A::STORES_TEXT && backend_selected(perf_backend.as_deref(), ChunkedApl::NAME) {
                    resolve_features::<ChunkedApl>(criterion, suite, trace);
                }
            }
            if matches!(case.name, "structural_medium" | "navigation_large") {
                if anchor_only && backend_selected(perf_backend.as_deref(), TexistAnchor::NAME) {
                    bench_cursor_queries::<TexistAnchor>(criterion, suite, case, trace);
                } else if !anchor_only && backend_selected(perf_backend.as_deref(), Texist::NAME) {
                    bench_cursor_queries::<Texist>(criterion, suite, case, trace);
                }
            }
        }
    }
    if !anchor_only {
        for (case, trace) in &validated {
            let case = *case;
            let resolution_profile_case = should_profile_resolution(
                perf_backend.as_deref(),
                perf_filter.as_deref(),
                case.name,
            );
            if perf_backend.is_none() {
                eprintln!(
                    "Validating {} with sumtree / leaf-local APL rope",
                    case.name
                );
                validate::validate::<TexistLocalAplRope, B>(trace, case.policy, viewport);
            }
            if memory_only {
                profile_memory::<TexistLocalAplRope>(case, trace, viewport);
            }
            if profile_only {
                profile::<TexistLocalAplRope>(case, trace, viewport);
            }
            if let Some(criterion) = &mut criterion {
                if backend_selected(perf_backend.as_deref(), TexistLocalAplRope::NAME) {
                    bench::<TexistLocalAplRope>(criterion, suite, case, trace, viewport);
                }
                if matches!(
                    case.name,
                    "coding_small" | "structural_medium" | "navigation_large"
                ) && backend_selected(perf_backend.as_deref(), TexistLocalAplRope::NAME)
                {
                    startup::<TexistLocalAplRope>(criterion, suite, case, trace, viewport);
                }
                if resolution_profile_case
                    && backend_selected(perf_backend.as_deref(), TexistLocalAplRope::NAME)
                {
                    resolve_features::<TexistLocalAplRope>(criterion, suite, trace);
                }
            }
        }
    }
    if let Some(criterion) = &mut criterion {
        criterion.final_summary();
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
