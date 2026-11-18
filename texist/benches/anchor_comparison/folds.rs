//! Query visible folds and remove complete function blocks.

use std::{hint::black_box, ops::Range};

use criterion::{BatchSize, Criterion};
use editor_core::{FOLD_PLACEHOLDER_STYLE_ID, Interval, IntervalTree};
use texist::{
    anchor::bst::structural::StructuralAnchorBst1D,
    model::{
        BoundsSpan,
        anchor::{CreatePair, DestroyAnchor, PairAffinity, SpanQuery, SpanResolution},
    },
};

use super::fixture::{Bounds, Document, Position, texist_marks};

type Fold = (u32, u32);

fn texist_folds(doc: &Document) -> StructuralAnchorBst1D {
    let mut model = StructuralAnchorBst1D::with_size(doc.len());
    let anchors = texist_marks(&mut model, &doc.outline_positions());
    for endpoints in anchors.chunks_exact(2) {
        model.create_pair(
            BoundsSpan::new(endpoints[0], endpoints[1]),
            PairAffinity::Outer,
        );
    }
    for anchor in anchors {
        model.destroy_anchor(anchor);
    }
    model
}

fn core_folds(doc: &Document) -> IntervalTree {
    let mut tree = IntervalTree::new();
    for function in &doc.functions {
        tree.insert(Interval::new(
            function.start as usize,
            function.end as usize,
            FOLD_PLACEHOLDER_STYLE_ID,
        ));
    }
    tree
}

fn texist_visible(model: &mut StructuralAnchorBst1D, view: &Range<u32>, out: &mut Vec<Fold>) {
    let bounds = Bounds::new(Position::new(view.start), Position::new(view.end));
    for pair in model.query_span_contains_pairs(bounds).0.iter().copied() {
        let bounds: Bounds = model.resolve_span(pair);
        out.push((bounds.start.raw, bounds.end.raw));
    }
}

fn core_visible(tree: &IntervalTree, view: &Range<u32>, out: &mut Vec<Fold>) {
    let (start, end) = (view.start as usize, view.end as usize);
    out.extend(
        tree.query_range(start, end)
            .into_iter()
            .filter(|interval| start <= interval.start && interval.end <= end)
            .map(|interval| (interval.start as u32, interval.end as u32)),
    );
}

pub fn bench(mut criterion: Option<&mut Criterion>, name: &str, doc: &Document) {
    let middle = doc.functions.len() / 2;
    let views: Vec<_> = (middle - 2..=middle + 2)
        .map(|i| doc.functions[i].start - 1..doc.functions[i + 7].start - 1)
        .collect();
    let run_texist =
        |model: &mut StructuralAnchorBst1D, views: &[Range<u32>], out: &mut Vec<Fold>| {
            for view in views {
                texist_visible(model, view, out);
            }
        };
    let run_core = |tree: &IntervalTree, views: &[Range<u32>], out: &mut Vec<Fold>| {
        for view in views {
            core_visible(tree, view, out);
        }
    };
    let mut model = texist_folds(doc);
    let mut tree = core_folds(doc);
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    run_texist(&mut model, &views, &mut actual);
    run_core(&tree, &views, &mut expected);
    assert_eq!(actual, expected);

    if let Some(criterion) = criterion.as_deref_mut() {
        let mut group = criterion.benchmark_group(format!("query_visible_folds/{name}"));
        group.bench_function("texist", |b| {
            b.iter(|| {
                actual.clear();
                run_texist(&mut model, black_box(&views), &mut actual);
                black_box(&actual);
            });
        });
        group.bench_function("editor_core_interval_tree", |b| {
            b.iter(|| {
                expected.clear();
                run_core(&tree, black_box(&views), &mut expected);
                black_box(&expected);
            });
        });
    }

    // Both models discard the folds wholly inside the removed block. The
    // deletion edges are between functions, so no surviving fold is cut in two.
    let delete = doc.functions[middle].start - 1..doc.functions[middle + 4].start - 1;
    let view = doc.functions[middle - 3].start - 1
        ..doc.functions[middle + 8].start - 1 - (delete.end - delete.start);
    let run_texist = |model: &mut StructuralAnchorBst1D, out: &mut Vec<Fold>| {
        model.delete(Bounds::new(
            Position::new(black_box(delete.start)),
            Position::new(delete.end),
        ));
        texist_visible(model, &view, out);
        out.sort_unstable();
    };
    let run_core = |tree: &mut IntervalTree, out: &mut Vec<Fold>| {
        tree.update_for_deletion(black_box(delete.start as usize), delete.end as usize);
        core_visible(tree, &view, out);
        out.sort_unstable();
    };
    actual.clear();
    expected.clear();
    run_texist(&mut model, &mut actual);
    run_core(&mut tree, &mut expected);
    assert_eq!(actual, expected);
    let mut all = Vec::new();
    texist_visible(
        &mut model,
        &(0..doc.len() - (delete.end - delete.start)),
        &mut all,
    );
    assert_eq!(all.len(), doc.functions.len() - 4);
    assert_eq!(tree.len(), all.len());

    let Some(criterion) = criterion else { return };
    let mut group = criterion.benchmark_group(format!("delete_folded_functions/{name}"));
    group.bench_function("texist", |b| {
        b.iter_batched_ref(
            || (texist_folds(doc), Vec::with_capacity(actual.len())),
            |(model, out)| {
                run_texist(model, out);
                black_box(out);
            },
            BatchSize::PerIteration,
        );
    });
    group.bench_function("editor_core_interval_tree", |b| {
        b.iter_batched_ref(
            || (core_folds(doc), Vec::with_capacity(expected.len())),
            |(tree, out)| {
                run_core(tree, out);
                black_box(out);
            },
            BatchSize::PerIteration,
        );
    });
}
