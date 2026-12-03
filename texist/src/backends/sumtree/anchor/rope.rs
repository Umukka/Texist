//! UTF-8 specialization of the generic anchored sum tree.

use std::{
    io::{self, Read, Write},
    ops::Range,
};

use super::{Anchor, AnchoredAdaptiveSumTree, Leaf, SumTreeAnchorSegment};
use crate::{
    backends::{
        SumTreeSegment,
        text::{RopeRows, TextMetadata, split_text},
    },
    model::{
        AbsolutePosition, LineEnd, LineStart, LoadFromReader, MoveAnchorToError, Point,
        PositionError, ReadTextPosition, ReadTextSpan, Row, TextLineCount, TextLineIndex,
        VisitTextLines, WriteText,
        anchor::{MoveAnchorTo, PositionResolution},
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{AdaptiveSumTree, SizeIn},
};

/// Maximum text leaf size in bytes.
pub const MAX_LEAF_BYTES: usize = 2048;
/// A UTF-8 rope with packed anchors in its text leaves.
pub type AnchoredAdaptiveSumTreeRope<R> = AnchoredAdaptiveSumTree<SumTreeSegment<R>>;
/// A rope with anchors and byte, scalar, and UTF-16 coordinates.
pub type AnchoredAdaptiveSumTreeRope1D = AnchoredAdaptiveSumTreeRope<()>;
/// A rope with anchors that also indexes lines.
pub type AnchoredAdaptiveSumTreeRope2D = AnchoredAdaptiveSumTreeRope<u32>;

impl<R: RopeRows, U: TextUnit> SumTreeAnchorSegment<U> for SumTreeSegment<R> {
    fn byte_at(&self, position: u32) -> Option<u32> {
        U::try_byte_position_in(self.as_ref(), position)
    }

    fn units_at_byte(&self, byte: u32) -> Option<u32> {
        U::try_measure_str(self.as_ref().get(..byte as usize)?)
    }
}

impl<S: AsRef<str>> AsRef<str> for Leaf<S> {
    fn as_ref(&self) -> &str {
        self.segment.as_ref()
    }
}

impl<R: RopeRows> AnchoredAdaptiveSumTreeRope<R> {
    pub fn from_text(text: impl Into<String>) -> Self {
        let text = text.into();
        assert!(u32::try_from(text.len()).is_ok(), "text size overflow");
        Self::from_valid_segments(
            split_text(text, MAX_LEAF_BYTES)
                .into_iter()
                .map(SumTreeSegment::from),
        )
    }
}
impl AnchoredAdaptiveSumTreeRope2D {
    pub fn visit_row_starts<U: TextUnit>(
        &self,
        rows: Range<u32>,
        visit: impl FnMut(AbsolutePosition<U>),
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.tree
            .try_visit_row_starts(rows, visit)
            .expect("invalid row range");
    }
}

impl<R: RopeRows> Default for AnchoredAdaptiveSumTreeRope<R> {
    fn default() -> Self {
        Self::from_text("")
    }
}

impl<R: RopeRows> LoadFromReader for AnchoredAdaptiveSumTreeRope<R> {
    fn try_from_reader(mut reader: impl Read) -> io::Result<Self> {
        let mut text = String::new();
        reader.read_to_string(&mut text)?;
        if u32::try_from(text.len()).is_err() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "text exceeds the model's maximum size",
            ));
        }
        Ok(Self::from_text(text))
    }
}

impl<R: RopeRows> WriteText for AnchoredAdaptiveSumTreeRope<R> {
    fn try_write_to(&self, mut writer: impl Write) -> io::Result<()> {
        let mut error = None;
        self.tree.visit(0..self.tree.leaf_count(), |_, leaf| {
            if error.is_none() {
                error = writer.write_all(leaf.as_ref().as_bytes()).err();
            }
        });
        error.map_or(Ok(()), Err)
    }
}

impl TextLineCount for AnchoredAdaptiveSumTreeRope2D {
    fn line_count(&self) -> u32 {
        self.tree.summary().line_breaks().saturating_add(1)
    }
}

impl VisitTextLines for AnchoredAdaptiveSumTreeRope2D {
    fn try_read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), PositionError> {
        self.tree.try_read_lines_into(lines, out, line_ranges)
    }
}

impl<U: TextUnit> TextLineIndex<U> for AnchoredAdaptiveSumTreeRope2D
where
    TextMetadata: SizeIn<U>,
{
    fn try_line_at(&self, position: AbsolutePosition<U>) -> Result<Row, PositionError> {
        self.tree.try_line_at(position)
    }
}

impl<U: TextUnit> PositionResolution<Point<U>, U> for AnchoredAdaptiveSumTreeRope2D
where
    TextMetadata: SizeIn<U>,
{
    fn try_resolve_position(&self, point: Point<U>) -> Result<AbsolutePosition<U>, PositionError> {
        Ok(self.tree.try_point_bounds(point)?.end)
    }

    fn resolve_position(&self, point: Point<U>) -> AbsolutePosition<U> {
        self.tree.point_bounds(point).end
    }
}

impl<U: TextUnit> MoveAnchorTo<Point<U>> for AnchoredAdaptiveSumTreeRope2D
where
    Self: PositionResolution<Point<U>, U> + MoveAnchorTo<AbsolutePosition<U>>,
{
    fn try_move_anchor_to(
        &mut self,
        anchor: Anchor,
        target: Point<U>,
    ) -> Result<(), MoveAnchorToError> {
        let target = self
            .try_resolve_position(target)
            .map_err(MoveAnchorToError::Target)?;
        self.try_move_anchor_to(anchor, target)
    }
}

impl MoveAnchorTo<LineStart> for AnchoredAdaptiveSumTreeRope2D {
    fn try_move_anchor_to(
        &mut self,
        anchor: Anchor,
        target: LineStart,
    ) -> Result<(), MoveAnchorToError> {
        let row = self
            .tree
            .try_row_bounds_in::<ByteUnit>(target.row())
            .map_err(MoveAnchorToError::Target)?;
        self.try_move_anchor_to(anchor, row.start)
    }
}

impl MoveAnchorTo<LineEnd> for AnchoredAdaptiveSumTreeRope2D {
    fn try_move_anchor_to(
        &mut self,
        anchor: Anchor,
        target: LineEnd,
    ) -> Result<(), MoveAnchorToError> {
        let row = self
            .tree
            .try_row_bounds_in::<ByteUnit>(target.row())
            .map_err(MoveAnchorToError::Target)?;
        self.try_move_anchor_to(anchor, row.end)
    }
}

impl<R: RopeRows, U: TextUnit> ReadTextPosition<AbsolutePosition<U>, U>
    for AnchoredAdaptiveSumTreeRope<R>
where
    TextMetadata: SizeIn<U>,
{
    fn try_read_position(&self, position: AbsolutePosition<U>) -> Result<U, PositionError> {
        self.tree.try_read_position(position)
    }

    fn read_position(&self, position: AbsolutePosition<U>) -> U {
        self.tree.read_position(position)
    }
}

impl<R: RopeRows, S> ReadTextSpan<S> for AnchoredAdaptiveSumTreeRope<R>
where
    AdaptiveSumTree<Leaf<SumTreeSegment<R>>>: ReadTextSpan<S>,
{
    fn read_span(&self, span: S) -> String {
        self.tree.read_span(span)
    }

    fn try_read_span_into(&self, span: S, out: &mut String) -> Result<(), PositionError> {
        self.tree.try_read_span_into(span, out)
    }

    fn read_span_into(&self, span: S, out: &mut String) {
        self.tree.read_span_into(span, out);
    }
}

impl<R: RopeRows> crate::backends::query::QueryChunks for AnchoredAdaptiveSumTreeRope<R> {
    fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
        use crate::model::unit::ByteUnit;

        assert!(
            start <= self.size_in::<ByteUnit>().raw,
            "search bound is out of bounds"
        );
        let (base, leaves) = self.tree.leaves_from(start, crate::sumtree::Summary::size);
        (base, leaves.map(AsRef::as_ref))
    }
}
