use std::{
    hint::black_box,
    ops::Range,
    time::{Duration, Instant},
};

use super::{
    Policy,
    backend::{Backend, shifted},
    trace::{Action, Edit, RowWindow, Trace},
};

#[derive(Default)]
pub struct Counts {
    pub resolutions: u64,
    pub row_positions: u64,
    pub handle_lookups: u64,
    pub hits: u64,
    pub misses: u64,
    pub invalidations: u64,
    pub refreshes: u64,
    pub rebases: u64,
    pub frame_builds: u64,
    pub frame_hits: u64,
    pub frame_invalidations: u64,
    pub frame_translations: u64,
    pub prepares: Vec<Duration>,
    pub reads: Vec<Duration>,
    pub rebuilt_frames: Vec<Duration>,
    pub reused_frames: Vec<Duration>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Frame {
    pub lines: Vec<(usize, usize)>, // (source row, scalar offset), folds can skip rows
    pub end: usize,
    pub folds: Vec<(usize, usize, usize, bool)>,
    pub diagnostics: Vec<(usize, usize, usize)>,
}

impl Frame {
    fn influence(&self) -> Range<usize> {
        self.lines[0]
            .1
            .min(self.folds.first().map_or(usize::MAX, |fold| fold.1))
            ..self.end.max(self.folds.last().map_or(0, |fold| fold.2))
    }

    fn update_inline(&mut self, edits: &[Edit], inserted: usize, eof: bool) {
        let first = edits[0].chars.start;
        // A row start is left-biased even though endpoints are right-biased.
        let line_start = |at| {
            let mut delta = 0;
            for edit in edits {
                if at <= edit.chars.start {
                    break;
                }
                delta += inserted as isize - edit.chars.len() as isize;
            }
            (at as isize + delta) as usize
        };
        let line = self.lines.partition_point(|&(_, at)| at <= first);
        for (_, at) in &mut self.lines[line..] {
            *at = line_start(*at);
        }
        self.end = if eof {
            shifted(self.end, edits, inserted)
        } else {
            line_start(self.end)
        };
        for (_, a, b, _) in &mut self.folds {
            *a = shifted(*a, edits, inserted);
            *b = shifted(*b, edits, inserted);
        }
        for (_, a, b) in &mut self.diagnostics {
            *a = shifted(*a, edits, inserted);
            *b = shifted(*b, edits, inserted);
        }
    }

    fn move_by(&mut self, shift: isize) {
        let add = |n: &mut usize| *n = (*n as isize + shift) as usize;
        self.lines.iter_mut().for_each(|(_, value)| add(value));
        add(&mut self.end);
        for (_, start, end, _) in &mut self.folds {
            add(start);
            add(end);
        }
        for (_, start, end) in &mut self.diagnostics {
            add(start);
            add(end);
        }
    }
}

struct Change<'a> {
    edits: &'a [Edit],
    inserted: usize,
}

pub struct Replay<'a, B, const PROFILE: bool> {
    pub backend: B,
    pub counts: Counts,
    trace: &'a Trace,
    policy: Policy,
    viewport: usize,
    top: usize,
    pub selection: (usize, usize),
    pub live: Vec<bool>,
    pub active: Vec<usize>,
    pub collapsed: Vec<bool>,
    cache: Vec<Option<(usize, usize)>>,
    changes: Vec<Change<'a>>,
    frame: Frame,
    valid_frame: bool,
    scratch: Vec<usize>,
    row_window: Option<&'a RowWindow>,
}

impl<'a, B: Backend, const PROFILE: bool> Replay<'a, B, PROFILE> {
    pub fn new(trace: &'a Trace, policy: Policy, viewport: usize) -> Self {
        let mut counts = Counts::default();
        if PROFILE {
            counts.prepares.reserve(trace.actions.len() * 2);
            counts.reads.reserve(trace.actions.len() * 8);
        }
        Self {
            backend: B::new(trace),
            counts,
            trace,
            policy,
            viewport,
            top: 0,
            selection: (0, 0),
            live: vec![true; trace.anchors.len()],
            active: (0..trace.features.len()).collect(),
            collapsed: vec![false; trace.features.len()],
            cache: if policy == Policy::Persistent && B::CACHE_POSITIONS {
                vec![None; trace.anchors.len()]
            } else {
                Vec::new()
            },
            changes: if policy == Policy::Persistent && B::CACHE_POSITIONS {
                Vec::with_capacity(trace.actions.len())
            } else {
                Vec::new()
            },
            frame: Frame {
                lines: Vec::with_capacity(viewport),
                ..Frame::default()
            },
            valid_frame: false,
            scratch: Vec::with_capacity(viewport + 1),
            row_window: None,
        }
    }

    fn resolve<const FRESH: bool>(&mut self, id: usize) -> usize {
        if !FRESH && !self.cache.is_empty() {
            if let Some((mut at, revision)) = self.cache[id] {
                for change in &self.changes[revision..] {
                    let next = shifted(at, change.edits, change.inserted);
                    if PROFILE && next != at {
                        self.counts.rebases += 1;
                    }
                    at = next;
                }
                self.cache[id] = Some((at, self.changes.len()));
                if PROFILE {
                    self.counts.hits += 1;
                }
                return at;
            }
            if PROFILE {
                self.counts.misses += 1;
                self.counts.refreshes += 1;
            }
        }
        if PROFILE {
            self.counts.resolutions += 1;
            self.counts.handle_lookups += u64::from(B::HANDLE_LOOKUP);
        }
        let at = self.backend.resolve(id);
        if !FRESH && !self.cache.is_empty() {
            self.cache[id] = Some((at, self.changes.len()));
        }
        at
    }

    fn invalidate(&mut self) {
        if self.valid_frame {
            self.valid_frame = false;
            if PROFILE {
                self.counts.invalidations += 1;
                self.counts.frame_invalidations += 1;
            }
        }
    }

    fn edit(
        &mut self,
        edits: &'a [Edit],
        text: &str,
        inserted: usize,
        new_lines: usize,
        retire: Option<usize>,
        selection: Option<(usize, usize)>,
    ) {
        if self.valid_frame {
            let range = self.frame.influence();
            let relevant = &edits[..edits.partition_point(|e| e.chars.start <= range.end)];
            if !relevant.is_empty()
                && relevant
                    .iter()
                    .all(|e| e.chars.end < range.start && e.removed_lines == new_lines)
            {
                let shift: isize = relevant
                    .iter()
                    .map(|e| inserted as isize - e.chars.len() as isize)
                    .sum();
                if shift != 0 {
                    self.frame.move_by(shift);
                    if PROFILE {
                        self.counts.frame_translations += 1;
                    }
                }
            } else if !relevant.is_empty() {
                // Inline edits preserve source row membership. The shared
                // workload guarantees that they do not retire feature endpoints.
                if retire.is_none()
                    && new_lines == 0
                    && relevant.iter().all(|e| e.removed_lines == 0)
                {
                    if relevant.iter().any(|e| e.chars.len() != inserted) {
                        let eof = self.frame.end == self.backend.len()
                            && self.frame.lines.last().unwrap().0 + 1 == self.backend.line_count();
                        self.frame.update_inline(relevant, inserted, eof);
                        if PROFILE {
                            self.counts.frame_translations += 1;
                        }
                    }
                } else {
                    self.invalidate();
                }
            }
        }
        if !self.cache.is_empty() && edits.iter().any(|e| e.chars.len() != inserted) {
            self.changes.push(Change { edits, inserted });
        }
        let retired = retire.map_or(0..0, |block| {
            let (ids, feature) = &self.trace.blocks[block];
            if let Some(feature) = feature {
                let at = self.active.binary_search(feature).unwrap();
                self.active.remove(at);
            }
            for id in ids.clone() {
                self.live[id] = false;
                if !self.cache.is_empty() && self.cache[id].take().is_some() && PROFILE {
                    self.counts.invalidations += 1;
                }
            }
            ids.clone()
        });
        self.backend.edit(edits, text, inserted, new_lines, retired);
        self.selection = selection.unwrap_or_else(|| {
            (
                shifted(self.selection.0, edits, inserted),
                shifted(self.selection.1, edits, inserted),
            )
        });
        let top = self.top.min(self.backend.line_count().saturating_sub(1));
        if self.top != top {
            self.top = top;
            self.invalidate();
        }
    }

    fn prepare<const FRESH: bool>(&mut self, frame: &mut Frame, diagnostics: bool) {
        frame.lines.clear();
        frame.folds.clear();
        frame.diagnostics.clear();
        let total = self.backend.line_count();
        let mut row = self.top;
        let first = self.point(row, 0);
        if PROFILE {
            self.counts.row_positions += 1;
        }

        // The feature index is ordered and surviving folds never overlap each
        // other. Binary search the first fold that could reach this viewport.
        let (mut low, mut high) = (0, self.active.len());
        while low < high {
            let mid = (low + high) / 2;
            let feature = self.trace.features[self.active[mid]];
            if self.resolve::<FRESH>(feature.fold.1) <= first {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        let mut feature_index = low;
        while row < total && frame.lines.len() < self.viewport {
            let end_row = (row + (self.viewport - frame.lines.len())).min(total);
            self.scratch.clear();
            let end = (end_row + 1).min(total);
            if B::STORES_TEXT {
                self.backend.lines(row..end, &mut self.scratch);
            } else {
                let input = self.row_window.expect("missing viewport input");
                let offsets = &input.offsets[row - input.top..end - input.top];
                self.scratch.extend(offsets.iter().map(|&at| at as usize));
            }
            if PROFILE {
                self.counts.row_positions += self.scratch.len() as u64;
            }
            let end = self
                .scratch
                .get(end_row - row)
                .copied()
                .unwrap_or_else(|| self.backend.len());
            while let Some(&id) = self.active.get(feature_index) {
                let feature = self.trace.features[id];
                let start = self.resolve::<FRESH>(feature.fold.0);
                if start >= end {
                    break;
                }
                frame.folds.push((
                    id,
                    start,
                    self.resolve::<FRESH>(feature.fold.1),
                    self.collapsed[id],
                ));
                if diagnostics && !self.collapsed[id] {
                    let diagnostic = self.resolve::<FRESH>(feature.diagnostic.0);
                    let diagnostic_end = self.resolve::<FRESH>(feature.diagnostic.1);
                    if diagnostic_end > first {
                        frame.diagnostics.push((id, diagnostic, diagnostic_end));
                    }
                }
                feature_index += 1;
            }
            let mut fold_index = 0;
            for i in 0..end_row - row {
                let at = self.scratch[i];
                while frame.folds.get(fold_index).is_some_and(|fold| fold.2 <= at) {
                    fold_index += 1;
                }
                let hidden = frame
                    .folds
                    .get(fold_index)
                    .is_some_and(|fold| fold.3 && fold.1 < at && at < fold.2);
                if !hidden {
                    frame.lines.push((row + i, at));
                }
            }
            row = end_row;
            frame.end = end;
        }
        // The fixture's diagnostic is on an interior row of its own
        // function. A collapsed function always hides that row.
        frame
            .diagnostics
            .retain(|&(id, start, _)| start < frame.end && !self.collapsed[id]);
    }

    pub fn observed_frame(&self) -> &Frame {
        &self.frame
    }

    pub fn fresh_frame(&mut self) -> Frame {
        let mut frame = Frame::default();
        self.prepare::<true>(&mut frame, true);
        frame
    }

    pub fn cached_frame(&self) -> Option<&Frame> {
        self.valid_frame.then_some(&self.frame)
    }

    pub fn check_cached_positions(&self, expected: &[Option<usize>]) {
        for (id, entry) in self.cache.iter().enumerate() {
            if let Some((mut at, revision)) = *entry {
                for change in &self.changes[revision..] {
                    at = shifted(at, change.edits, change.inserted);
                }
                assert_eq!(Some(at), expected[id], "cached position {id}");
                assert_eq!(at, self.backend.resolve(id), "fresh position {id}");
            }
        }
    }

    pub fn view_region(&self) -> (usize, usize) {
        (self.top, self.viewport)
    }

    fn point(&self, row: usize, column: usize) -> usize {
        if B::STORES_TEXT {
            self.backend.point(row, column)
        } else {
            let input = self.row_window.expect("missing viewport input");
            input.offsets[row - input.top] as usize + column
        }
    }

    fn consume(&mut self, pass: usize, queries: bool) {
        let start = PROFILE.then(Instant::now);
        match pass {
            0 => {
                black_box((&self.frame.lines, &self.frame.folds, self.frame.end));
            }
            1 => {
                let visible = self.frame.lines.first().map_or(0, |line| line.1)..self.frame.end;
                black_box((
                    self.selection.0.max(visible.start),
                    self.selection.1.min(visible.end),
                ));
                if queries {
                    let (row, at) = self.frame.lines[0];
                    let col = usize::from(
                        self.frame
                            .lines
                            .get(1)
                            .is_some_and(|&(_, next)| next > at + 1),
                    );
                    if PROFILE {
                        self.counts.row_positions += 1;
                    }
                    black_box(self.point(row, col));
                }
            }
            _ => {
                for &(id, start, end) in &self.frame.diagnostics {
                    black_box((id, start, end.min(self.frame.end)));
                }
            }
        }
        if let Some(start) = start {
            self.counts.reads.push(start.elapsed());
        }
    }

    pub fn step(&mut self, action: &'a Action, index: usize) {
        match action {
            Action::Edit {
                edits,
                text,
                inserted,
                added_lines,
                retire,
                selection,
                ..
            } => {
                let (inserted, added_lines) = if B::STORES_TEXT {
                    (
                        text.chars().count(),
                        text.bytes().filter(|&b| b == b'\n').count(),
                    )
                } else {
                    (*inserted, *added_lines)
                };
                self.edit(edits, text, inserted, added_lines, *retire, *selection);
            }
            Action::Select(start, end) => self.selection = (*start, *end),
            Action::Scroll(row) => {
                if self.top != *row {
                    self.top = *row;
                    self.invalidate();
                }
            }
            Action::Jump(feature) => {
                let at = self.resolve::<false>(self.trace.features[*feature].symbol);
                self.selection = (at, at);
            }
            Action::Toggle(feature) => {
                self.collapsed[*feature] = !self.collapsed[*feature];
                if self.frame.folds.iter().any(|fold| fold.0 == *feature) {
                    self.invalidate();
                }
            }
            Action::View { repeats, queries } => {
                if !B::STORES_TEXT {
                    self.row_window = self.trace.row_windows[index].as_ref();
                }
                for index in 0..*repeats {
                    let frame_start = PROFILE.then(Instant::now);
                    let reused = self.policy == Policy::Persistent && self.valid_frame;
                    for pass in 0..3 {
                        let build = match self.policy {
                            Policy::None => true,
                            Policy::Frame => pass == 0,
                            Policy::Persistent => !self.valid_frame,
                        };
                        if build {
                            let start = PROFILE.then(Instant::now);
                            let mut frame = std::mem::take(&mut self.frame);
                            self.prepare::<false>(
                                &mut frame,
                                self.policy != Policy::None || pass == 2,
                            );
                            self.frame = frame;
                            self.valid_frame = self.policy == Policy::Persistent;
                            if let Some(start) = start {
                                self.counts.frame_builds += 1;
                                self.counts.prepares.push(start.elapsed());
                            }
                        } else if PROFILE && pass == 0 {
                            self.counts.frame_hits += 1;
                        }
                        self.consume(pass, *queries && index == 0);
                    }
                    if let Some(start) = frame_start {
                        let elapsed = start.elapsed();
                        if reused {
                            self.counts.reused_frames.push(elapsed);
                        } else {
                            self.counts.rebuilt_frames.push(elapsed);
                        }
                    }
                }
            }
        }
    }
}
