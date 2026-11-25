//! Read UTF-8 and translate positions and rows through the sum tree.

use super::{ChunkCounts, RopeRows, TextMetadata};
use crate::{
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, BoundsSpan, Point, PositionError, ReadTextPosition, ReadTextSpan, Row,
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{LeafIndex, Segment, SumTree, Summary},
};
use std::ops::Range;

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>> SumTree<L> {
    pub(in crate::rope) fn try_line_at<U: TextUnit>(
        &self,
        position: AbsolutePosition<U>,
    ) -> Result<Row, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (chunk, base, _, prefix) = self
            .locate_with_prefix(position.raw, true, SizeIn::<U>::size_in)
            .ok_or(PositionError::OutOfBounds)?;
        let local = position.raw - base;
        let line =
            prefix
                .line_breaks()
                .saturating_add(super::super::text::line_breaks_before::<U>(
                    self.get(chunk).as_ref(),
                    local,
                ));
        Ok(Row::new(line))
    }

    pub(in crate::rope) fn try_read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), PositionError> {
        if lines.start > lines.end || lines.end > self.summary().row.saturating_add(1) {
            return Err(PositionError::OutOfBounds);
        }
        if lines.is_empty() {
            return Ok(());
        }

        let first = Row::new(lines.start);
        let last_index = lines.end - 1;
        let last = Row::new(last_index);
        let start = self.try_line_start(first)?.raw;
        let end = if last.get() == self.summary().row {
            self.summary().size()
        } else {
            self.line_start_in_bounds(Row::new(last.get() + 1)).raw - 1
        };

        let original_text_len = out.len();
        let original_ranges_len = line_ranges.len();
        let bounds = BoundsSpan::new(
            AbsolutePosition::<ByteUnit>::new(start),
            AbsolutePosition::<ByteUnit>::new(end),
        );
        if let Err(error) = self.try_read_into(bounds, out) {
            out.truncate(original_text_len);
            line_ranges.truncate(original_ranges_len);
            return Err(error);
        }
        if let Err(error) = crate::model::append_line_ranges(
            &out[original_text_len..],
            original_text_len,
            lines.end - lines.start,
            line_ranges,
        ) {
            out.truncate(original_text_len);
            line_ranges.truncate(original_ranges_len);
            return Err(error);
        }
        Ok(())
    }

    /// Byte position at the start of a zero-based LF-delimited row.
    pub(in crate::rope) fn try_line_start(
        &self,
        row: Row,
    ) -> Result<AbsolutePosition<ByteUnit>, EditError> {
        if row.get() == 0 {
            return Ok(AbsolutePosition::new(0));
        }
        let ordinal = row.get() - 1;
        if ordinal >= self.summary().row {
            return Err(EditError::OutOfBounds);
        }
        Ok(self.line_start_in_bounds(row))
    }

    pub(in crate::rope) fn try_visit_row_starts<U: TextUnit>(
        &self,
        rows: Range<u32>,
        visit: impl FnMut(AbsolutePosition<U>),
    ) -> Result<(), PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        if rows.start > rows.end || rows.end.saturating_sub(1) > self.summary().row {
            return Err(PositionError::OutOfBounds);
        }
        self.visit_row_starts_in_bounds(rows, visit);
        Ok(())
    }

    pub(in crate::rope) fn try_row_bounds_in<U: TextUnit>(
        &self,
        row: Row,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        if row.get() > self.summary().row {
            return Err(PositionError::OutOfBounds);
        }
        Ok(self.row_bounds_in_bounds(row))
    }

    pub(in crate::rope) fn try_point_bounds<U: TextUnit>(
        &self,
        point: Point<U>,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        let row = self.try_row_bounds_in(point.row)?;
        if point.col.raw > row.end.raw - row.start.raw {
            return Err(PositionError::OutOfBounds);
        }
        Ok(BoundsSpan::new(
            row.start,
            AbsolutePosition::new(row.start.raw + point.col.raw),
        ))
    }

    fn visit_row_starts_in_bounds<U: TextUnit>(
        &self,
        rows: Range<u32>,
        mut visit: impl FnMut(AbsolutePosition<U>),
    ) where
        TextMetadata: SizeIn<U>,
    {
        if rows.start >= rows.end {
            return;
        }
        let (first_chunk, first_rank, first_local, mut at) = if rows.start == 0 {
            (self.leaf_at(0), 0, 0, 0)
        } else {
            let ordinal = rows.start - 1;
            let (chunk, preceding, rank, prefix) =
                self.locate_with_prefix_in_bounds(ordinal, true, |summary| summary.row);
            let text = self.get(chunk).as_ref();
            let local = byte_after_lf(text, ordinal - preceding);
            let at = SizeIn::<U>::size_in(&prefix)
                + SizeIn::<U>::size_in(&TextMetadata::from_text(&text[..local]));
            (chunk, rank, local, at)
        };
        visit(AbsolutePosition::new(at));
        if rows.start + 1 == rows.end {
            return;
        }
        let mut row = rows.start;
        self.visit_while(first_rank..self.leaf_count(), |chunk_id, chunk| {
            let local = if chunk_id == first_chunk {
                first_local
            } else {
                0
            };
            for part in chunk.as_ref()[local..].split_inclusive('\n') {
                at += SizeIn::<U>::size_in(&TextMetadata::from_text(part));
                if part.ends_with('\n') {
                    row += 1;
                    visit(AbsolutePosition::new(at));
                    if row + 1 == rows.end {
                        return false;
                    }
                }
            }
            true
        });
    }

    pub(in crate::rope) fn row_bounds(&self, row: Row) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
        let start = self.try_line_start(row).expect("row out of bounds");
        self.row_bounds_from_start(row, start)
    }

    fn row_bounds_from_start(
        &self,
        row: Row,
        start: AbsolutePosition<ByteUnit>,
    ) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
        let end = if row.get() == self.summary().row {
            self.summary().size()
        } else {
            self.line_start_in_bounds(Row::new(row.get() + 1)).raw - 1
        };
        BoundsSpan::new(start, AbsolutePosition::new(end))
    }

    fn line_start_in_bounds(&self, row: Row) -> AbsolutePosition<ByteUnit> {
        if row.get() == 0 {
            return AbsolutePosition::new(0);
        }
        let ordinal = row.get() - 1;
        let (chunk, preceding, _, prefix) =
            self.locate_with_prefix_in_bounds(ordinal, true, |counts| counts.row);
        let local = byte_after_lf(self.get(chunk).as_ref(), ordinal - preceding);
        AbsolutePosition::new(prefix.size() + local as u32)
    }

    pub(in crate::rope) fn row_bounds_in<U: TextUnit>(
        &self,
        row: Row,
    ) -> BoundsSpan<AbsolutePosition<U>>
    where
        TextMetadata: SizeIn<U>,
    {
        let bounds = self.row_bounds(row);
        self.units_at_byte_pair(bounds.start.raw, bounds.end.raw)
    }

    fn row_bounds_in_bounds<U: TextUnit>(&self, row: Row) -> BoundsSpan<AbsolutePosition<U>>
    where
        TextMetadata: SizeIn<U>,
    {
        let start = self.line_start_in_bounds(row);
        let bounds = self.row_bounds_from_start(row, start);
        self.units_at_byte_pair(bounds.start.raw, bounds.end.raw)
    }

    pub(in crate::rope) fn point_bounds<U: TextUnit>(
        &self,
        point: Point<U>,
    ) -> BoundsSpan<AbsolutePosition<U>>
    where
        TextMetadata: SizeIn<U>,
    {
        let row = self.row_bounds_in(point.row);
        assert!(
            point.col.raw <= row.end.raw - row.start.raw,
            "column out of bounds"
        );
        BoundsSpan::new(
            row.start,
            AbsolutePosition::new(row.start.raw + point.col.raw),
        )
    }
}

impl<R: RopeRows, L: Segment<Summary = ChunkCounts<R>> + AsRef<str>> SumTree<L> {
    pub(super) fn locate_split<U: TextUnit>(
        &self,
        at: u32,
        right: bool,
    ) -> Result<Location<R>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (chunk, measured, rank, prefix) = self
            .locate_with_prefix(at, right, SizeIn::<U>::size_in)
            .ok_or(EditError::OutOfBounds)?;
        let byte = U::try_byte_position_in(self.get(chunk).as_ref(), at - measured)
            .ok_or(EditError::InvalidSplit)?;
        Ok(Location {
            chunk,
            byte,
            rank,
            prefix,
        })
    }

    pub(super) fn locate_end<U: TextUnit>(
        &self,
        first: &Location<R>,
        start: u32,
        end: u32,
    ) -> Result<Location<R>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let chunk_end = SizeIn::<U>::size_in(&first.prefix)
            + SizeIn::<U>::size_in(self.leaf_summary(first.chunk));
        if end <= chunk_end {
            let text = self.get(first.chunk).as_ref();
            let width = U::try_byte_position_in(&text[first.byte as usize..], end - start)
                .ok_or(EditError::InvalidSplit)?;
            return Ok(Location {
                byte: first.byte + width,
                ..first.clone()
            });
        }
        let mut cursor = self.cursor_from_leaf(
            first.chunk,
            SizeIn::<U>::size_in(&first.prefix),
            first.rank,
            first.prefix.clone(),
            SizeIn::<U>::size_in,
        );
        let (chunk, local, rank) = cursor
            .seek_with_rank(end, false)
            .ok_or(EditError::OutOfBounds)?;
        let byte = U::try_byte_position_in(self.get(chunk).as_ref(), local)
            .ok_or(EditError::InvalidSplit)?;
        Ok(Location {
            chunk,
            byte,
            rank,
            prefix: cursor.prefix_summary().clone(),
        })
    }

    pub(in crate::rope) fn leaf_byte_position<U: TextUnit>(
        &self,
        at: AbsolutePosition<U>,
        prefer_right: bool,
    ) -> Result<(LeafIndex, u32), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (leaf, prefix) = self
            .locate(at.raw, prefer_right, SizeIn::<U>::size_in)
            .ok_or(EditError::OutOfBounds)?;
        let byte = U::try_byte_position_in(self.get(leaf).as_ref(), at.raw - prefix)
            .ok_or(EditError::InvalidSplit)?;
        Ok((leaf, byte))
    }

    pub(in crate::rope) fn try_units_at_byte<U: TextUnit>(
        &self,
        byte: u32,
    ) -> Result<AbsolutePosition<U>, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (chunk, base, _, prefix) = self
            .locate_with_prefix(byte, true, Summary::size)
            .ok_or(PositionError::OutOfBounds)?;
        let local = self.try_units_in_chunk::<U>(chunk, byte - base)?;
        Ok(AbsolutePosition::new(SizeIn::<U>::size_in(&prefix) + local))
    }

    pub(in crate::rope) fn read_into<U: TextUnit>(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        out: &mut String,
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.try_read_into(span, out).expect("invalid text span");
    }

    pub(in crate::rope) fn try_read_into<U: TextUnit>(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        out: &mut String,
    ) -> Result<(), PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        let span = span.normalized();
        let (start, end) = (span.start.raw, span.end.raw);
        if span.is_empty() {
            return if end <= self.size_in::<U>() {
                Ok(())
            } else {
                Err(PositionError::OutOfBounds)
            };
        }
        let first = self.locate_split::<U>(start, true).map_err(|error| {
            if end > self.size_in::<U>() {
                EditError::OutOfBounds
            } else {
                error
            }
        })?;
        let last = self.locate_end::<U>(&first, start, end)?;
        self.read_locations_into(&first, &last, out);
        Ok(())
    }

    /// Copy a validated range without resolving its coordinates again.
    pub(super) fn read_locations_into(
        &self,
        first: &Location<R>,
        last: &Location<R>,
        out: &mut String,
    ) {
        if first.chunk == last.chunk {
            out.push_str(&self.get(first.chunk).as_ref()[first.byte as usize..last.byte as usize]);
            return;
        }
        self.visit(first.rank..last.rank + 1, |id, chunk| {
            let start = if id == first.chunk {
                first.byte as usize
            } else {
                0
            };
            let end = if id == last.chunk {
                last.byte as usize
            } else {
                chunk.as_ref().len()
            };
            out.push_str(&chunk.as_ref()[start..end]);
        });
    }

    pub(in crate::rope) fn units_at_byte<U: TextUnit>(&self, byte: u32) -> AbsolutePosition<U>
    where
        TextMetadata: SizeIn<U>,
    {
        let (chunk, base, _, prefix) = self
            .locate_with_prefix(byte, true, Summary::size)
            .expect("byte position is out of bounds");
        let local = self.units_in_chunk::<U>(chunk, byte - base);
        AbsolutePosition::new(prefix.size_in() + local)
    }

    pub(in crate::rope) fn units_in_chunk<U: TextUnit>(&self, chunk: LeafIndex, byte: u32) -> u32
    where
        TextMetadata: SizeIn<U>,
    {
        self.try_units_in_chunk::<U>(chunk, byte)
            .expect("valid byte boundary")
    }

    fn try_units_in_chunk<U: TextUnit>(
        &self,
        chunk: LeafIndex,
        byte: u32,
    ) -> Result<u32, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (left, right) = self
            .get(chunk)
            .as_ref()
            .split_at_checked(byte as usize)
            .ok_or(PositionError::InvalidSplit)?;
        Ok(if left.len() <= right.len() {
            TextMetadata::from_text(left).size_in()
        } else {
            SizeIn::<U>::size_in(self.leaf_summary(chunk))
                - TextMetadata::from_text(right).size_in()
        })
    }

    pub(in crate::rope) fn units_at_byte_pair<U: TextUnit>(
        &self,
        first: u32,
        second: u32,
    ) -> BoundsSpan<AbsolutePosition<U>>
    where
        TextMetadata: SizeIn<U>,
    {
        let low = first.min(second);
        let high = first.max(second);
        let (chunk, base, _, prefix) = self
            .locate_with_prefix(low, true, Summary::size)
            .expect("byte position is out of bounds");
        let low_units = SizeIn::<U>::size_in(&prefix) + self.units_in_chunk::<U>(chunk, low - base);
        let high_units = if low == high {
            low_units
        } else if let Some(between) = self
            .get(chunk)
            .as_ref()
            .get((low - base) as usize..(high - base) as usize)
        {
            // Nearby endpoints share the tree descent and the scan up to the first endpoint.
            low_units + SizeIn::<U>::size_in(&TextMetadata::from_text(between))
        } else {
            self.units_at_byte::<U>(high).raw
        };
        let low = AbsolutePosition::new(low_units);
        let high = AbsolutePosition::new(high_units);
        if first <= second {
            BoundsSpan::new(low, high)
        } else {
            BoundsSpan::new(high, low)
        }
    }
}

#[derive(Clone)]
pub(super) struct Location<R> {
    pub(super) chunk: LeafIndex,
    pub(super) byte: u32,
    pub(super) rank: usize,
    prefix: ChunkCounts<R>,
}

impl<R: RopeRows> Location<R> {
    pub(super) fn absolute_byte(&self) -> u32 {
        self.prefix.size() + self.byte
    }
}

fn byte_after_lf(text: &str, ordinal: u32) -> usize {
    memchr::memchr_iter(b'\n', text.as_bytes())
        .nth(ordinal as usize)
        .expect("line summary agrees with text")
        + 1
}

impl<R: RopeRows, L: Segment<Summary = ChunkCounts<R>> + AsRef<str>, U: TextUnit>
    ReadTextPosition<AbsolutePosition<U>, U> for SumTree<L>
where
    TextMetadata: SizeIn<U>,
{
    fn try_read_position(&self, position: AbsolutePosition<U>) -> Result<U, PositionError> {
        let (chunk, base) = self
            .locate(position.raw, true, SizeIn::<U>::size_in)
            .ok_or(PositionError::OutOfBounds)?;
        U::try_new_at_native_position_in(self.get(chunk).as_ref(), position.raw - base)
            .ok_or(PositionError::OutOfBounds)
    }

    fn read_position(&self, position: AbsolutePosition<U>) -> U {
        let at = position.raw;
        assert!(at < self.size_in::<U>(), "position has no text");
        let (chunk, base) = self.locate_in_bounds(at, true, SizeIn::<U>::size_in);
        U::new_at_native_position_in(self.get(chunk).as_ref(), at - base)
    }
}

impl<R: RopeRows, L: Segment<Summary = ChunkCounts<R>> + AsRef<str>, U: TextUnit>
    ReadTextSpan<BoundsSpan<AbsolutePosition<U>>> for SumTree<L>
where
    TextMetadata: SizeIn<U>,
{
    fn read_span(&self, span: BoundsSpan<AbsolutePosition<U>>) -> String {
        let mut out = String::new();
        self.read_into(span, &mut out);
        out
    }

    fn try_read_span_into(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        out: &mut String,
    ) -> Result<(), PositionError> {
        self.try_read_into(span, out)
    }

    fn read_span_into(&self, span: BoundsSpan<AbsolutePosition<U>>, out: &mut String) {
        self.read_into(span, out);
    }
}

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>> ReadTextSpan<Row> for SumTree<L> {
    fn read_span(&self, row: Row) -> String {
        let mut out = String::new();
        self.read_into(self.row_bounds(row), &mut out);
        out
    }

    fn try_read_span_into(&self, span: Row, out: &mut String) -> Result<(), PositionError> {
        self.try_read_into(self.try_row_bounds_in::<ByteUnit>(span)?, out)
    }

    fn read_span_into(&self, row: Row, out: &mut String) {
        self.read_into(self.row_bounds(row), out);
    }
}

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>, U: TextUnit> ReadTextSpan<Point<U>>
    for SumTree<L>
where
    TextMetadata: SizeIn<U>,
{
    fn read_span(&self, point: Point<U>) -> String {
        let mut out = String::new();
        self.read_into(self.point_bounds(point), &mut out);
        out
    }

    fn try_read_span_into(&self, span: Point<U>, out: &mut String) -> Result<(), PositionError> {
        self.try_read_into(self.try_point_bounds(span)?, out)
    }

    fn read_span_into(&self, point: Point<U>, out: &mut String) {
        self.read_into(self.point_bounds(point), out);
    }
}
