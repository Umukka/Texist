//! UTF-8 rope backed by a sum tree of adaptive text chunks.

use super::{sumtree_storage::RopeChunk, text::TextMetadata};
use crate::{
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, FromTextReader, Point,
        PositionError, ReadTextPosition, ReadTextSpan, ReplaceTextError, Row, TextEdit,
        TextEditBatch, TextLength, TextLineCount, TextLineIndex, TextPosition, TextPositionBatch,
        TextSize, TextSpanBatch, VisitTextLines, WriteText,
        anchor::PositionResolution,
        unit::{ByteUnit, CharUnit, TextUnit},
    },
    sumtree::SumTree,
};
use std::{
    io::{self, Read, Write},
    ops::Range,
};

#[cfg(test)]
mod test;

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

    pub(crate) fn try_replace<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.try_replace(span, text)
    }

    #[cfg(test)]
    pub(crate) fn delete_or_panic<U: TextUnit>(&mut self, span: BoundsSpan<AbsolutePosition<U>>)
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.delete(span)
    }

    #[cfg(test)]
    pub(crate) fn replace_or_panic<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.index.replace_text(span, text)
    }

    #[cfg(test)]
    pub(crate) fn try_insert<U: TextUnit>(
        &mut self,
        at: AbsolutePosition<U>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.index.try_insert(at, text)
    }

    pub(crate) fn try_batch_replace<U: TextUnit>(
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

impl FromTextReader for SumTreeRope {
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

impl WriteText for SumTreeRope {
    fn try_write_to(&self, mut writer: impl Write) -> io::Result<()> {
        let mut error = None;
        self.index.visit(0..self.index.leaf_count(), |_, chunk| {
            if error.is_none() {
                error = writer.write_all(chunk.text.as_bytes()).err();
            }
        });
        error.map_or(Ok(()), Err)
    }
}

impl TextLineCount for SumTreeRope {
    fn line_count(&self) -> u32 {
        self.index.summary().line_breaks().saturating_add(1)
    }
}

impl VisitTextLines for SumTreeRope {
    fn try_read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), PositionError> {
        self.index.try_read_lines_into(lines, out, line_ranges)
    }
}

impl<U: TextUnit> TextLineIndex<U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_line_at(&self, position: AbsolutePosition<U>) -> Result<Row, PositionError> {
        self.index.try_line_at(position)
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

impl PositionResolution<AbsolutePosition<CharUnit>, CharUnit> for SumTreeRope {
    fn try_resolve_position(
        &self,
        position: AbsolutePosition<CharUnit>,
    ) -> Result<AbsolutePosition<CharUnit>, PositionError> {
        (position.raw <= self.index.size_in::<CharUnit>())
            .then_some(position)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, position: AbsolutePosition<CharUnit>) -> AbsolutePosition<CharUnit> {
        assert!(
            position.raw <= self.index.size_in::<CharUnit>(),
            "position is out of bounds"
        );
        position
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

impl<U: TextUnit> EditText<U> for SumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_apply_edit<P: TextPosition>(
        &mut self,
        edit: TextEdit<'_, P, U>,
    ) -> Result<Box<str>, ReplaceTextError>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        let position = self
            .try_resolve_position(edit.base)
            .map_err(ReplaceTextError::from)?;
        let end = position
            .checked_shift(edit.offset)
            .ok_or(ReplaceTextError::OutOfBounds)?;
        let bounds = BoundsSpan::new(position, end);
        let deleted = self
            .try_read_span(bounds.clone())
            .map_err(ReplaceTextError::from)?;
        self.try_replace(bounds, edit.content)
            .map_err(crate::rope::replace_error)?;
        Ok(deleted.into_boxed_str())
    }

    fn try_apply_batch<B: TextPositionBatch>(
        &mut self,
        edit: TextEditBatch<'_, B, U>,
    ) -> Result<Vec<Box<str>>, BatchTextEditError>
    where
        Self: PositionResolution<B::Member, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        let count = edit.positions.len();
        let mut spans = Vec::with_capacity(count as usize);
        for index in 0..count {
            let position = self
                .try_resolve_position(edit.positions.get(index))
                .map_err(|error| BatchTextEditError::Edit(error.into()))?;
            let end = position
                .checked_shift(edit.offset)
                .ok_or(BatchTextEditError::Edit(ReplaceTextError::OutOfBounds))?;
            spans.push((BoundsSpan::new(position, end).normalized(), index as usize));
        }
        spans.sort_by_key(|(span, _)| (span.start.raw, span.end.raw));
        let mut deleted: Vec<Option<Box<str>>> = (0..count).map(|_| None).collect();
        for (span, index) in &spans {
            deleted[*index] = Some(
                self.try_read_span(span.clone())
                    .map_err(|error| BatchTextEditError::Edit(error.into()))?
                    .into_boxed_str(),
            );
        }
        let replacement_spans = spans.into_iter().map(|(span, _)| span).collect::<Vec<_>>();
        self.try_batch_replace(
            &crate::model::SpanSliceBatch::new(&replacement_spans),
            edit.content,
        )
        .map_err(crate::rope::batch_edit_error)?;
        Ok(deleted.into_iter().map(Option::unwrap).collect())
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
