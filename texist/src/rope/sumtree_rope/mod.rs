//! UTF-8 rope backed by a sum tree of adaptive text chunks.

use std::ops::Range;

use crate::{
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, Point, ReadTextPosition,
        ReadTextSpan, ReplaceTextError, Row, TextEdit, TextEditBatch, TextLength, TextSpanBatch,
        VisitRowStarts,
        anchor::PositionResolution,
        unit::{ByteUnit, TextUnit},
    },
    sumtree::SumTree,
};

pub(super) mod storage;

use super::TextMetadata;
use storage::RopeChunk;

pub use storage::{MAX_LEAF_WEIGHT, MIN_LEAF_WEIGHT};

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

    pub fn size_in<U: TextUnit>(&self) -> u32
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.size_in()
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

    pub fn insert<U: TextUnit>(&mut self, at: AbsolutePosition<U>, text: impl AsRef<str>)
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.insert(at, text)
    }

    pub fn delete<U: TextUnit>(&mut self, span: BoundsSpan<AbsolutePosition<U>>)
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.delete(span)
    }

    pub fn replace<U: TextUnit>(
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
        self.index.visit_row_starts(rows, visit)
    }
}

impl<U: TextUnit> PositionResolution<AbsolutePosition<ByteUnit>, U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    /// Convert a byte offset at a Unicode scalar boundary to the requested unit.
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
    fn size_in(&self) -> u32 {
        self.size_in::<U>()
    }
}

impl<U: TextUnit> VisitRowStarts<U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn visit_row_starts(&self, rows: Range<u32>, visit: impl FnMut(AbsolutePosition<U>)) {
        self.visit_row_starts(rows, visit);
    }
}

impl<U: TextUnit> EditText<U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn apply_edit(
        &mut self,
        edit: TextEdit<'_, BoundsSpan<AbsolutePosition<U>>>,
    ) -> Result<(), ReplaceTextError> {
        self.try_replace(edit.selection, edit.replacement)
            .map_err(crate::rope::replace_error)
    }

    fn apply_batch(
        &mut self,
        edit: TextEditBatch<'_, impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>>,
    ) -> Result<(), BatchTextEditError> {
        self.try_batch_replace(edit.selections, edit.replacement)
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
    fn read_span_into(&self, span: BoundsSpan<AbsolutePosition<U>>, out: &mut String) {
        self.index.read_span_into(span, out);
    }
}

impl ReadTextSpan<Row> for SumTreeRope {
    fn read_span(&self, row: Row) -> String {
        self.index.read_span(row)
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
    fn read_span_into(&self, point: Point<U>, out: &mut String) {
        self.index.read_span_into(point, out);
    }
}
