#[path = "backend.rs"]
mod backend;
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

use backend::{Backend, ChunkedApl, Core, Texist, TexistAnchor, TexistSumTreeRope};
use criterion::{BatchSize, Criterion, PlottingBackend, Throughput};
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

fn resolve_feature_stages(criterion: &mut Criterion, suite: &str, trace: &Trace) {
    use texist::{
        model::{AbsolutePosition, anchor::PositionResolution, unit::CharUnit},
        rope::SumTreeRope,
    };

    let anchored = TexistSumTreeRope::new(trace);
    let text = SumTreeRope::from_text(trace.text.as_str());
    let ids: Vec<_> = trace
        .features
        .iter()
        .flat_map(|f| [f.symbol, f.fold.0, f.fold.1, f.diagnostic.0, f.diagnostic.1])
        .collect();
    let bytes: Vec<_> = ids.iter().map(|&id| anchored.resolve_byte(id)).collect();
    for (&id, &byte) in ids.iter().zip(&bytes) {
        let scalar: AbsolutePosition<CharUnit> = text.resolve_position(byte);
        assert_eq!(scalar.raw as usize, anchored.resolve(id));
    }

    let mut group = criterion.benchmark_group(format!("{suite}_feature_resolution_stages"));
    group.throughput(Throughput::Elements(ids.len() as u64));
    group.bench_function("chunked_apl_anchor_to_byte", |b| {
        b.iter(|| {
            for &id in black_box(&ids) {
                black_box(anchored.resolve_byte(id));
            }
        })
    });
    group.bench_function("sumtree_byte_to_scalar", |b| {
        b.iter(|| {
            for &byte in black_box(&bytes) {
                let scalar: AbsolutePosition<CharUnit> = text.resolve_position(byte);
                black_box(scalar);
            }
        })
    });
    for endpoints in bytes.chunks_exact(5) {
        for pair in [&endpoints[1..3], &endpoints[3..5]] {
            let both =
                PositionResolution::<_, CharUnit>::resolve_position_pair(&text, pair[0], pair[1]);
            assert_eq!(both.start, text.resolve_position(pair[0]));
            assert_eq!(both.end, text.resolve_position(pair[1]));
        }
    }
    group.bench_function("sumtree_byte_to_scalar_pairs", |b| {
        b.iter(|| {
            for endpoints in black_box(&bytes).chunks_exact(5) {
                black_box(PositionResolution::<_, CharUnit>::resolve_position(
                    &text,
                    endpoints[0],
                ));
                for pair in [&endpoints[1..3], &endpoints[3..5]] {
                    black_box(PositionResolution::<_, CharUnit>::resolve_position_pair(
                        &text, pair[0], pair[1],
                    ));
                }
            }
        })
    });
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

pub fn run<const ANCHOR_ONLY: bool>() {
    if ANCHOR_ONLY {
        run_pair::<TexistAnchor, Core<false>>("editor-session-anchor", true);
    } else {
        run_pair::<Texist, Core<true>>("editor-session-rope", false);
    }
}

fn run_pair<A: Backend, B: Backend>(suite: &str, anchor_only: bool) {
    let args: Vec<_> = std::env::args().collect();
    let validate_only = args.iter().any(|arg| arg == "--validate");
    let profile_only = args.iter().any(|arg| arg == "--profile-session");
    let viewport = std::env::var("TEXIST_VIEWPORT_LINES")
        .ok()
        .map_or(60, |value| {
            value
                .parse::<usize>()
                .expect("TEXIST_VIEWPORT_LINES must be a positive integer")
        });
    assert!(viewport > 0 && viewport <= 100_000);
    let selected = std::env::var("TEXIST_SESSION_CASE").ok();
    let mut criterion = (!validate_only && !profile_only).then(|| {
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
        eprintln!("Validating {}", case.name);
        validate::validate::<A, B>(&trace, case.policy, viewport);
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
        if profile_only {
            profile::<A>(case, trace, viewport);
            profile::<B>(case, trace, viewport);
            if !A::STORES_TEXT {
                profile::<ChunkedApl>(case, trace, viewport);
            }
        }
        if let Some(criterion) = &mut criterion {
            bench::<A>(criterion, suite, case, trace, viewport);
            bench::<B>(criterion, suite, case, trace, viewport);
            if !A::STORES_TEXT {
                bench::<ChunkedApl>(criterion, suite, case, trace, viewport);
            }
            if matches!(
                case.name,
                "coding_small" | "structural_medium" | "navigation_large"
            ) {
                startup::<A>(criterion, suite, case, trace, viewport);
                startup::<B>(criterion, suite, case, trace, viewport);
                if !A::STORES_TEXT {
                    startup::<ChunkedApl>(criterion, suite, case, trace, viewport);
                }
            }
            if case.name == "navigation_large" {
                resolve_features::<A>(criterion, suite, trace);
                resolve_features::<B>(criterion, suite, trace);
                if !A::STORES_TEXT {
                    resolve_features::<ChunkedApl>(criterion, suite, trace);
                }
            }
        }
    }
    if !anchor_only {
        for (case, trace) in &validated {
            let case = *case;
            eprintln!("Validating {} with sumtree / chunked APL rope", case.name);
            validate::validate::<TexistSumTreeRope, B>(trace, case.policy, viewport);
            if profile_only {
                profile::<TexistSumTreeRope>(case, trace, viewport);
            }
            if let Some(criterion) = &mut criterion {
                bench::<TexistSumTreeRope>(criterion, suite, case, trace, viewport);
                if matches!(
                    case.name,
                    "coding_small" | "structural_medium" | "navigation_large"
                ) {
                    startup::<TexistSumTreeRope>(criterion, suite, case, trace, viewport);
                }
                if case.name == "navigation_large" {
                    resolve_features::<TexistSumTreeRope>(criterion, suite, trace);
                    resolve_feature_stages(criterion, suite, trace);
                }
            }
        }
    }
    if let Some(criterion) = &mut criterion {
        criterion.final_summary();
    }
}
