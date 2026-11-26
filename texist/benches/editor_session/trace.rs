use std::{fmt::Write, ops::Range, sync::Arc};

#[derive(Clone, Copy, Debug)]
pub enum Session {
    Coding,
    Intensive,
    Navigation,
    Stable,
}

#[derive(Clone, Copy, Debug)]
pub struct Case {
    pub name: &'static str,
    pub lines: usize,
    pub density: usize,
    pub session: Session,
    pub frames: Option<usize>,
    pub policy: super::Policy,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Edit {
    pub chars: Range<usize>,
    pub bytes: Range<usize>, // Snapshot byte coordinates for native byte adapters and validation.
    pub removed_lines: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feature {
    pub fold: (usize, usize),
    pub diagnostic: (usize, usize),
    pub symbol: usize,
}

#[derive(PartialEq, Eq)]
pub enum Action {
    Edit {
        kind: &'static str,
        edits: Box<[Edit]>, // Ascending, disjoint snapshot coordinates.
        text: String,
        inserted: usize,
        added_lines: usize,
        retire: Option<usize>,
        selection: Option<(usize, usize)>, // After the edit.
    },
    Select(usize, usize),
    Scroll(usize),
    Jump(usize), // Logical outline entry.
    Toggle(usize),
    View {
        repeats: usize,
        queries: bool,
    },
}

impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Edit { kind, .. } => kind,
            Self::Select(..) => "selection",
            Self::Scroll(_) => "scroll",
            Self::Jump(_) => "jump",
            Self::Toggle(_) => "toggle_fold",
            Self::View { .. } => "viewport_event",
        }
    }
}

/// Source row starts supplied by the editor in the anchor-only benchmark.
#[derive(PartialEq, Eq)]
pub struct RowWindow {
    pub top: usize,
    pub offsets: Arc<[u32]>,
}

pub struct Trace {
    pub text: String,
    pub chars: usize,
    pub row_windows: Vec<Option<RowWindow>>,
    pub anchors: Vec<usize>,
    pub features: Vec<Feature>,
    pub blocks: Vec<(Range<usize>, Option<usize>)>,
    pub actions: Vec<Action>,
    pub lines: usize,
}

struct Block {
    text: String,
    chars: usize,
    lines: usize,
    first_id: usize,
    feature: Option<usize>,
}

impl Block {
    fn update(&mut self) {
        self.chars = self.text.chars().count();
        self.lines = self.text.bytes().filter(|&b| b == b'\n').count();
    }

    fn note(&self) -> Range<usize> {
        let start = self.text.find("let note = \"").unwrap() + "let note = \"".len();
        start..start + self.text[start..].find('"').unwrap()
    }
}

struct Builder {
    blocks: Vec<Block>,
    actions: Vec<Action>,
    selected: usize,
    scroll: usize,
    viewport: usize,
    folds: Vec<Option<usize>>,
}

impl Builder {
    fn origin(&self, block: usize) -> (usize, usize, usize) {
        self.blocks[..block].iter().fold((0, 0, 0), |a, b| {
            (a.0 + b.text.len(), a.1 + b.chars, a.2 + b.lines)
        })
    }

    fn edit(
        &mut self,
        changes: &[(usize, Range<usize>)],
        text: &str,
        retire: Option<usize>,
        caret: bool,
        kind: &'static str,
    ) {
        let edits: Box<[_]> = changes
            .iter()
            .map(|(i, range)| {
                let (byte, scalar, _) = self.origin(*i);
                let old = &self.blocks[*i].text;
                Edit {
                    chars: scalar + old[..range.start].chars().count()
                        ..scalar + old[..range.end].chars().count(),
                    bytes: byte + range.start..byte + range.end,
                    removed_lines: old[range.clone()].bytes().filter(|&b| b == b'\n').count(),
                }
            })
            .collect();
        let selection = caret.then(|| {
            let at = edits[0].chars.start + text.chars().count();
            (at, at)
        });
        for (i, range) in changes.iter().rev() {
            self.blocks[*i].text.replace_range(range.clone(), text);
            self.blocks[*i].update();
        }
        self.actions.push(Action::Edit {
            kind,
            edits,
            text: text.into(),
            inserted: text.chars().count(),
            added_lines: text.bytes().filter(|&byte| byte == b'\n').count(),
            retire,
            selection,
        });
    }

    fn note_edit(&mut self, block: usize, kind: usize, step: usize) {
        let note = self.blocks[block].note();
        let mut at = note.end;
        let tail = &self.blocks[block].text[note.clone()];
        let mut chars = tail.char_indices();
        let first = chars.next().map_or(at, |(i, _)| note.start + i);
        let next = chars.next().map_or(at, |(i, _)| note.start + i);
        let last = tail
            .char_indices()
            .next_back()
            .map_or(at, |(i, _)| note.start + i);
        let (range, text) = match kind {
            0 => (at..at, ["x", " + ", "value", "λ", "🙂", "_"][step % 6]),
            1 if step.is_multiple_of(2) && first != next => (first..next, ""),
            1 if last != at => (last..at, ""),
            1 => (at..at, "x"),
            2 if step % 4 == 0 => (at..at, "_computed"),
            2 => (note, "computed_値🙂"),
            _ => {
                at = self.blocks[block].text.rfind("\n}").unwrap() + 1;
                (at..at, "    if score > 0 {\n        let _ = note;\n    }\n")
            }
        };
        let label = match kind {
            0 => "type",
            1 if step.is_multiple_of(2) => "forward_delete",
            1 => "backspace",
            2 if step % 4 == 0 => "completion",
            2 => "replace_selection",
            _ => "insert_block",
        };
        self.edit(&[(block, range)], text, None, true, label);
    }

    fn pick(&mut self, block: usize, select: bool, step: usize) {
        let (_, at, _) = self.origin(block);
        let source = &self.blocks[block];
        let note = source.note();
        let start = at + source.text[..note.start].chars().count();
        let end = at + source.text[..note.end].chars().count();
        let active = end - step % ((end - start).min(12) + 1);
        let selection = if select {
            (start, active)
        } else {
            (active, active)
        };
        self.actions.push(Action::Select(selection.0, selection.1));
    }

    fn scroll_to(&mut self, row: usize) {
        let lines = self.blocks.iter().map(|block| block.lines).sum::<usize>() + 1;
        self.scroll = row.min(lines.saturating_sub(self.viewport));
        self.actions.push(Action::Scroll(self.scroll));
    }

    fn scroll_to_block(&mut self, block: usize) {
        self.scroll_to(self.origin(block).2.saturating_sub(8));
    }

    fn view(&mut self, repeats: usize, queries: bool) {
        self.actions.push(Action::View { repeats, queries });
    }

    fn coding(&mut self, frames: Option<usize>) {
        let count = self.blocks.len();
        for step in 0..1000 {
            let phase = step % 100;
            if phase == 0 {
                self.selected = count / 3 + (step / 100) % (count / 3);
                self.scroll_to_block(self.selected);
            }
            let b = self.selected;
            let edit = match phase {
                0..40 => {
                    self.note_edit(b, 0, step);
                    true
                }
                40..55 => {
                    self.note_edit(b, 1, step);
                    true
                }
                55..70 => {
                    self.pick(b, false, step);
                    false
                }
                70..80 => {
                    self.pick(b, true, step);
                    false
                }
                80..90 => {
                    self.scroll_to(self.scroll.saturating_add(3));
                    false
                }
                90..95 => {
                    self.note_edit(b, 2, step);
                    true
                }
                _ => {
                    self.note_edit(b, 3, step);
                    true
                }
            };
            match frames {
                Some(n) if edit => self.view(n, false),
                Some(_) => {}
                None if step % 4 == 3 || (80..90).contains(&phase) => {
                    self.view(if step % 16 == 15 { 3 } else { 1 }, step % 20 == 19);
                }
                None => {}
            }
        }
    }

    fn intensive(&mut self) {
        let count = self.blocks.len();
        let mut rename = false;
        for step in 0..500 {
            let active = count / 2 + (step * 19) % (count / 3);
            match step % 5 {
                0 => {
                    let (old, new) = if rename {
                        ("cached_score_long", "shared_score")
                    } else {
                        ("shared_score", "cached_score_long")
                    };
                    let changes: Vec<_> = (0..count)
                        .step_by((count / 24).max(1))
                        .filter_map(|block| {
                            let at = self.blocks[block].text.find(old)?;
                            Some((block, at..at + old.len()))
                        })
                        .collect();
                    self.edit(&changes, new, None, false, "rename");
                    rename = !rename;
                }
                1 => {
                    self.pick(active, true, 0);
                    self.note_edit(active, 2, step);
                }
                2 => {
                    let deleted = step / 5 + 2;
                    let feature = self.blocks[deleted].feature;
                    let end = self.blocks[deleted].text.len();
                    self.edit(
                        &[(deleted, 0..end)],
                        "",
                        Some(deleted),
                        true,
                        "delete_function",
                    );
                    self.folds[deleted] = None;
                    self.scroll_to_block(deleted);
                    if let Some(feature) = feature {
                        // Revisit a surviving neighboring fold after the deleted region.
                        if let Some(neighbor) = self.folds[deleted + 1..].iter().flatten().next() {
                            debug_assert_ne!(feature, *neighbor);
                            self.actions.push(Action::Toggle(*neighbor));
                        }
                    }
                }
                3 => self.note_edit(active, 3, step),
                _ => {
                    let note = self.blocks[active].note();
                    self.edit(
                        &[(active, note.end..note.end)],
                        "_complete()",
                        None,
                        true,
                        "completion",
                    );
                    if let Some(feature) = self.folds[active] {
                        self.actions.push(Action::Toggle(feature));
                    }
                }
            }
            if step % 5 != 2 {
                self.scroll_to_block(active);
            }
            self.view(2, step % 5 == 2);
        }
    }

    fn navigation(&mut self) {
        let count = self.blocks.len();
        let sites: Vec<_> = self
            .folds
            .iter()
            .enumerate()
            .filter_map(|(block, feature)| feature.map(|feature| (block, feature)))
            .collect();
        let mut seed = 0x51f0_8427_u32;
        let mut block = count / 2;
        for step in 0..1000 {
            match step % 20 {
                0 | 10 => {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let (target, feature) = sites[(seed >> 8) as usize % sites.len()];
                    block = target;
                    self.scroll_to_block(block);
                    self.actions.push(Action::Jump(feature));
                }
                1..=5 | 11..=14 => self.scroll_to(self.scroll + 4),
                6 => self.note_edit(block, 0, step),
                7 => self.note_edit((block + count / 3) % count, 0, step), // Away from the viewport.
                8 => {
                    if let Some(feature) = self.folds[block] {
                        self.actions.push(Action::Toggle(feature));
                    }
                }
                15 => self.pick(block, true, step),
                _ => {}
            }
            self.view(if step % 20 >= 16 { 3 } else { 1 }, step % 5 == 0);
        }
    }

    fn stable(&mut self) {
        let count = self.blocks.len();
        let first = count / 2 - 16;
        for step in 0..1000 {
            let block = first + (step / 2) % 32;
            let note = self.blocks[block].note();
            if step.is_multiple_of(2) {
                self.edit(&[(block, note.end..note.end)], "x", None, false, "type");
            } else {
                self.edit(
                    &[(block, note.end - 1..note.end)],
                    "",
                    None,
                    false,
                    "backspace",
                );
            }
            if step % 10 == 9 {
                self.scroll_to_block(block);
                self.pick(block, false, step);
                self.view(1, true);
            }
        }
    }
}

pub fn build(case: Case, viewport: usize) -> Trace {
    let count = (case.lines - 1) / 10;
    let mut text = String::new();
    let mut anchors = Vec::with_capacity(case.density);
    let mut features = Vec::new();
    let mut blocks = Vec::with_capacity(count);
    let mut base = 0;
    let feature_count = if matches!(case.session, Session::Navigation) {
        20 // Same feature positions and actions throughout the density sweep.
    } else {
        (case.density / 5).min(count)
    };
    for i in 0..count {
        let mut source = format!("fn score_{i}(input: i64) -> i64 {{\n");
        let fold_start = source.len() - 2;
        writeln!(source, "    let 値 = input + {};", i % 997).unwrap();
        source.push_str("    let note = \"café🙂\";\n");
        source.push_str("    let score = shared_score(値);\n");
        source.push_str("    if score < 0 {\n");
        let diagnostic_start = source.len() + 8;
        source.push_str("        return score; // keep the signed result\n");
        source.push_str("    }\n");
        writeln!(
            source,
            "    score + note.len() as i64 // {}",
            ["fast path", "generated fallback branch", "résumé"][i % 3]
        )
        .unwrap();
        let fold_end = source.len();
        source.push_str("}\n\n");
        if i + 1 == count {
            for _ in 0..(case.lines - 1) % 10 {
                source.push('\n');
            }
        }
        let first_id = anchors.len();
        let feature = if (i + 1) * feature_count / count > i * feature_count / count {
            let index = features.len();
            for at in [
                3,
                fold_start,
                diagnostic_start,
                diagnostic_start + 12,
                fold_end,
            ] {
                anchors.push(base + source[..at].chars().count());
            }
            features.push(Feature {
                symbol: first_id,
                fold: (first_id + 1, first_id + 4),
                diagnostic: (first_id + 2, first_id + 3),
            });
            Some(index)
        } else {
            None
        };
        let extra = case.density - feature_count * 5;
        let add = (i + 1) * extra / count - i * extra / count;
        // Extra retained marks sample the return expression and comment.
        // They are unrelated to viewport features and stay outside local edits.
        let tail = source[..fold_end].rfind("\n    score + ").unwrap() + 1;
        let tail_start = source[..tail].chars().count();
        for n in 0..add {
            anchors.push(base + tail_start + 1 + n % 20);
        }
        // Feature IDs precede extra marks even when their offsets interleave.
        text.push_str(&source);
        let mut block = Block {
            text: source,
            chars: 0,
            lines: 0,
            first_id,
            feature,
        };
        block.update();
        base += block.chars;
        blocks.push(block);
    }
    let block_info = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            (
                b.first_id
                    ..blocks
                        .get(i + 1)
                        .map_or(anchors.len(), |next| next.first_id),
                b.feature,
            )
        })
        .collect();
    let folds = blocks.iter().map(|b| b.feature).collect();
    let mut builder = Builder {
        blocks,
        actions: Vec::new(),
        selected: 0,
        scroll: 0,
        viewport,
        folds,
    };
    match case.session {
        Session::Coding => builder.coding(case.frames),
        Session::Intensive => builder.intensive(),
        Session::Navigation => builder.navigation(),
        Session::Stable => builder.stable(),
    }
    Trace {
        chars: text.chars().count(),
        text,
        row_windows: Vec::new(),
        anchors,
        features,
        blocks: block_info,
        actions: builder.actions,
        lines: case.lines,
    }
}
