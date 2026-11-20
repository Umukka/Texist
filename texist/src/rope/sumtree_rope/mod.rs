//! UTF-8 rope backed by a sum tree of adaptive text chunks.

use std::ops::Range;

use crate::{
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, Point, PositionError,
        ReadTextPosition, ReadTextSpan, ReplaceTextError, Row, TextLength, TextSize, TextSpanBatch,
        VisitRowStarts,
        anchor::PositionResolution,
        unit::{ByteUnit, TextUnit},
    },
    sumtree::SumTree,
};

#[cfg(test)]
mod test;

use super::{sumtree_storage::RopeChunk, text::TextMetadata};

/// A leaf larger than this many bytes is split.
pub const MAX_LEAF_WEIGHT: usize = 4096;
/// A leaf smaller than this many bytes is eligible to merge.
pub const MIN_LEAF_WEIGHT: usize = MAX_LEAF_WEIGHT / 4;

/// UTF-8 text indexed by a sum tree.
pub struct SumTreeRope {
    pub(super) index: SumTree<RopeChunk>,
}

impl SumTreeRope {
    pub fn from_text(text: impl Into<String>) -> Self {
        Self {
            index: SumTree::<RopeChunk>::from_text(text),
        }
    }

    pub fn chunk_count(&self) -> usize {
        self.index.chunk_count()
    }

    pub fn try_line_start(
        &self,
        row: Row,
    ) -> Result<AbsolutePosition<crate::model::unit::ByteUnit>, EditError> {
        self.index.try_line_start(row)
    }

    pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
    where
        TextMetadata: SizeIn<U>,
    {
        TextSize::new(self.index.size_in())
    }

    pub fn try_replace<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.try_replace(span, text)
    }

    pub fn insert_or_panic<U: TextUnit>(&mut self, at: AbsolutePosition<U>, text: impl AsRef<str>)
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.insert(at, text)
    }

    pub fn delete_or_panic<U: TextUnit>(&mut self, span: BoundsSpan<AbsolutePosition<U>>)
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.delete(span)
    }

    pub fn replace_or_panic<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.index.replace_text(span, text)
    }

    pub fn try_insert<U: TextUnit>(
        &mut self,
        at: AbsolutePosition<U>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.try_insert(at, text)
    }

    pub fn try_delete<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.try_delete(span)
    }

    pub fn try_batch_replace<U: TextUnit>(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.try_batch_replace(spans, text)
    }

    pub fn visit_row_starts<U: TextUnit>(
        &self,
        rows: Range<u32>,
        visit: impl FnMut(AbsolutePosition<U>),
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.index
            .try_visit_row_starts(rows, visit)
            .expect("invalid row range")
    }
}

impl<U: TextUnit> PositionResolution<AbsolutePosition<ByteUnit>, U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    /// Convert a byte offset at a Unicode scalar boundary to the requested unit.
    fn try_resolve_position(
        &self,
        position: AbsolutePosition<ByteUnit>,
    ) -> Result<AbsolutePosition<U>, PositionError> {
        self.index.try_units_at_byte(position.raw)
    }

    fn resolve_position(&self, position: AbsolutePosition<ByteUnit>) -> AbsolutePosition<U> {
        self.index.units_at_byte(position.raw)
    }

    fn resolve_position_pair(
        &self,
        first: AbsolutePosition<ByteUnit>,
        second: AbsolutePosition<ByteUnit>,
    ) -> BoundsSpan<AbsolutePosition<U>> {
        self.index.units_at_byte_pair(first.raw, second.raw)
    }
}

impl<U: TextUnit> TextLength<U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn size_in(&self) -> TextSize<U> {
        self.size_in::<U>()
    }
}

impl<U: TextUnit> VisitRowStarts<U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_visit_row_starts(
        &self,
        rows: Range<u32>,
        visit: impl FnMut(AbsolutePosition<U>),
    ) -> Result<(), PositionError> {
        self.index.try_visit_row_starts(rows, visit)
    }

    fn visit_row_starts(&self, rows: Range<u32>, visit: impl FnMut(AbsolutePosition<U>)) {
        self.visit_row_starts(rows, visit);
    }
}

impl<U: TextUnit> EditText<U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_replace(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &str,
    ) -> Result<(), ReplaceTextError> {
        self.try_replace(span, text)
            .map_err(crate::rope::replace_error)
    }

    fn try_batch_replace(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) -> Result<(), BatchTextEditError> {
        self.try_batch_replace(spans, text)
            .map_err(crate::rope::batch_edit_error)
    }
}

impl Default for SumTreeRope {
    fn default() -> Self {
        Self::from_text("")
    }
}

impl<U: TextUnit> ReadTextPosition<AbsolutePosition<U>, U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_read_position(&self, position: AbsolutePosition<U>) -> Result<U, PositionError> {
        self.index.try_read_position(position)
    }

    fn read_position(&self, position: AbsolutePosition<U>) -> U {
        self.index.read_position(position)
    }
}

impl<U: TextUnit> ReadTextSpan<BoundsSpan<AbsolutePosition<U>>> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn read_span(&self, span: BoundsSpan<AbsolutePosition<U>>) -> String {
        self.index.read_span(span)
    }
    fn try_read_span_into(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        out: &mut String,
    ) -> Result<(), PositionError> {
        self.index.try_read_span_into(span, out)
    }

    fn read_span_into(&self, span: BoundsSpan<AbsolutePosition<U>>, out: &mut String) {
        self.index.read_span_into(span, out);
    }
}

impl ReadTextSpan<Row> for SumTreeRope {
    fn read_span(&self, row: Row) -> String {
        self.index.read_span(row)
    }
    fn try_read_span_into(&self, row: Row, out: &mut String) -> Result<(), PositionError> {
        self.index.try_read_span_into(row, out)
    }

    fn read_span_into(&self, row: Row, out: &mut String) {
        self.index.read_span_into(row, out);
    }
}

impl<U: TextUnit> ReadTextSpan<Point<U>> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn read_span(&self, point: Point<U>) -> String {
        self.index.read_span(point)
    }
    fn try_read_span_into(&self, point: Point<U>, out: &mut String) -> Result<(), PositionError> {
        self.index.try_read_span_into(point, out)
    }

    fn read_span_into(&self, point: Point<U>, out: &mut String) {
        self.index.read_span_into(point, out);
    }
}
