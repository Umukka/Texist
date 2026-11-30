use std::ops::Range;
use texist::model::anchor::AnchorDeleteBehaviour;

use editor_core::{AnchorBias, LineIndex, TextAnchor};
use texist::{
    backends::{
        AdaptiveSumTreeAnchor1D, AnchorBst, AnchorFenwick1D, AnchorFenwickAnchor, AnchorPool1D,
        AnchorPoolAnchor, AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope2D,
        AnchoredRopeFenwick2D, BstAnchor as Anchor, FixedSumTreeAnchor, FixedSumTreeAnchor1D,
        RopeBst2D, StructuralAnchorBst1D, SumTreeAnchor,
    },
    model::{
        AbsolutePosition, BoundsSpan, EditText, Point, PositionSliceBatch, ReadTextSpan, Row,
        SortedAbsolutePositionBatch, StructuralEdit, StructuralEditBatch, TextEdit, TextEditBatch,
        TextOffset, TextSize,
        anchor::{
            AnchorAffinity, AnchorHandle, BatchCreateAnchors, PositionResolution,
            StructuralEditModel,
        },
        unit::{ByteUnit, CharUnit, TextUnit, Utf16Unit},
    },
    sumtree::{SizeIn, bst::BytePosition},
};

use super::trace::{Edit, Trace};

type Position = AbsolutePosition<CharUnit>;
type ByteSpan = BoundsSpan<Position>;

fn span(start: usize, end: usize) -> ByteSpan {
    BoundsSpan::new(Position::new(start as u32), Position::new(end as u32))
}

pub trait Backend {
    const NAME: &'static str;
    const HANDLE_LOOKUP: bool;
    const CACHE_POSITIONS: bool = Self::HANDLE_LOOKUP;
    const STORES_TEXT: bool;
    fn new(trace: &Trace) -> Self;
    fn edit(
        &mut self,
        edits: &[Edit],
        text: &str,
        inserted: usize,
        added_lines: usize,
        retired: Range<usize>,
    );
    fn resolve(&self, id: usize) -> usize;
    fn lines(&self, _: Range<usize>, _: &mut Vec<usize>) {
        unreachable!("anchor-only mode supplies row starts")
    }
    fn len(&self) -> usize;
    fn text(&self, _: Range<usize>) -> String {
        unreachable!("anchor-only mode stores no text")
    }
    fn point(&self, _: usize, _: usize) -> usize {
        unreachable!("anchor-only mode supplies row starts")
    }
    fn utf16_point(&self, _: usize, _: usize) -> usize {
        unreachable!("anchor-only mode stores no Unicode index")
    }
    fn line_count(&self) -> usize;
}

pub trait CursorQueries: Backend {
    fn nearest_with_cursor(&mut self, focus_id: usize, offsets: &[i32]) -> u64;
}

fn nearest_with_cursor<S, U, const MAX_WEIGHT: u32>(
    model: &mut AnchorBst<S, MAX_WEIGHT>,
    focus: Anchor,
    offsets: &[i32],
) -> u64
where
    S: BytePosition<U>,
    S::Summary: SizeIn<U>,
    U: TextUnit,
{
    let mut cursor = model.boundary_cursor::<U>(focus);
    offsets.iter().fold(0, |sum, &offset| {
        sum.wrapping_add(u64::from(cursor.nearest_at_offset(offset)))
    })
}

// Selection offsets follow right affinity through a transaction, clamping
// a covered endpoint to the end of the replacement.
pub fn shifted(at: usize, edits: &[Edit], inserted: usize) -> usize {
    let mut shift = 0;
    for edit in edits {
        if at < edit.chars.start {
            break;
        }
        if at < edit.chars.end {
            return ((edit.chars.start + inserted) as isize + shift) as usize;
        }
        shift += inserted as isize - edit.chars.len() as isize;
    }
    (at as isize + shift) as usize
}

fn create_anchors<U: TextUnit, S: BytePosition<U>, const MAX_WEIGHT: u32>(
    model: &mut AnchorBst<S, MAX_WEIGHT>,
    trace: &Trace,
) -> Vec<Anchor>
where
    S::Summary: SizeIn<U>,
{
    create_anchors_at::<U, S, MAX_WEIGHT>(model, &trace.anchors)
}

fn create_anchors_at<U: TextUnit, S: BytePosition<U>, const MAX_WEIGHT: u32>(
    model: &mut AnchorBst<S, MAX_WEIGHT>,
    positions: &[usize],
) -> Vec<Anchor>
where
    S::Summary: SizeIn<U>,
{
    let mut ids: Vec<_> = (0..positions.len()).collect();
    ids.sort_unstable_by_key(|&id| positions[id]);
    let batch = ids
        .iter()
        .map(|&id| AbsolutePosition::<U>::new(positions[id] as u32))
        .collect::<Box<[_]>>();
    let batch = SortedAbsolutePositionBatch::from_sorted(&batch);
    let mut sorted = vec![Anchor::START_SENTINEL; ids.len()];
    model.batch_create_anchors(
        &batch,
        &mut sorted,
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Destroy,
    );
    let mut anchors = vec![Anchor::START_SENTINEL; ids.len()];
    for (id, handle) in ids.into_iter().zip(sorted) {
        anchors[id] = handle;
    }
    anchors
}

fn char_positions_to_bytes(text: &str, positions: &[usize]) -> Vec<usize> {
    let boundaries: Vec<_> = text
        .char_indices()
        .map(|(byte, _)| byte)
        .chain([text.len()])
        .collect();
    positions.iter().map(|&at| boundaries[at]).collect()
}

fn updated_line_count(lines: usize, edits: &[Edit], added_lines: usize) -> usize {
    lines + added_lines * edits.len() - edits.iter().map(|edit| edit.removed_lines).sum::<usize>()
}

pub struct TexistAnchorBst1D {
    model: StructuralAnchorBst1D,
    anchors: Vec<Anchor>,
    line_count: usize,
}

impl Backend for TexistAnchorBst1D {
    const NAME: &'static str = "texist_anchor_bst";
    const HANDLE_LOOKUP: bool = true;
    const STORES_TEXT: bool = false;

    fn new(trace: &Trace) -> Self {
        let mut model = StructuralAnchorBst1D::with_size(TextSize::new(trace.chars as u32));
        // A structural byte is one abstract position unit. These offsets count
        // Unicode scalars in the trace and do not address a UTF-8 buffer.
        let anchors = create_anchors::<ByteUnit, _, _>(&mut model, trace);
        Self {
            model,
            anchors,
            line_count: trace.lines,
        }
    }

    fn edit(
        &mut self,
        edits: &[Edit],
        _: &str,
        inserted: usize,
        added_lines: usize,
        retired: Range<usize>,
    ) {
        let pos = |at: usize| AbsolutePosition::<ByteUnit>::new(at as u32);
        let size = TextSize::new(inserted as u32);
        if let [edit] = edits {
            let structural = StructuralEdit::new(
                pos(edit.chars.start),
                TextOffset::new(i32::try_from(edit.chars.len()).expect("edit width fits i32")),
                size,
                Box::new([]),
            );
            StructuralEditModel::<AbsolutePosition<ByteUnit>, ByteUnit>::apply_structural_edit(
                &mut self.model,
                structural,
            );
        } else {
            // A rename replaces multiple occurrences of the same spelling.
            let width = edits[0].chars.len();
            debug_assert!(edits.iter().all(|edit| edit.chars.len() == width));
            let starts = edits
                .iter()
                .map(|edit| pos(edit.chars.start))
                .collect::<Box<[_]>>();
            let starts = PositionSliceBatch::new(&starts);
            let structural = StructuralEditBatch::new(
                &starts,
                TextOffset::new(i32::try_from(width).expect("edit width fits i32")),
                size,
                Box::new([]),
            );
            // SAFETY: Trace batches are documented as ascending and disjoint in
            // original-document coordinates; each edit in this fixture shares
            // the same offset, so its normalized ranges remain ordered.
            unsafe {
                StructuralEditModel::<AbsolutePosition<ByteUnit>, ByteUnit>::try_apply_structural_batch_unchecked(
                    &mut self.model,
                    structural,
                )
            }
            .expect("structural batch edit failed");
        }
        self.anchors[retired].fill(Anchor::START_SENTINEL);
        self.line_count = updated_line_count(self.line_count, edits, added_lines);
    }
    fn resolve(&self, id: usize) -> usize {
        let pos: AbsolutePosition<ByteUnit> = self.model.resolve_position(self.anchors[id]);
        pos.raw as usize
    }
    fn len(&self) -> usize {
        self.model.size().raw as usize
    }
    fn line_count(&self) -> usize {
        self.line_count
    }
}

impl CursorQueries for TexistAnchorBst1D {
    fn nearest_with_cursor(&mut self, focus_id: usize, offsets: &[i32]) -> u64 {
        nearest_with_cursor::<_, ByteUnit, { u32::MAX }>(
            &mut self.model,
            self.anchors[focus_id],
            offsets,
        )
    }
}

macro_rules! structural_backend {
    ($adapter:ident, $model:ty, $anchor:ty, $name:literal, $new:expr) => {
pub struct $adapter {
    model: $model,
    anchors: Vec<$anchor>,
    line_count: usize,
}

impl Backend for $adapter {
    const NAME: &'static str = $name;
    const HANDLE_LOOKUP: bool = true;
    const STORES_TEXT: bool = false;

    fn new(trace: &Trace) -> Self {
        let mut model =
            ($new)(TextSize::new(trace.chars as u32));
        let positions = trace
            .anchors
            .iter()
            .map(|&at| AbsolutePosition::<ByteUnit>::new(at as u32))
            .collect::<Box<[_]>>();
        let positions = PositionSliceBatch::new(&positions);
        let mut anchors = vec![<$anchor>::START_SENTINEL; trace.anchors.len()];
        model.batch_create_anchors(&positions, &mut anchors, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy);
        Self {
            model,
            anchors,
            line_count: trace.lines,
        }
    }

    fn edit(
        &mut self,
        edits: &[Edit],
        _: &str,
        inserted: usize,
        added_lines: usize,
        retired: Range<usize>,
    ) {
        let size = TextSize::new(inserted as u32);
        if let [edit] = edits {
            let structural = StructuralEdit::new(
                AbsolutePosition::<ByteUnit>::new(edit.chars.start as u32),
                TextOffset::new(i32::try_from(edit.chars.len()).expect("edit width fits i32")),
                size,
                Box::new([]),
            );
            StructuralEditModel::<AbsolutePosition<ByteUnit>, ByteUnit>::apply_structural_edit(
                &mut self.model,
                structural,
            );
        } else {
            let width = edits[0].chars.len();
            debug_assert!(edits.iter().all(|edit| edit.chars.len() == width));
            let starts = edits
                .iter()
                .map(|edit| AbsolutePosition::<ByteUnit>::new(edit.chars.start as u32))
                .collect::<Box<[_]>>();
            let positions = PositionSliceBatch::new(&starts);
            let structural = StructuralEditBatch::new(
                &positions,
                TextOffset::new(i32::try_from(width).expect("edit width fits i32")),
                size,
                Box::new([]),
            );
            // SAFETY: Trace batches are ascending and disjoint in original
            // coordinates, and all selections have the same width.
            unsafe {
                StructuralEditModel::<AbsolutePosition<ByteUnit>, ByteUnit>::try_apply_structural_batch_unchecked(
                    &mut self.model,
                    structural,
                )
            }
            .expect("structural batch edit failed");
        }
        self.anchors[retired].fill(<$anchor>::START_SENTINEL);
        self.line_count = updated_line_count(self.line_count, edits, added_lines);
    }

    fn resolve(&self, id: usize) -> usize {
        self.model.resolve_position(self.anchors[id]).raw as usize
    }

    fn len(&self) -> usize {
        self.model.size().raw as usize
    }
    fn line_count(&self) -> usize {
        self.line_count
    }
}
    };
}

structural_backend!(
    TexistAnchorFenwick1D,
    AnchorFenwick1D,
    AnchorFenwickAnchor,
    "texist_anchor_fenwick",
    |size| AnchorFenwick1D::with_size(size, TextSize::new(1024))
);
structural_backend!(
    TexistAdaptiveSumTreeAnchor1D,
    AdaptiveSumTreeAnchor1D,
    SumTreeAnchor,
    "texist_adaptive_sumtree_anchor",
    AdaptiveSumTreeAnchor1D::with_size
);
structural_backend!(
    TexistFixedSumTreeAnchor1D,
    FixedSumTreeAnchor1D,
    FixedSumTreeAnchor,
    "texist_fixed_sumtree_anchor",
    |size| FixedSumTreeAnchor1D::with_size(size, TextSize::new(1024))
);
structural_backend!(
    TexistAnchorPool1D,
    AnchorPool1D,
    AnchorPoolAnchor,
    "texist_anchor_pool",
    AnchorPool1D::with_size
);

pub struct Texist {
    rope: RopeBst2D,
    anchors: Vec<Anchor>,
    line_count: usize,
}

impl Texist {
    fn at<U: texist::model::unit::TextUnit>(&self, anchor: Anchor) -> usize
    where
        RopeBst2D: PositionResolution<Anchor, U>,
    {
        let at: AbsolutePosition<U> = self.rope.resolve_position(anchor);
        at.raw as usize
    }
}

impl Backend for Texist {
    const NAME: &'static str = "texist_rope_bst";
    const HANDLE_LOOKUP: bool = true;
    const STORES_TEXT: bool = true;
    fn new(trace: &Trace) -> Self {
        let mut rope = RopeBst2D::from_text(trace.text.as_str());
        let anchors = create_anchors::<CharUnit, _, _>(&mut rope, trace);
        Self {
            rope,
            anchors,
            line_count: trace.lines,
        }
    }

    fn edit(
        &mut self,
        edits: &[Edit],
        text: &str,
        _: usize,
        added_lines: usize,
        retired: Range<usize>,
    ) {
        if let [edit] = edits {
            self.rope.apply_edit(TextEdit::new(
                CharUnit::position(edit.chars.start as u32),
                CharUnit::offset(i32::try_from(edit.chars.len()).expect("edit width fits i32")),
                text,
            ));
        } else {
            let width = edits[0].chars.len();
            debug_assert!(edits.iter().all(|edit| edit.chars.len() == width));
            let starts = edits
                .iter()
                .map(|edit| CharUnit::position(edit.chars.start as u32))
                .collect::<Box<[_]>>();
            let starts = PositionSliceBatch::new(&starts);
            self.rope.apply_batch(TextEditBatch::new(
                &starts,
                CharUnit::offset(i32::try_from(width).expect("edit width fits i32")),
                text,
            ));
        }
        self.anchors[retired].fill(Anchor::START_SENTINEL);
        self.line_count = updated_line_count(self.line_count, edits, added_lines);
    }

    fn resolve(&self, id: usize) -> usize {
        self.at::<CharUnit>(self.anchors[id])
    }

    fn lines(&self, rows: Range<usize>, out: &mut Vec<usize>) {
        self.rope
            .visit_row_starts(rows.start as u32..rows.end as u32, |at: Position| {
                out.push(at.raw as usize)
            });
    }

    fn len(&self) -> usize {
        self.rope.size_in::<CharUnit>().raw as usize
    }
    fn text(&self, range: Range<usize>) -> String {
        self.rope.read_span(span(range.start, range.end))
    }
    fn point(&self, row: usize, column: usize) -> usize {
        let at: Position = self.rope.resolve_position(texist::model::Point::new(
            Row::new(row as u32),
            TextSize::new(column as u32),
        ));
        at.raw as usize
    }

    fn utf16_point(&self, row: usize, column: usize) -> usize {
        let at: AbsolutePosition<Utf16Unit> = self.rope.resolve_position(
            texist::model::Point::new(Row::new(row as u32), TextSize::new(column as u32)),
        );
        at.raw as usize
    }

    fn line_count(&self) -> usize {
        self.line_count
    }
}

impl CursorQueries for Texist {
    fn nearest_with_cursor(&mut self, focus_id: usize, offsets: &[i32]) -> u64 {
        nearest_with_cursor::<_, CharUnit, 1024>(&mut self.rope, self.anchors[focus_id], offsets)
    }
}

macro_rules! combined_backend {
    ($adapter:ident, $model:ty, $anchor:ty, $name:literal) => {
        pub struct $adapter {
            rope: $model,
            anchors: Vec<$anchor>,
            line_count: usize,
        }

        impl Backend for $adapter {
            const NAME: &'static str = $name;
            const HANDLE_LOOKUP: bool = true;
            const STORES_TEXT: bool = true;

            fn new(trace: &Trace) -> Self {
                let byte_anchors = char_positions_to_bytes(&trace.text, &trace.anchors);
                let mut rope = <$model>::from_text(trace.text.as_str());
                let positions = byte_anchors
                    .into_iter()
                    .map(|at| AbsolutePosition::<ByteUnit>::new(at as u32))
                    .collect::<Box<[_]>>();
                let positions = PositionSliceBatch::new(&positions);
                let mut anchors = vec![<$anchor>::START_SENTINEL; trace.anchors.len()];
                rope.batch_create_anchors(
                    &positions,
                    &mut anchors,
                    AnchorAffinity::After,
                    AnchorDeleteBehaviour::Destroy,
                );
                Self {
                    rope,
                    anchors,
                    line_count: trace.lines,
                }
            }

            fn edit(
                &mut self,
                edits: &[Edit],
                text: &str,
                _: usize,
                added_lines: usize,
                retired: Range<usize>,
            ) {
                if let [edit] = edits {
                    self.rope.apply_edit(TextEdit::new(
                        CharUnit::position(edit.chars.start as u32),
                        CharUnit::offset(
                            i32::try_from(edit.chars.len()).expect("edit width fits i32"),
                        ),
                        text,
                    ));
                } else {
                    let width = edits[0].chars.len();
                    debug_assert!(edits.iter().all(|edit| edit.chars.len() == width));
                    let starts = edits
                        .iter()
                        .map(|edit| CharUnit::position(edit.chars.start as u32))
                        .collect::<Box<[_]>>();
                    let starts = PositionSliceBatch::new(&starts);
                    self.rope.apply_batch(TextEditBatch::new(
                        &starts,
                        CharUnit::offset(i32::try_from(width).expect("edit width fits i32")),
                        text,
                    ));
                }
                self.anchors[retired].fill(<$anchor>::START_SENTINEL);
                self.line_count = updated_line_count(self.line_count, edits, added_lines);
            }

            fn resolve(&self, id: usize) -> usize {
                let at: Position = self.rope.resolve_position(self.anchors[id]);
                at.raw as usize
            }

            fn lines(&self, rows: Range<usize>, out: &mut Vec<usize>) {
                self.rope
                    .visit_row_starts::<CharUnit>(rows.start as u32..rows.end as u32, |at| {
                        out.push(at.raw as usize)
                    });
            }

            fn len(&self) -> usize {
                self.rope.size_in::<CharUnit>().raw as usize
            }

            fn text(&self, range: Range<usize>) -> String {
                self.rope.read_span(span(range.start, range.end))
            }

            fn point(&self, row: usize, column: usize) -> usize {
                let at: Position = self.rope.resolve_position(Point::new(
                    Row::new(row as u32),
                    TextSize::new(column as u32),
                ));
                at.raw as usize
            }

            fn utf16_point(&self, row: usize, column: usize) -> usize {
                let at: AbsolutePosition<Utf16Unit> = self.rope.resolve_position(Point::new(
                    Row::new(row as u32),
                    TextSize::new(column as u32),
                ));
                at.raw as usize
            }

            fn line_count(&self) -> usize {
                self.line_count
            }
        }
    };
}

combined_backend!(
    TexistAnchoredAdaptiveSumTreeRope2D,
    AnchoredAdaptiveSumTreeRope2D,
    SumTreeAnchor,
    "texist_anchored_adaptive_sumtree_rope"
);
combined_backend!(
    TexistAnchoredFixedSumTreeRope2D,
    AnchoredFixedSumTreeRope2D,
    FixedSumTreeAnchor,
    "texist_anchored_fixed_sumtree_rope"
);
combined_backend!(
    TexistAnchoredRopeFenwick2D,
    AnchoredRopeFenwick2D,
    AnchorFenwickAnchor,
    "texist_anchored_rope_fenwick"
);

pub struct Core<const WITH_TEXT: bool> {
    index: Option<LineIndex>,
    chars: usize,
    lines: usize,
    anchors: Vec<TextAnchor>,
    order: Vec<usize>,
}

impl<const WITH_TEXT: bool> Backend for Core<WITH_TEXT> {
    const NAME: &'static str = "editor_core";
    const HANDLE_LOOKUP: bool = false;
    const STORES_TEXT: bool = WITH_TEXT;
    fn new(trace: &Trace) -> Self {
        let mut order: Vec<_> = (0..trace.anchors.len()).collect();
        order.sort_unstable_by_key(|&id| trace.anchors[id]);
        Self {
            index: WITH_TEXT.then(|| LineIndex::from_text(&trace.text)),
            chars: trace.chars,
            lines: trace.lines,
            anchors: trace
                .anchors
                .iter()
                .map(|&at| TextAnchor::new(at, AnchorBias::Right))
                .collect(),
            order,
        }
    }

    fn edit(
        &mut self,
        edits: &[Edit],
        text: &str,
        inserted: usize,
        added_lines: usize,
        retired: Range<usize>,
    ) {
        // Snapshot starts let us update each shifted slice once. A transaction
        // with zero net shift on a slice never visits that slice.
        let mut shift = 0;
        let mut previous = self
            .order
            .partition_point(|&id| self.anchors[id].offset < edits[0].chars.start);
        for edit in edits {
            let start = previous
                + self.order[previous..]
                    .partition_point(|&id| self.anchors[id].offset < edit.chars.start);
            let end = start
                + self.order[start..]
                    .partition_point(|&id| self.anchors[id].offset < edit.chars.end);
            if shift != 0 {
                for &id in &self.order[previous..start] {
                    self.anchors[id].offset = (self.anchors[id].offset as isize + shift) as usize;
                }
            }
            if start != end {
                debug_assert!(!retired.is_empty());
                debug_assert!(self.order[start..end].iter().all(|id| retired.contains(id)));
                self.order.drain(start..end);
            }
            shift += inserted as isize - edit.chars.len() as isize;
            previous = start;
        }
        if shift != 0 {
            for &id in &self.order[previous..] {
                self.anchors[id].offset = (self.anchors[id].offset as isize + shift) as usize;
            }
        }
        if WITH_TEXT {
            let index = self.index.as_mut().unwrap();
            for edit in edits.iter().rev() {
                if !edit.chars.is_empty() {
                    index.delete(edit.chars.start, edit.chars.len());
                }
                if !text.is_empty() {
                    index.insert(edit.chars.start, text);
                }
            }
        } else {
            self.chars = (self.chars as isize + shift) as usize;
            self.lines = updated_line_count(self.lines, edits, added_lines);
        }
    }

    fn resolve(&self, id: usize) -> usize {
        self.anchors[id].offset
    }
    fn lines(&self, rows: Range<usize>, out: &mut Vec<usize>) {
        out.extend(rows.map(|row| self.index.as_ref().unwrap().position_to_char_offset(row, 0)));
    }
    fn len(&self) -> usize {
        if WITH_TEXT {
            self.index.as_ref().unwrap().char_count()
        } else {
            self.chars
        }
    }
    fn text(&self, range: Range<usize>) -> String {
        self.index
            .as_ref()
            .unwrap()
            .get_range(range.start, range.len())
    }
    fn point(&self, row: usize, column: usize) -> usize {
        self.index
            .as_ref()
            .unwrap()
            .position_to_char_offset(row, column)
    }
    fn utf16_point(&self, row: usize, column: usize) -> usize {
        // editor-core 0.4.1 exposes scalar and byte coordinates via LineIndex.
        // This fallback is used only by the independent Unicode validator.
        let start = self.index.as_ref().unwrap().position_to_char_offset(row, 0);
        self.index
            .as_ref()
            .unwrap()
            .get_range(0, start)
            .encode_utf16()
            .count()
            + column
    }
    fn line_count(&self) -> usize {
        if WITH_TEXT {
            self.index.as_ref().unwrap().line_count()
        } else {
            self.lines
        }
    }
}
