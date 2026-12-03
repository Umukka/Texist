//! UTF-8 rope backed by a sum tree of adaptive text chunks.

use super::storage::SumTreeSegment;
use crate::backends::text::{ChunkCounts, RopeRows, TextMetadata};

use crate::{
    backends::BackendEditError as EditError,
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, LoadFromReader, Point,
        PositionError, ReadTextPosition, ReadTextSpan, ReplaceTextError, Row, TextEdit,
        TextEditBatch, TextLength, TextLineCount, TextLineIndex, TextPosition, TextPositionBatch,
        TextSize, VisitTextLines, WriteText,
        anchor::PositionResolution,
        unit::{ByteUnit, CharUnit, TextUnit},
    },
    sumtree::{AdaptiveSumTree, Segment, SizeIn},
};
use std::{
    io::{self, Read, Write},
    ops::Range,
};

mod cursor;
pub use cursor::AdaptiveRopeMutationCursor;

#[cfg(test)]
mod test;

/// A leaf larger than this many bytes is split.
pub const MAX_LEAF_WEIGHT: usize = 4096;
/// A leaf smaller than this many bytes is eligible to merge.
pub const MIN_LEAF_WEIGHT: usize = MAX_LEAF_WEIGHT / 4;

/// UTF-8 text indexed by a sum tree of segments.
///
/// Use [`AdaptiveSumTreeRope1D`] or [`AdaptiveSumTreeRope2D`] for the built-in segments.
/// Custom segments use [`ChunkCounts`] and expose their text through
/// `AsRef<str>`, `AsMut<String>`, and `From<String>`.
pub struct AdaptiveSumTreeRope<S: Segment> {
    pub(super) index: AdaptiveSumTree<S>,
}

/// A sum tree rope with byte, scalar, and UTF-16 coordinates.
pub type AdaptiveSumTreeRope1D = AdaptiveSumTreeRope<SumTreeSegment<()>>;
/// A sum tree rope that also indexes lines.
pub type AdaptiveSumTreeRope2D = AdaptiveSumTreeRope<SumTreeSegment<u32>>;

impl<R: RopeRows, S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>>
    AdaptiveSumTreeRope<S>
{
    pub fn from_text(text: impl Into<String>) -> Self {
        Self {
            index: AdaptiveSumTree::<S>::from_text(text),
        }
    }

    pub fn chunk_count(&self) -> usize {
        self.index.chunk_count()
    }

    pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
    where
        Self: crate::model::TextLength<U>,
    {
        crate::model::TextLength::size_in(self)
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
}

impl<S: Segment<Summary = ChunkCounts> + AsRef<str>> AdaptiveSumTreeRope<S> {
    pub fn try_line_start(
        &self,
        row: Row,
    ) -> Result<AbsolutePosition<crate::model::unit::ByteUnit>, EditError> {
        self.index.try_line_start(row)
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

impl<R: RopeRows, S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>>
    LoadFromReader for AdaptiveSumTreeRope<S>
{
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

impl<R: RopeRows, S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>>
    WriteText for AdaptiveSumTreeRope<S>
{
    fn try_write_to(&self, mut writer: impl Write) -> io::Result<()> {
        let mut error = None;
        self.index.visit(0..self.index.leaf_count(), |_, chunk| {
            if error.is_none() {
                error = writer.write_all(chunk.as_ref().as_bytes()).err();
            }
        });
        error.map_or(Ok(()), Err)
    }
}

impl<S: Segment<Summary = ChunkCounts> + AsRef<str>> TextLineCount for AdaptiveSumTreeRope<S> {
    fn line_count(&self) -> u32 {
        self.index.summary().line_breaks().saturating_add(1)
    }
}

impl<S: Segment<Summary = ChunkCounts> + AsRef<str>> VisitTextLines for AdaptiveSumTreeRope<S> {
    fn try_read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), PositionError> {
        self.index.try_read_lines_into(lines, out, line_ranges)
    }
}

impl<S: Segment<Summary = ChunkCounts> + AsRef<str>, U: TextUnit> TextLineIndex<U>
    for AdaptiveSumTreeRope<S>
where
    TextMetadata: SizeIn<U>,
{
    fn try_line_at(&self, position: AbsolutePosition<U>) -> Result<Row, PositionError> {
        self.index.try_line_at(position)
    }
}

impl<
    R: RopeRows,
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
    U: TextUnit,
> PositionResolution<AbsolutePosition<ByteUnit>, U> for AdaptiveSumTreeRope<S>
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

impl<R: RopeRows, S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>>
    PositionResolution<AbsolutePosition<CharUnit>, CharUnit> for AdaptiveSumTreeRope<S>
{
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

impl<
    R: RopeRows,
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
    U: TextUnit,
> TextLength<U> for AdaptiveSumTreeRope<S>
where
    TextMetadata: SizeIn<U>,
{
    fn size_in(&self) -> TextSize<U> {
        TextSize::new(self.index.size_in())
    }
}

impl<R: RopeRows, S> crate::backends::ReplaceByteSpan for AdaptiveSumTreeRope<S>
where S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String> {
    fn replace_byte_span(
        &mut self,
        bounds: BoundsSpan<AbsolutePosition<ByteUnit>>,
        content: &str,
    ) -> Result<Box<str>, ReplaceTextError> {
        self.index.replace_returning_removed::<ByteUnit>(bounds, content)
            .map_err(crate::backends::replace_error)
    }
}

impl<
    R: RopeRows,
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
    U: TextUnit,
> EditText<U> for AdaptiveSumTreeRope<S>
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
        self.index
            .replace_returning_removed(BoundsSpan::new(position, end), edit.content)
            .map_err(crate::backends::replace_error)
    }

    fn try_apply_transaction(
        &mut self,
        transaction: &crate::model::TextTransaction<U>,
    ) -> Result<Vec<Box<str>>, ReplaceTextError> {
        crate::model::apply_text_transaction(
            self,
            transaction,
            self.index.size_in::<ByteUnit>(),
            |rope, position| {
                rope.index
                    .transaction_byte_at(position)
                    .map_err(crate::backends::replace_error)
            },
            crate::backends::ReplaceByteSpan::replace_byte_span,
        )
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
            spans.push(BoundsSpan::new(position, end).normalized());
        }
        self.index
            .batch_returning_removed(&crate::model::SpanSliceBatch::new(&spans), edit.content)
            .map_err(crate::backends::batch_edit_error)
    }
}

impl<R: RopeRows, S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>>
    Default for AdaptiveSumTreeRope<S>
{
    fn default() -> Self {
        Self::from_text("")
    }
}

impl<
    R: RopeRows,
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
    U: TextUnit,
> ReadTextPosition<AbsolutePosition<U>, U> for AdaptiveSumTreeRope<S>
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

impl<
    R: RopeRows,
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
    U: TextUnit,
> ReadTextSpan<BoundsSpan<AbsolutePosition<U>>> for AdaptiveSumTreeRope<S>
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

impl<S: Segment<Summary = ChunkCounts> + AsRef<str>> ReadTextSpan<Row> for AdaptiveSumTreeRope<S> {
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

impl<S: Segment<Summary = ChunkCounts> + AsRef<str>, U: TextUnit> ReadTextSpan<Point<U>>
    for AdaptiveSumTreeRope<S>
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

impl<R: RopeRows, S: Segment<Summary = ChunkCounts<R>> + AsRef<str>>
    crate::backends::query::QueryChunks for AdaptiveSumTreeRope<S>
{
    fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
        assert!(
            start <= self.index.size_in::<ByteUnit>(),
            "search bound is out of bounds"
        );
        let (base, leaves) = self.index.leaves_from(start, crate::sumtree::Summary::size);
        (base, leaves.map(AsRef::as_ref))
    }
}
