use super::super::slots::{SlotStorage, SlotSummary};
use super::{
    AnchorFenwickChunk, Bounds, ChunkedAnchors, PackedAnchors, Position, Size, normalized,
};
use crate::{
    backends::StructuralSegment2D,
    fenwick::FenwickChunk,
    model::{
        BatchStructuralOffsetEditError, BoundsSpan, LineEnd, LineStart, Point, PositionError, Row,
        StructuralEdit, StructuralEditBatch, StructuralOffsetEditError, TextLineCount,
        TextLineIndex, TextPosition, TextPositionBatch,
        anchor::{PositionResolution, SpanResolution, StructuralEditModel},
        unit::ByteUnit,
        validate_line_offsets,
    },
    sumtree::Segment,
};
use std::ops::Range;

/// Chunk payload storing its byte length and local LF offsets.
pub struct AnchorFenwickChunk2D {
    size: u32,
    offsets: Vec<u32>,
}

impl FenwickChunk for AnchorFenwickChunk2D {
    type Summary = [u32; 2];

    fn summary(&self) -> Self::Summary {
        [self.size, self.offsets.len() as u32]
    }
}

impl Segment for AnchorFenwickChunk2D {
    type Summary = SlotSummary<Self>;

    fn summary(&self) -> Self::Summary {
        SlotSummary(FenwickChunk::summary(self))
    }
}

impl AnchorFenwickChunk for AnchorFenwickChunk2D {
    fn byte_count(summary: &Self::Summary) -> u32 {
        summary[0]
    }

    fn replace_bytes(&mut self, range: Range<u32>, replacement: Option<&Self>) {
        let inserted = replacement.map_or(0, |chunk| chunk.size);
        let offsets = replacement.map_or(&[][..], |chunk| chunk.offsets.as_slice());
        let start = self.offsets.partition_point(|&at| at < range.start);
        let end = self.offsets.partition_point(|&at| at < range.end);
        let removed = range.end - range.start;
        for at in &mut self.offsets[end..] {
            *at = *at - removed + inserted;
        }
        self.offsets
            .splice(start..end, offsets.iter().map(|&at| range.start + at));
        self.size = self.size - removed + inserted;
    }

    fn split_oversized(&mut self) -> Option<Self> {
        const MAX_OFFSETS: usize = 1024;
        if self.offsets.len() <= MAX_OFFSETS {
            return None;
        }
        let split = self.offsets.len() - (self.offsets.len() / 2).min(MAX_OFFSETS);
        let cut = self.offsets[split];
        let mut offsets = self.offsets.split_off(split);
        for at in &mut offsets {
            *at -= cut;
        }
        let size = self.size - cut;
        self.size = cut;
        Some(Self { size, offsets })
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>> ChunkedAnchors<AnchorFenwickChunk2D, I> {
    /// Partition the supplied byte length and LF offsets into fixed chunks.
    pub fn with_segment(segment: &StructuralSegment2D, initial_chunk_size: Size) -> Self {
        let mut remaining = segment.line_break_offsets();
        Self::with_storage(
            Size::new(segment.summary().size),
            initial_chunk_size,
            |range| {
                let split = remaining.partition_point(|&at| at < range.end);
                let (local, rest) = remaining.split_at(split);
                remaining = rest;
                AnchorFenwickChunk2D {
                    size: range.end - range.start,
                    offsets: local.iter().map(|&at| at - range.start).collect(),
                }
            },
        )
    }

    /// Measure text to initialize the index without retaining the text.
    pub fn from_text(text: &str, initial_chunk_size: Size) -> Self {
        Self::with_segment(&StructuralSegment2D::from(text), initial_chunk_size)
    }

    fn line_break_count(&self) -> u32 {
        self.chunks.prefix(self.chunk_count())[1]
    }

    // Select a zero-based LF ordinal that has already been bounds-checked.
    fn line_break_at(&self, ordinal: u32) -> u32 {
        let (part, prefix) = self.locate_payload_by(ordinal, true, |counts| counts[1]);
        prefix[0] + part.offsets[(ordinal - prefix[1]) as usize]
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>, P: TextPosition>
    StructuralEditModel<P, ByteUnit> for ChunkedAnchors<AnchorFenwickChunk2D, I>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_apply_structural_edit(
        &mut self,
        edit: StructuralEdit<P, ByteUnit>,
    ) -> Result<(), StructuralOffsetEditError> {
        let size = edit.new_size.raw;
        validate_line_offsets(size, &edit.new_lines)?;
        let at = self.try_resolve_position(edit.base)?;
        let end = at
            .checked_shift(edit.offset)
            .ok_or(PositionError::OutOfBounds)?;
        let (start, end) = self
            .checked_bounds(BoundsSpan::new(at, end), size)
            .map_err(crate::backends::BackendEditError::from)?;
        let replacement = AnchorFenwickChunk2D {
            size,
            offsets: edit.new_lines.into_vec(),
        };
        self.replace_valid_chunk(start, end, &replacement);
        Ok(())
    }

    fn try_apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, ByteUnit>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        let size = edit.new_size.raw;
        validate_line_offsets(size, &edit.new_lines)?;
        let mut edits = Vec::with_capacity(edit.positions.len() as usize);
        for i in 0..edit.positions.len() {
            let at = self.try_resolve_position(edit.positions.get(i))?;
            let end = at
                .checked_shift(edit.offset)
                .ok_or(PositionError::OutOfBounds)?;
            edits.push(normalized(BoundsSpan::new(at, end)));
        }
        self.validate_batch(&mut edits, size)
            .map_err(crate::backends::BackendEditError::from)?;
        let replacement = AnchorFenwickChunk2D {
            size,
            offsets: edit.new_lines.into_vec(),
        };
        for (start, end) in edits.into_iter().rev() {
            self.replace_valid_chunk(start, end, &replacement);
        }
        Ok(())
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>> TextLineCount
    for ChunkedAnchors<AnchorFenwickChunk2D, I>
{
    fn line_count(&self) -> u32 {
        self.line_break_count().saturating_add(1)
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>> TextLineIndex<ByteUnit>
    for ChunkedAnchors<AnchorFenwickChunk2D, I>
{
    fn try_line_at(&self, position: Position) -> Result<Row, PositionError> {
        let at = self.try_resolve_position(position)?.raw;
        let (part, prefix) = self.locate_payload_by(at, false, |counts| counts[0]);
        let local = part.offsets.partition_point(|&lf| lf < at - prefix[0]);
        Ok(Row::new(prefix[1] + local as u32))
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>> PositionResolution<LineStart, ByteUnit>
    for ChunkedAnchors<AnchorFenwickChunk2D, I>
{
    fn try_resolve_position(&self, position: LineStart) -> Result<Position, PositionError> {
        let row = position.row().get();
        if row > self.line_break_count() {
            return Err(PositionError::OutOfBounds);
        }
        Ok(Position::new(if row == 0 {
            0
        } else {
            self.line_break_at(row - 1) + 1
        }))
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>> PositionResolution<LineEnd, ByteUnit>
    for ChunkedAnchors<AnchorFenwickChunk2D, I>
{
    fn try_resolve_position(&self, position: LineEnd) -> Result<Position, PositionError> {
        let row = position.row().get();
        let breaks = self.line_break_count();
        match row.cmp(&breaks) {
            std::cmp::Ordering::Less => Ok(Position::new(self.line_break_at(row))),
            std::cmp::Ordering::Equal => Ok(Position::new(self.size().raw)),
            std::cmp::Ordering::Greater => Err(PositionError::OutOfBounds),
        }
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>> SpanResolution<Row, ByteUnit>
    for ChunkedAnchors<AnchorFenwickChunk2D, I>
{
    fn try_resolve_span(&self, row: Row) -> Result<Bounds, PositionError> {
        Ok(BoundsSpan::new(
            self.try_resolve_position(row.start())?,
            self.try_resolve_position(row.end())?,
        ))
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>>
    PositionResolution<Point<ByteUnit>, ByteUnit> for ChunkedAnchors<AnchorFenwickChunk2D, I>
{
    fn try_resolve_position(&self, point: Point<ByteUnit>) -> Result<Position, PositionError> {
        Ok(self.try_resolve_span(point)?.end)
    }
}

impl<I: SlotStorage<AnchorFenwickChunk2D, PackedAnchors>> SpanResolution<Point<ByteUnit>, ByteUnit>
    for ChunkedAnchors<AnchorFenwickChunk2D, I>
{
    fn try_resolve_span(&self, point: Point<ByteUnit>) -> Result<Bounds, PositionError> {
        let bounds = self.try_resolve_span(point.row)?;
        if point.col.raw > bounds.end.raw - bounds.start.raw {
            return Err(PositionError::OutOfBounds);
        }
        Ok(BoundsSpan::new(
            bounds.start,
            Position::new(bounds.start.raw + point.col.raw),
        ))
    }
}
