use std::{hint::black_box, mem::MaybeUninit, ops::Range};

use criterion::{BatchSize, Criterion};
use editor_core::{
    AnchorBias, SnippetSession, TextAnchor, TextDelta, TextDeltaEdit, parse_snippet,
};
use texist::{
    anchor::bst::{
        Anchor,
        structural::{StructuralAnchorBst1D, StructuralSegment1D},
    },
    bst::{BoundaryHandle, Bst, Right},
    model::{
        PositionArrayBatch, TextOffset, TextSize,
        anchor::{AnchorAffinity, CreateAnchor, StructuralEdit},
        unit::ByteUnit,
    },
};
use unyk::mem::OutputBuffer;

use super::fixture::{Document, Position, core_marks, resolve, texist_marks};

fn change(start: u32, deleted: &str, inserted: &str) -> TextDeltaEdit {
    TextDeltaEdit {
        start: start as usize,
        deleted_text: deleted.into(),
        inserted_text: inserted.into(),
    }
}

fn delta(before: u32, after: u32, edits: Vec<TextDeltaEdit>) -> TextDelta {
    TextDelta {
        before_char_count: before as usize,
        after_char_count: after as usize,
        edits,
        undo_group_id: None,
    }
}

// Marks are sorted. A delta cannot affect anything strictly before its earliest edit.
fn update_suffix(marks: &mut [TextAnchor], delta: &TextDelta, earliest: usize) {
    let first = marks.partition_point(|anchor| anchor.offset < earliest);
    for anchor in &mut marks[first..] {
        anchor.apply_delta(delta);
    }
}

type Model = StructuralAnchorBst1D;
type AnchorState = (Model, Vec<Anchor>);

fn model_with_marks(len: u32, positions: &[u32]) -> AnchorState {
    let mut model = Model::with_size(len);
    let marks = texist_marks(&mut model, positions);
    (model, marks)
}

fn outline_window(function: usize) -> Range<usize> {
    (function - 3) * 2..(function + 4) * 2
}

fn render_texist((model, marks): &AnchorState, visible: Range<usize>, frame: &mut Vec<u32>) {
    frame.extend(marks[visible].iter().map(|&mark| resolve(model, mark)));
}

fn render_core(marks: &[TextAnchor], visible: Range<usize>, frame: &mut Vec<u32>) {
    frame.extend(marks[visible].iter().map(|mark| mark.offset as u32));
}

struct Typing {
    delta: TextDelta,
    selection: i32,
    inserted: u32,
    repaint: bool,
}

fn typing(criterion: Option<&mut Criterion>, name: &str, doc: &Document) {
    let function = doc.functions.len() * 2 / 3;
    let caret = doc.functions[function].caret;
    let mut locations = doc.outline_positions();
    let caret_index = locations.partition_point(|&at| at < caret);
    locations.insert(caret_index, caret);
    let visible = outline_window(function).start..outline_window(function).end + 1;

    // Type an expression suffix, erase the typo, then finish the expression.
    let mut position = caret;
    let mut size = doc.len();
    let mut reference = doc.text.clone();
    let script: Vec<_> = " + bonusx\u{8} / 2"
        .chars()
        .enumerate()
        .map(|(index, key)| {
            let (start, deleted, inserted) = if key == '\u{8}' {
                (
                    position - 1,
                    &reference[position as usize - 1..position as usize],
                    String::new(),
                )
            } else {
                (position, "", key.to_string())
            };
            let edit = change(start, deleted, &inserted);
            let next_size = size - deleted.len() as u32 + inserted.len() as u32;
            let selection = -(deleted.len() as i32);
            position = start + inserted.len() as u32;
            reference.replace_range(
                start as usize..(start as i32 - selection) as usize,
                &inserted,
            );
            let step = Typing {
                delta: delta(size, next_size, vec![edit]),
                selection,
                inserted: inserted.len() as u32,
                repaint: matches!(index, 3 | 7 | 11 | 13),
            };
            size = next_size;
            step
        })
        .collect();
    assert!(reference.contains("    stage_0 + bonus / 2\n"));

    let run_texist = |state: &mut AnchorState, script: &[Typing], frame: &mut Vec<u32>| {
        for key in script {
            state.0.apply_edit(
                state.1[caret_index],
                TextOffset::new(key.selection),
                TextSize::new(key.inserted),
            );
            if key.repaint {
                render_texist(state, visible.clone(), frame);
            }
        }
    };
    let run_core = |marks: &mut [TextAnchor], script: &[Typing], frame: &mut Vec<u32>| {
        // The active caret's rank is stable. No other mark is in the typed text,
        // so only the caret and the following outline marks can change.
        for key in script {
            for mark in &mut marks[caret_index..] {
                mark.apply_delta(&key.delta);
            }
            if key.repaint {
                render_core(marks, visible.clone(), frame);
            }
        }
    };
    let mut state = model_with_marks(doc.len(), &locations);
    let mut marks = core_marks(&locations, AnchorBias::Right);
    let mut actual_frame = Vec::new();
    let mut expected_frame = Vec::new();
    let mut reference_locations = locations.clone();
    for key in &script {
        run_texist(&mut state, std::slice::from_ref(key), &mut actual_frame);
        run_core(&mut marks, std::slice::from_ref(key), &mut expected_frame);
        for location in &mut reference_locations[caret_index..] {
            *location = location
                .checked_add_signed(key.selection + key.inserted as i32)
                .unwrap();
        }
        assert_eq!(actual_frame, expected_frame);
        assert_eq!(state.0.size() as usize, key.delta.after_char_count);
        for ((&handle, value), &expected) in state.1.iter().zip(&marks).zip(&reference_locations) {
            assert_eq!(resolve(&state.0, handle), expected);
            assert_eq!(value.offset, expected as usize);
        }
    }

    let Some(criterion) = criterion else { return };
    let mut group = criterion.benchmark_group(format!("typing_with_outline/{name}"));
    group.bench_function("texist", |b| {
        b.iter_batched_ref(
            || {
                (
                    model_with_marks(doc.len(), &locations),
                    Vec::with_capacity(actual_frame.len()),
                )
            },
            |(state, frame)| {
                run_texist(state, black_box(&script), frame);
                black_box(frame);
            },
            BatchSize::PerIteration,
        );
    });
    group.bench_function("editor_core", |b| {
        b.iter_batched_ref(
            || {
                (
                    core_marks(&locations, AnchorBias::Right),
                    Vec::with_capacity(expected_frame.len()),
                )
            },
            |(marks, frame)| {
                run_core(marks, black_box(&script), frame);
                black_box(frame);
            },
            BatchSize::PerIteration,
        );
    });
}

fn rename(
    criterion: Option<&mut Criterion>,
    name: &str,
    doc: &Document,
    replacement: &str,
    retain_caret: bool,
) {
    let outline = doc.outline_positions();
    let mut locations = outline.clone();
    let mut visible = outline_window(doc.functions.len() / 2);
    let occurrences: Vec<_> = doc.functions.iter().flat_map(|f| f.calls.iter()).collect();
    let watched = retain_caret.then(|| {
        let caret = occurrences[occurrences.len() / 2].start;
        let index = locations.partition_point(|&position| position < caret);
        locations.insert(index, caret);
        if index < visible.start {
            visible.start += 1;
        }
        if index < visible.end {
            visible.end += 1;
        }
        (index, caret)
    });
    let setup_texist = || {
        let (mut model, mut marks) = model_with_marks(doc.len(), &outline);
        if let Some((index, caret)) = watched {
            let caret = model.create_anchor(Position::new(caret), AnchorAffinity::Before);
            marks.insert(index, caret);
        }
        (model, marks)
    };
    let setup_core = || {
        let mut marks = core_marks(&locations, AnchorBias::Right);
        if let Some((index, _)) = watched {
            marks[index].bias = AnchorBias::Left;
        }
        marks
    };
    let edits: Vec<_> = occurrences
        .iter()
        .rev()
        .map(|range| change(range.start, "normalize", replacement))
        .collect();
    let mut reference = doc.text.clone();
    for &range in occurrences.iter().rev() {
        let range = range.start as usize..range.end as usize;
        assert_eq!(&reference[range.clone()], "normalize");
        reference.replace_range(range, replacement);
    }
    let delta = delta(doc.len(), reference.len() as u32, edits);
    let starts = PositionArrayBatch::<Position>(
        occurrences
            .iter()
            .map(|range| Position::new(range.start))
            .collect(),
    );

    let run_texist = |state: &mut AnchorState, frame: &mut Vec<u32>| {
        <Model as StructuralEdit<Position, ByteUnit>>::batch_apply_edit(
            &mut state.0,
            black_box(&starts),
            TextOffset::new("normalize".len() as i32),
            TextSize::new(replacement.len() as u32),
        );
        render_texist(state, visible.clone(), frame);
    };
    let run_core = |marks: &mut [TextAnchor], frame: &mut Vec<u32>| {
        // The outline endpoints lie outside the replacements. A retained caret
        // at a replacement start has left bias and only follows preceding edits.
        // Walk the sorted snapshot once, accumulating the shift of completed edits.
        let mut edits = black_box(&delta.edits).iter().rev().peekable();
        let first = delta.edits.last().unwrap().start;
        let first_changed = marks.partition_point(|mark| mark.offset < first);
        let mut shift = 0;
        for mark in &mut marks[first_changed..] {
            while edits.peek().is_some_and(|edit| edit.end() <= mark.offset) {
                let edit = edits.next().unwrap();
                shift += edit.inserted_len() - edit.deleted_len();
            }
            mark.offset += shift;
        }
        render_core(marks, visible.clone(), frame);
    };
    let mut state = setup_texist();
    let mut marks = setup_core();
    let mut actual_frame = Vec::new();
    let mut expected_frame = Vec::new();
    run_texist(&mut state, &mut actual_frame);
    run_core(&mut marks, &mut expected_frame);
    assert_eq!(actual_frame, expected_frame);
    assert_eq!(state.0.size() as usize, reference.len());
    let mut native_marks = setup_core();
    for anchor in &mut native_marks {
        anchor.apply_delta(&delta);
    }
    assert_eq!(marks, native_marks);
    for ((&handle, mark), &original) in state.1.iter().zip(&marks).zip(&locations) {
        let preceding = occurrences.partition_point(|range| range.end <= original);
        let expected = original as usize + preceding * (replacement.len() - "normalize".len());
        assert_eq!(resolve(&state.0, handle) as usize, expected);
        assert_eq!(mark.offset, expected);
    }

    let Some(criterion) = criterion else { return };
    let workflow = if retain_caret {
        "rename_with_retained_caret"
    } else if replacement.len() == "normalize".len() {
        "rename_same_length"
    } else {
        "rename_with_outline"
    };
    let mut group = criterion.benchmark_group(format!("{workflow}/{name}"));
    group.bench_function("texist", |b| {
        b.iter_batched_ref(
            || (setup_texist(), Vec::with_capacity(visible.len())),
            |(state, frame)| {
                run_texist(state, frame);
                black_box(frame);
            },
            BatchSize::PerIteration,
        );
    });
    group.bench_function("editor_core_sorted_delta", |b| {
        b.iter_batched_ref(
            || (setup_core(), Vec::with_capacity(visible.len())),
            |(marks, frame)| {
                run_core(marks, frame);
                black_box(frame);
            },
            BatchSize::PerIteration,
        );
    });
}

type Tree = Bst<StructuralSegment1D>;

fn tree_with_marks(len: u32, positions: &[u32]) -> (Tree, Vec<BoundaryHandle>) {
    let mut tree = Tree::with_root(StructuralSegment1D::new(len));
    let mut output = vec![MaybeUninit::uninit(); positions.len()];
    tree.create_boundary_at_sorted_positions::<ByteUnit>(positions, OutputBuffer::new(&mut output));
    // The batch initializes one output slot per input position.
    let boundaries = output
        .into_iter()
        .map(|slot| unsafe { slot.assume_init() })
        .collect();
    (tree, boundaries)
}

// A single selection drag snaps to nearby token edges in the active function.
fn snap_selection(criterion: Option<&mut Criterion>, name: &str, doc: &Document) {
    let function = &doc.functions[doc.functions.len() / 2];
    let word_start = function.start + "fn ".len() as u32;
    let mut positions = Vec::new();
    let bytes = doc.text.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        if !byte.is_ascii_whitespace() {
            if index == 0 || bytes[index - 1].is_ascii_whitespace() {
                positions.push(index as u32);
            }
            if index + 1 == bytes.len() || bytes[index + 1].is_ascii_whitespace() {
                positions.push(index as u32 + 1);
            }
        }
    }
    let focus = positions.binary_search(&word_start).unwrap();
    let offsets = [-2, 0, 2, 5, 7, 8, 12, 18, 13, 7];
    let (tree, boundaries) = tree_with_marks(doc.len(), &positions);
    let marks = core_marks(&positions, AnchorBias::Left);
    let count = offsets.len();
    let run_texist = |offsets: &[i32], snapped: &mut Vec<u32>| {
        let mut cursor = tree
            .session(boundaries[focus])
            .boundary_cursor::<ByteUnit>();
        snapped.extend(
            offsets
                .iter()
                .map(|&offset| cursor.nearest_at_offset(offset)),
        );
    };
    let run_core = |offsets: &[i32], snapped: &mut Vec<u32>| {
        let origin = marks[focus].offset;
        let mut next = focus;
        for &offset in offsets {
            let at = origin.checked_add_signed(offset as isize).unwrap();
            while next > 0 && marks[next - 1].offset >= at {
                next -= 1;
            }
            while next < marks.len() && marks[next].offset < at {
                next += 1;
            }
            let left = next.checked_sub(1).map_or(0, |i| marks[i].offset);
            let right = marks
                .get(next)
                .map_or(doc.len() as usize, |mark| mark.offset);
            let nearest = if at - left <= right - at { left } else { right };
            snapped.push(nearest as u32);
        }
    };
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    run_texist(&offsets, &mut actual);
    run_core(&offsets, &mut expected);
    assert_eq!(actual, expected);
    for (offset, selected) in offsets.into_iter().zip(&actual) {
        let target = word_start.checked_add_signed(offset).unwrap();
        let nearest = positions
            .iter()
            .min_by_key(|&&at| at.abs_diff(target))
            .unwrap();
        assert_eq!(selected, nearest);
    }

    let Some(criterion) = criterion else { return };
    let mut group = criterion.benchmark_group(format!("snap_selection_drag/{name}"));
    group.bench_function("texist_boundary_cursor", |b| {
        let mut snapped = Vec::with_capacity(count);
        b.iter(|| {
            snapped.clear();
            run_texist(black_box(&offsets), &mut snapped);
            black_box(&snapped);
        });
    });
    group.bench_function("editor_core_cached_index", |b| {
        let mut snapped = Vec::with_capacity(count);
        b.iter(|| {
            snapped.clear();
            run_core(black_box(&offsets), &mut snapped);
            black_box(&snapped);
        });
    });
}

// Insert one completion and register its known field boundaries as a sorted batch.
fn accept_completion(criterion: Option<&mut Criterion>, name: &str, doc: &Document) {
    let caret = doc.functions[doc.functions.len() / 2].caret;
    let mut positions = doc.outline_positions();
    let focus = positions.partition_point(|&position| position < caret);
    positions.insert(focus, caret);
    let template = parse_snippet(" + clamp(${1:low}, ${2:high})$0");
    let size = template.text.len() as u32;
    let positions_in_snippet: Vec<_> = template
        .tabstops
        .iter()
        .flat_map(|tabstop| {
            tabstop
                .ranges
                .iter()
                .flat_map(|range| [range.start as u32, range.end as u32])
        })
        .chain(std::iter::once(template.final_offset as u32))
        .collect();
    assert!(
        positions_in_snippet.is_sorted(),
        "fixture fields are in source order"
    );
    let field_count = positions_in_snippet.len();
    let text_delta = delta(
        doc.len(),
        doc.len() + size,
        vec![change(caret, "", &template.text)],
    );
    let setup_core = || {
        let mut marks = core_marks(&positions, AnchorBias::Right);
        marks[focus].bias = AnchorBias::Left;
        marks
    };
    let run_texist = |(tree, marks): &mut (Tree, Vec<BoundaryHandle>),
                      field_positions: &mut [u32],
                      fields: &mut [MaybeUninit<BoundaryHandle>]| {
        let mut session = tree.session_mut(marks[focus]);
        let start = session.resolve_boundary::<ByteUnit>();
        session.insert_segment::<Right>(StructuralSegment1D::new(black_box(size)));

        for (absolute, &offset) in field_positions
            .iter_mut()
            .zip(black_box(&positions_in_snippet))
        {
            *absolute = start + offset;
        }
        tree.create_boundary_at_sorted_positions::<ByteUnit>(
            field_positions,
            OutputBuffer::new(fields),
        );
    };
    let run_core = |marks: &mut [TextAnchor]| {
        update_suffix(marks, black_box(&text_delta), caret as usize);
        SnippetSession::new(marks[focus].offset, black_box(&template)).unwrap()
    };

    let mut state = tree_with_marks(doc.len(), &positions);
    let mut field_positions = vec![0; field_count];
    let mut fields = vec![MaybeUninit::uninit(); field_count];
    run_texist(&mut state, &mut field_positions, &mut fields);
    let mut marks = setup_core();
    assert_eq!(
        run_core(&mut marks),
        SnippetSession::new(caret as usize, &template).unwrap()
    );
    assert_eq!(state.0.size_in::<ByteUnit>(), doc.len() + size);
    for ((handle, mark), original) in state.1.into_iter().zip(marks).zip(&positions) {
        let expected = original + if *original > caret { size } else { 0 };
        assert_eq!(state.0.resolve_boundary::<ByteUnit>(handle), expected);
        assert_eq!(mark.offset, expected as usize);
    }
    for (slot, &offset) in fields.into_iter().zip(&positions_in_snippet) {
        // The batch wrote every output slot.
        let handle = unsafe { slot.assume_init() };
        assert_eq!(state.0.resolve_boundary::<ByteUnit>(handle), caret + offset);
    }

    let Some(criterion) = criterion else { return };
    let mut group = criterion.benchmark_group(format!("accept_completion/{name}"));
    group.bench_function("texist_sorted_batch", |b| {
        b.iter_batched_ref(
            || {
                (
                    tree_with_marks(doc.len(), &positions),
                    vec![0; field_count],
                    vec![MaybeUninit::uninit(); field_count],
                )
            },
            |(state, field_positions, fields)| {
                run_texist(state, field_positions, fields);
                black_box((state, fields));
            },
            BatchSize::PerIteration,
        );
    });
    group.bench_function("editor_core_snippet", |b| {
        b.iter_batched_ref(
            || (setup_core(), None),
            |(marks, snippet)| {
                *snippet = Some(run_core(marks));
                black_box((marks, snippet));
            },
            BatchSize::PerIteration,
        );
    });
}

fn paint_outline_ranges(
    count: usize,
    viewport: &Range<u32>,
    selection: &Range<u32>,
    read: impl Fn(usize) -> u32,
    paint: &mut Vec<u32>,
) {
    // Layout, clipping, and selection decoration are independent consumers.
    for index in (0..count).step_by(2) {
        paint.push(read(index + 1) - read(index));
    }
    for index in (0..count).step_by(2) {
        paint.push(
            read(index + 1)
                .min(viewport.end)
                .saturating_sub(read(index).max(viewport.start)),
        );
    }
    for index in (0..count).step_by(2) {
        paint.push(
            read(index + 1)
                .min(selection.end)
                .saturating_sub(read(index).max(selection.start)),
        );
    }
}

fn paint_outline(criterion: Option<&mut Criterion>, name: &str, doc: &Document) {
    let locations = doc.outline_positions();
    let function = doc.functions.len() / 2;
    let visible = outline_window(function);
    let viewport = locations[visible.start] + 12..locations[visible.end - 1] - 12;
    let selection = doc.functions[function].start..doc.functions[function + 1].end;
    let (model, marks) = model_with_marks(doc.len(), &locations);
    let core = core_marks(&locations[visible.clone()], AnchorBias::Right);
    let marks = &marks[visible];
    let mut prepared = Vec::with_capacity(marks.len());
    let run_frame = |marks: &[Anchor], prepared: &mut Vec<Position>, paint: &mut Vec<u32>| {
        prepared.clear();
        model.resolve_anchor_frame(marks, prepared);
        paint_outline_ranges(
            marks.len(),
            &viewport,
            &selection,
            |i| prepared[i].raw,
            paint,
        );
    };
    let mut actual = Vec::new();
    run_frame(marks, &mut prepared, &mut actual);
    let mut expected = Vec::new();
    paint_outline_ranges(
        core.len(),
        &viewport,
        &selection,
        |i| core[i].offset as u32,
        &mut expected,
    );
    assert_eq!(actual, expected);
    let mut paint = Vec::with_capacity(expected.len());

    let Some(criterion) = criterion else { return };
    let mut group = criterion.benchmark_group(format!("paint_outline_viewport/{name}"));
    group.bench_function("texist_frame", |b| {
        b.iter(|| {
            paint.clear();
            run_frame(black_box(marks), &mut prepared, &mut paint);
            black_box(&paint);
        });
    });
    group.bench_function("texist_reuse_frame", |b| {
        b.iter(|| {
            paint.clear();
            let prepared = black_box(&prepared);
            paint_outline_ranges(
                prepared.len(),
                &viewport,
                &selection,
                |i| prepared[i].raw,
                &mut paint,
            );
            black_box(&paint);
        });
    });
    group.bench_function("texist_resolve_per_pass", |b| {
        b.iter(|| {
            paint.clear();
            let marks = black_box(marks);
            paint_outline_ranges(
                marks.len(),
                &viewport,
                &selection,
                |i| resolve(&model, marks[i]),
                &mut paint,
            );
            black_box(&paint);
        });
    });
    group.bench_function("editor_core", |b| {
        b.iter(|| {
            paint.clear();
            let core = black_box(&core);
            paint_outline_ranges(
                core.len(),
                &viewport,
                &selection,
                |i| core[i].offset as u32,
                &mut paint,
            );
            black_box(&paint);
        });
    });
}

fn clustered_cuts(criterion: Option<&mut Criterion>, doc: &Document) {
    let function = &doc.functions[doc.functions.len() / 2];
    let focus = function.start + 3;
    let targets: Vec<_> = (focus + 1..=focus + 12).collect();
    let setup = || tree_with_marks(doc.len(), &[function.start, focus, function.end]).0;
    let run = |tree: &mut Tree, compact: bool, out: &mut Vec<BoundaryHandle>| {
        for &position in &black_box(&targets)[..6] {
            out.push(tree.create_boundary_at_absolute_position::<ByteUnit>(position));
        }
        if compact {
            tree.rebalance_tree();
        }
        for &position in &black_box(&targets)[6..] {
            out.push(tree.create_boundary_at_absolute_position::<ByteUnit>(position));
        }
    };
    for compact in [false, true] {
        let mut state = setup();
        let mut out = Vec::new();
        run(&mut state, compact, &mut out);
        for (handle, &position) in out.into_iter().zip(&targets) {
            assert_eq!(state.resolve_boundary::<ByteUnit>(handle), position);
        }
    }
    let Some(criterion) = criterion else { return };
    let mut group = criterion.benchmark_group("clustered_cut_growth");
    for (lane, compact) in [("incremental", false), ("repack_between_passes", true)] {
        group.bench_function(lane, |b| {
            b.iter_batched_ref(
                || (setup(), Vec::with_capacity(targets.len())),
                |(state, out)| {
                    run(state, compact, out);
                    black_box((state, out));
                },
                BatchSize::PerIteration,
            );
        });
    }
}

pub fn bench(mut criterion: Option<&mut Criterion>, name: &str, doc: &Document) {
    typing(criterion.as_deref_mut(), name, doc);
    rename(
        criterion.as_deref_mut(),
        name,
        doc,
        "normalize_score",
        false,
    );
    rename(criterion.as_deref_mut(), name, doc, "normalize_score", true);
    rename(criterion.as_deref_mut(), name, doc, "canonical", false);
    snap_selection(criterion.as_deref_mut(), name, doc);
    accept_completion(criterion.as_deref_mut(), name, doc);
    paint_outline(criterion.as_deref_mut(), name, doc);
    if name == "module" {
        clustered_cuts(criterion, doc);
    }
}
