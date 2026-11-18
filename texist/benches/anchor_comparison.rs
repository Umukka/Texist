//! Editor workflows over shared source fixtures. See BENCHMARKS.md.

#[path = "anchor_comparison/algebra.rs"]
mod algebra;
#[path = "anchor_comparison/fixture.rs"]
mod fixture;
#[path = "anchor_comparison/folds.rs"]
mod folds;
#[path = "anchor_comparison/unicode.rs"]
mod unicode;
#[path = "anchor_comparison/workflows.rs"]
mod workflows;

use std::time::Duration;

use criterion::{Criterion, PlottingBackend};

fn run(mut criterion: Option<&mut Criterion>) {
    for (name, functions) in [("module", 80), ("large_file", 800)] {
        let document = fixture::Document::new(functions);
        workflows::bench(criterion.as_deref_mut(), name, &document);
        algebra::bench(criterion.as_deref_mut(), name, &document);
        folds::bench(criterion.as_deref_mut(), name, &document);
    }
    unicode::bench(criterion);
}

fn main() {
    // A fixture-only path does not initialize Criterion or collect timings.
    if std::env::args().any(|arg| arg == "--validate") {
        run(None);
        println!("Validated editor workflows, algebra fixtures, and Unicode diagnostics.");
        return;
    }

    let mut criterion = Criterion::default()
        .plotting_backend(PlottingBackend::Plotters)
        .sample_size(30)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3))
        .configure_from_args();
    run(Some(&mut criterion));
    criterion.final_summary();
}
