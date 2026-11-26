use super::{
    Policy,
    backend::Backend,
    replay::{Frame, Replay},
    trace::{Action, RowWindow, Trace},
};

pub struct Reference {
    text: String,
    lines: Vec<usize>,
    anchors: Vec<Option<usize>>,
    selection: (usize, usize),
    top: usize,
    collapsed: Vec<Option<bool>>,
}

fn lines(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(
            text.chars()
                .enumerate()
                .filter_map(|(i, c)| (c == '\n').then_some(i + 1)),
        )
        .collect()
}

impl Reference {
    fn new(trace: &Trace) -> Self {
        Self {
            text: trace.text.clone(),
            lines: lines(&trace.text),
            anchors: trace.anchors.iter().copied().map(Some).collect(),
            selection: (0, 0),
            top: 0,
            collapsed: vec![Some(false); trace.features.len()],
        }
    }

    fn step(&mut self, trace: &Trace, action: &Action) {
        match action {
            Action::Edit {
                edits,
                text,
                retire,
                selection,
                ..
            } => {
                let added = text.chars().count();
                if let Some(block) = retire {
                    let (ids, feature) = &trace.blocks[*block];
                    for at in self.anchors[ids.clone()].iter_mut() {
                        let value = at.take().expect("retire a live mark");
                        assert!(edits.iter().any(|edit| edit.chars.contains(&value)));
                    }
                    if let Some(feature) = feature {
                        self.collapsed[*feature] = None;
                    }
                }
                for edit in edits.iter().rev() {
                    assert_eq!(
                        self.text[edit.bytes.clone()]
                            .bytes()
                            .filter(|&byte| byte == b'\n')
                            .count(),
                        edit.removed_lines
                    );
                    self.text.replace_range(edit.bytes.clone(), text);
                    let start = edit.chars.start;
                    let end = edit.chars.end;
                    let map = |at: usize| {
                        if at < start {
                            at
                        } else if at >= end {
                            at - (end - start) + added
                        } else {
                            start + added
                        }
                    };
                    for at in self.anchors.iter_mut().flatten() {
                        assert!(
                            !edit.chars.contains(at),
                            "fixture edits must retire covered marks"
                        );
                        *at = map(*at);
                    }
                    self.selection = (map(self.selection.0), map(self.selection.1));
                }
                if let Some(selection) = selection {
                    self.selection = *selection;
                }

                // Reference line table is rebuilt directly from the document
                // whenever a newline changes. Otherwise update existing starts.
                if text.contains('\n') || edits.iter().any(|e| e.removed_lines != 0) {
                    self.lines = lines(&self.text);
                } else {
                    for edit in edits.iter().rev() {
                        for at in &mut self.lines {
                            if *at > edit.chars.start {
                                assert!(*at >= edit.chars.end);
                                *at = *at - edit.chars.len() + added;
                            }
                        }
                    }
                }
                self.top = self.top.min(self.lines.len() - 1);
            }
            Action::Select(start, end) => self.selection = (*start, *end),
            Action::Scroll(row) => self.top = *row,
            Action::Jump(feature) => {
                let at = self.anchors[trace.features[*feature].symbol].unwrap();
                self.selection = (at, at);
            }
            Action::Toggle(feature) => {
                let value = self.collapsed[*feature].as_mut().unwrap();
                *value = !*value;
            }
            Action::View { .. } => {}
        }
    }

    fn frame(&self, trace: &Trace, viewport: usize, len: usize) -> Frame {
        let left = self.lines[self.top];
        let candidates = self
            .collapsed
            .iter()
            .enumerate()
            .filter_map(|(id, collapsed)| {
                let (start, end) = trace.features[id].fold;
                collapsed.map(|collapsed| {
                    (
                        id,
                        self.anchors[start].unwrap(),
                        self.anchors[end].unwrap(),
                        collapsed,
                    )
                })
            })
            .filter(|fold| fold.2 > left);
        let mut nearby = candidates.peekable();
        let mut frame = Frame::default();
        for row in self.top..self.lines.len() {
            let at = self.lines[row];
            let next = self.lines.get(row + 1).copied().unwrap_or(len);
            while nearby.peek().is_some_and(|fold| fold.1 < next) {
                frame.folds.push(nearby.next().unwrap());
            }
            let hidden = frame
                .folds
                .last()
                .is_some_and(|fold| fold.3 && fold.1 < at && at < fold.2);
            if !hidden {
                frame.lines.push((row, at));
            }
            frame.end = next;
            if frame.lines.len() == viewport {
                break;
            }
        }
        for &(id, _, _, collapsed) in &frame.folds {
            let (a, b) = trace.features[id].diagnostic;
            let (a, b) = (self.anchors[a].unwrap(), self.anchors[b].unwrap());
            if !collapsed && b > left && a < frame.end {
                frame.diagnostics.push((id, a, b));
            }
        }
        frame
    }
}

fn step_and_check<'a, B: Backend>(
    state: &mut Replay<'a, B, false>,
    reference: &Reference,
    trace: &Trace,
    action: &'a Action,
    step: usize,
    full: bool,
    len: usize,
) {
    state.step(action, step);
    let backend = &state.backend;
    assert_eq!(backend.len(), len, "{} length", B::NAME);
    assert_eq!(
        backend.line_count(),
        reference.lines.len(),
        "{} lines",
        B::NAME
    );
    assert_eq!(state.selection, reference.selection);
    assert_eq!(state.view_region().0, reference.top);
    let last_row = reference.lines.len() - 1;
    if full && B::STORES_TEXT {
        assert_eq!(backend.point(last_row, 0), reference.lines[last_row]);
        assert!(
            backend.text(0..len) == reference.text,
            "{} full document",
            B::NAME
        );
        let row = (last_row / 3 + step) % reference.lines.len();
        let start = reference.lines[row];
        let end = reference.lines.get(row + 1).copied().map_or(len, |p| p - 1);
        let col = (end - start).min(22);
        let utf16 = |n| {
            reference
                .text
                .chars()
                .take(n)
                .map(char::len_utf16)
                .sum::<usize>()
        };
        let units = utf16(start + col) - utf16(start);
        assert_eq!(backend.point(row, col), start + col);
        assert_eq!(backend.utf16_point(row, units), utf16(start + col));
    }
    if full {
        for (id, expected) in reference.anchors.iter().enumerate() {
            assert_eq!(state.live[id], expected.is_some());
            if let Some(expected) = *expected {
                assert_eq!(state.backend.resolve(id), expected, "{} mark {id}", B::NAME);
            }
        }
    }
    if let Action::Edit { edits, text, .. } = action
        && B::STORES_TEXT
    {
        let mut shift = 0;
        for edit in edits {
            let start = (edit.chars.start as isize + shift) as usize;
            let count = text.chars().count();
            let window = start.saturating_sub(4)..(start + count + 4).min(len);
            // Converting with the backend-independent byte snapshot avoids
            // scanning the entire reference text for each local assertion.
            let before = edit.bytes.start;
            let byte_shift: isize = edits
                .iter()
                .take_while(|e| e.bytes.start < before)
                .map(|e| text.len() as isize - e.bytes.len() as isize)
                .sum();
            let byte = (before as isize + byte_shift) as usize;
            let left = reference.text[..byte]
                .char_indices()
                .rev()
                .nth(start - window.start - usize::from(start > window.start))
                .map_or(
                    byte,
                    |(offset, _)| if start == window.start { byte } else { offset },
                );
            let right = reference.text[byte + text.len()..]
                .char_indices()
                .nth(window.end - start - count)
                .map_or(reference.text.len(), |(offset, _)| {
                    byte + text.len() + offset
                });
            assert_eq!(
                state.backend.text(window),
                reference.text[left..right],
                "{} edited text",
                B::NAME
            );
            shift += count as isize - edit.chars.len() as isize;
        }
    }
    if matches!(action, Action::View { .. }) {
        let expected = reference.frame(trace, state.view_region().1, len);
        assert_eq!(state.observed_frame(), &expected, "{} viewport", B::NAME);
        assert_eq!(state.fresh_frame(), expected, "{} fresh viewport", B::NAME);
    } else if state.cached_frame().is_some() {
        let expected = reference.frame(trace, state.view_region().1, len);
        assert_eq!(
            state.cached_frame(),
            Some(&expected),
            "{} retained viewport",
            B::NAME
        );
    }
    if full {
        // Check cached entries without warming positions the replay has yet to touch.
        state.check_cached_positions(&reference.anchors);
    }
}

/// Compute the editor's source row inputs with the independent reference.
/// Only viewport events carry slices, and consecutive identical windows share
/// storage. Feature endpoints and fold visibility are still resolved by the
/// timed replay.
pub fn prepare_row_windows(trace: &mut Trace, viewport: usize) {
    let mut reference = Reference::new(trace);
    let mut len = trace.chars;
    let mut recent: Option<RowWindow> = None;
    trace.row_windows = trace
        .actions
        .iter()
        .map(|action| {
            reference.step(trace, action);
            if let Action::Edit {
                edits,
                inserted,
                added_lines,
                text,
                ..
            } = action
            {
                assert_eq!(*inserted, text.chars().count());
                assert_eq!(*added_lines, text.bytes().filter(|&b| b == b'\n').count());
                assert!(
                    edits
                        .iter()
                        .all(|edit| edit.chars.len() == edits[0].chars.len())
                );
                len = len + inserted * edits.len()
                    - edits.iter().map(|edit| edit.chars.len()).sum::<usize>();
            }
            if !matches!(action, Action::View { .. }) {
                return None;
            }
            let frame = reference.frame(trace, viewport, len);
            let end = if frame.lines.len() < viewport {
                reference.lines.len()
            } else {
                (frame.lines.last().unwrap().0 + 2).min(reference.lines.len())
            };
            let source = &reference.lines[reference.top..end];
            let offsets = if let Some(window) = &recent
                && window.top == reference.top
                && window.offsets.len() == source.len()
                && window
                    .offsets
                    .iter()
                    .zip(source)
                    .all(|(&a, &b)| a as usize == b)
            {
                window.offsets.clone()
            } else {
                source
                    .iter()
                    .map(|&at| u32::try_from(at).expect("row offset exceeds u32"))
                    .collect()
            };
            recent = Some(RowWindow {
                top: reference.top,
                offsets: std::sync::Arc::clone(&offsets),
            });
            Some(RowWindow {
                top: reference.top,
                offsets,
            })
        })
        .collect();
}

pub trait ValidateReplay<'a> {
    fn check_step(
        &mut self,
        reference: &Reference,
        trace: &Trace,
        action: &'a Action,
        step: usize,
        full: bool,
        len: usize,
    );
}

impl<'a, B: Backend> ValidateReplay<'a> for Replay<'a, B, false> {
    fn check_step(
        &mut self,
        reference: &Reference,
        trace: &Trace,
        action: &'a Action,
        step: usize,
        full: bool,
        len: usize,
    ) {
        step_and_check(self, reference, trace, action, step, full, len);
    }
}

pub fn replay<B: Backend + 'static>(
    trace: &Trace,
    policy: Policy,
    viewport: usize,
) -> Box<dyn ValidateReplay<'_> + '_> {
    Box::new(Replay::<B, false>::new(trace, policy, viewport))
}

pub fn validate<'a>(trace: &'a Trace, states: &mut [Box<dyn ValidateReplay<'a> + 'a>]) {
    let mut reference = Reference::new(trace);
    let mut len = trace.chars;
    for (step, action) in trace.actions.iter().enumerate() {
        reference.step(trace, action);
        if let Action::Edit { edits, text, .. } = action {
            len = len + text.chars().count() * edits.len()
                - edits.iter().map(|e| e.chars.len()).sum::<usize>();
        }
        let full = step % 113 == 0 || step + 1 == trace.actions.len();
        for state in &mut *states {
            state.check_step(&reference, trace, action, step, full, len);
        }
    }
}
