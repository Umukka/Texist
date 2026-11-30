//! LF offsets for the two-dimensional anchor pool.

use super::{AnchorPool2D, BytePosition, ByteSize, ByteSpan};
use crate::model::{
    BoundsSpan, LineEnd, LineStart, Point, PositionError, PositionResolution, Row, SpanResolution,
    StructuralOffsetEditError, TextLineCount, TextLineIndex, unit::ByteUnit, validate_line_offsets,
};

pub(super) trait LineMetadata {
    fn validate(inserted: u32, lines: &[u32]) -> Result<(), StructuralOffsetEditError>;
    fn replace(&mut self, start: u32, end: u32, inserted: u32, lines: &[u32]);
}

impl LineMetadata for () {
    fn validate(_: u32, _: &[u32]) -> Result<(), StructuralOffsetEditError> {
        Ok(())
    }

    fn replace(&mut self, _: u32, _: u32, _: u32, _: &[u32]) {}
}

impl LineMetadata for Vec<u32> {
    fn validate(inserted: u32, lines: &[u32]) -> Result<(), StructuralOffsetEditError> {
        validate_line_offsets(inserted, lines)
    }

    fn replace(&mut self, start: u32, end: u32, inserted: u32, lines: &[u32]) {
        let first = self.partition_point(|&lf| lf < start);
        let last = self.partition_point(|&lf| lf < end);
        for lf in &mut self[last..] {
            *lf = *lf - (end - start) + inserted;
        }
        self.splice(first..last, lines.iter().map(|&lf| start + lf));
    }
}

impl AnchorPool2D {
    /// Index LF offsets in UTF-8 text without retaining the text.
    pub fn from_text(text: &str) -> Self {
        let size = u32::try_from(text.len()).expect("text size overflow");
        let lines = memchr::memchr_iter(b'\n', text.as_bytes())
            .map(|at| at as u32)
            .collect();
        Self {
            lines,
            ..Self::with_size(ByteUnit::size(size))
        }
    }

    /// Construct an external text index from strictly increasing LF offsets.
    pub fn try_with_line_offsets(
        size: ByteSize,
        lines: Vec<u32>,
    ) -> Result<Self, StructuralOffsetEditError> {
        validate_line_offsets(size.raw, &lines)?;
        Ok(Self {
            lines,
            ..Self::with_size(size)
        })
    }

    fn row_bounds(&self, row: Row) -> Result<ByteSpan, PositionError> {
        let row = row.get() as usize;
        if row > self.lines.len() {
            return Err(PositionError::OutOfBounds);
        }
        let start = if row == 0 { 0 } else { self.lines[row - 1] + 1 };
        let end = self.lines.get(row).copied().unwrap_or(self.size);
        Ok(BoundsSpan::new(
            ByteUnit::position(start),
            ByteUnit::position(end),
        ))
    }
}

impl TextLineCount for AnchorPool2D {
    fn line_count(&self) -> u32 {
        (self.lines.len() as u32).saturating_add(1)
    }
}

impl TextLineIndex<ByteUnit> for AnchorPool2D {
    fn try_line_at(&self, at: BytePosition) -> Result<Row, PositionError> {
        let at = self.try_resolve_position(at)?;
        Ok(Row::new(
            self.lines.partition_point(|&lf| lf < at.raw) as u32
        ))
    }
}

impl PositionResolution<LineStart, ByteUnit> for AnchorPool2D {
    fn try_resolve_position(&self, start: LineStart) -> Result<BytePosition, PositionError> {
        Ok(self.row_bounds(start.row())?.start)
    }
}

impl PositionResolution<LineEnd, ByteUnit> for AnchorPool2D {
    fn try_resolve_position(&self, end: LineEnd) -> Result<BytePosition, PositionError> {
        Ok(self.row_bounds(end.row())?.end)
    }
}

impl SpanResolution<Row, ByteUnit> for AnchorPool2D {
    fn try_resolve_span(&self, row: Row) -> Result<ByteSpan, PositionError> {
        self.row_bounds(row)
    }
}

impl PositionResolution<Point<ByteUnit>, ByteUnit> for AnchorPool2D {
    fn try_resolve_position(&self, point: Point<ByteUnit>) -> Result<BytePosition, PositionError> {
        Ok(self.try_resolve_span(point)?.end)
    }
}

impl SpanResolution<Point<ByteUnit>, ByteUnit> for AnchorPool2D {
    fn try_resolve_span(&self, point: Point<ByteUnit>) -> Result<ByteSpan, PositionError> {
        let bounds = self.row_bounds(point.row)?;
        if point.col.raw > bounds.size().raw {
            return Err(PositionError::OutOfBounds);
        }
        Ok(BoundsSpan::new(
            bounds.start,
            ByteUnit::position(bounds.start.raw + point.col.raw),
        ))
    }
}
