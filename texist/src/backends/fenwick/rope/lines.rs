use super::{
    AnchoredFixedSumTreeRope2D, AnchoredRopeFenwick2D, ChunkCounts, FixedSumTreeRope2D,
    RopeFenwick2D, TextMetadata,
};
use crate::{
    backends::text::line_breaks_before,
    model::{
        AbsolutePosition, BoundsSpan, LineEnd, LineStart, Point, PositionError, ReadTextSpan, Row,
        TextLineCount, TextLineIndex, VisitTextLines,
        anchor::{PositionResolution, SpanResolution},
        unit::{ByteUnit, CharUnit, TextUnit, Utf16Unit},
    },
    sumtree::{SizeIn, Summary},
};

macro_rules! impl_lines {
    ($rope:ident) => {
        impl $rope {
            /// Visit consecutive row starts in the requested coordinate unit.
            pub fn visit_row_starts<U: TextUnit>(
                &self,
                rows: std::ops::Range<u32>,
                mut visit: impl FnMut(AbsolutePosition<U>),
            ) where
                TextMetadata: SizeIn<U>,
            {
                assert!(
                    rows.start <= rows.end && rows.end <= self.line_count(),
                    "invalid row range"
                );
                if rows.is_empty() {
                    return;
                }
                let start = self.line_start_byte(Row::new(rows.start)).unwrap();
                let (slot, base) = self.locate_by(start, true, Summary::size);
                let mut skip = (start - base) as usize;
                let mut at = SizeIn::<U>::size_in(&self.chunk_prefix(slot - 1));
                let mut row = rows.start;
                let mut emit = |at| {
                    visit(AbsolutePosition::new(at));
                    row += 1;
                    row == rows.end
                };
                let mut started = false;
                for index in slot..=self.chunk_count() {
                    for chunk in self.chunk(index).unwrap() {
                        let text = chunk.as_ref();
                        let local = if started {
                            0
                        } else {
                            let prefix = skip.min(text.len());
                            at += U::try_measure_str(&text[..prefix]).unwrap();
                            skip -= prefix;
                            if skip != 0 {
                                continue;
                            }
                            started = true;
                            if emit(at) {
                                return;
                            }
                            prefix
                        };
                        for line in text[local..].split_inclusive('\n') {
                            at += U::try_measure_str(line).unwrap();
                            if line.ends_with('\n') && emit(at) {
                                return;
                            }
                        }
                    }
                }
            }

            fn line_break_count(&self) -> u32 {
                self.chunk_prefix(self.chunk_count()).line_breaks()
            }

            fn line_break_at(&self, ordinal: u32) -> u32 {
                let (part, prefix) =
                    self.locate_payload_by(ordinal, true, ChunkCounts::line_breaks);
                let offset = memchr::memchr_iter(b'\n', part.as_ref().as_bytes())
                    .nth((ordinal - prefix.line_breaks()) as usize)
                    .expect("LF summary agrees with chunk");
                prefix.size() + offset as u32
            }

            fn line_start_byte(&self, row: Row) -> Result<u32, PositionError> {
                let row = row.get();
                if row > self.line_break_count() {
                    return Err(PositionError::OutOfBounds);
                }
                Ok(if row == 0 {
                    0
                } else {
                    self.line_break_at(row - 1) + 1
                })
            }

            fn line_end_byte(&self, row: Row) -> Result<u32, PositionError> {
                let row = row.get();
                match row.cmp(&self.line_break_count()) {
                    std::cmp::Ordering::Less => Ok(self.line_break_at(row)),
                    std::cmp::Ordering::Equal => Ok(self.size().raw),
                    std::cmp::Ordering::Greater => Err(PositionError::OutOfBounds),
                }
            }
        }

        impl TextLineCount for $rope {
            fn line_count(&self) -> u32 {
                self.line_break_count().saturating_add(1)
            }
        }

        impl<U: TextUnit> TextLineIndex<U> for $rope
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_line_at(&self, at: AbsolutePosition<U>) -> Result<Row, PositionError> {
                if at.raw > self.native_size_in::<U>().raw {
                    return Err(PositionError::OutOfBounds);
                }
                let (part, prefix) = self.locate_payload_by(at.raw, false, SizeIn::<U>::size_in);
                Ok(Row::new(
                    prefix.line_breaks()
                        + line_breaks_before::<U>(
                            part.as_ref(),
                            at.raw - SizeIn::<U>::size_in(&prefix),
                        ),
                ))
            }
        }

        impl<U: TextUnit> PositionResolution<LineStart, U> for $rope
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_resolve_position(
                &self,
                position: LineStart,
            ) -> Result<AbsolutePosition<U>, PositionError> {
                self.units_at_byte(self.line_start_byte(position.row())?)
            }
        }

        impl<U: TextUnit> PositionResolution<LineEnd, U> for $rope
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_resolve_position(
                &self,
                position: LineEnd,
            ) -> Result<AbsolutePosition<U>, PositionError> {
                self.units_at_byte(self.line_end_byte(position.row())?)
            }
        }

        impl $rope {
            fn row_bounds<U: TextUnit>(
                &self,
                row: Row,
            ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                Ok(BoundsSpan::new(
                    self.try_resolve_position(row.start())?,
                    self.try_resolve_position(row.end())?,
                ))
            }

            fn point_bounds<U: TextUnit>(
                &self,
                point: Point<U>,
            ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                let row = self.row_bounds::<U>(point.row)?;
                if point.col.raw > row.end.raw - row.start.raw {
                    return Err(PositionError::OutOfBounds);
                }
                Ok(BoundsSpan::new(
                    row.start,
                    AbsolutePosition::new(row.start.raw + point.col.raw),
                ))
            }
        }

        impl<U: TextUnit> PositionResolution<Point<U>, U> for $rope
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_resolve_position(
                &self,
                position: Point<U>,
            ) -> Result<AbsolutePosition<U>, PositionError> {
                Ok(self.point_bounds(position)?.end)
            }
        }

        impl ReadTextSpan<Row> for $rope {
            fn try_read_span_into(&self, row: Row, out: &mut String) -> Result<(), PositionError> {
                self.read_bytes_into(self.line_start_byte(row)?..self.line_end_byte(row)?, out);
                Ok(())
            }
        }

        impl<U: TextUnit> ReadTextSpan<Point<U>> for $rope
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_read_span_into(
                &self,
                point: Point<U>,
                out: &mut String,
            ) -> Result<(), PositionError> {
                self.try_read_span_into(self.point_bounds(point)?, out)
            }
        }

        impl VisitTextLines for $rope {
            fn try_read_lines_into(
                &self,
                lines: std::ops::Range<u32>,
                out: &mut String,
                line_ranges: &mut Vec<std::ops::Range<usize>>,
            ) -> Result<(), PositionError> {
                if lines.start > lines.end || lines.end > self.line_count() {
                    return Err(PositionError::OutOfBounds);
                }
                if lines.is_empty() {
                    return Ok(());
                }
                let start = self.line_start_byte(Row::new(lines.start))?;
                let (slot, base) = self.locate_by(start, true, Summary::size);
                let mut skip = (start - base) as usize;
                let mut line_start = out.len();
                let mut remaining = lines.end - lines.start;
                for index in slot..=self.chunk_count() {
                    for piece in self.chunk(index).unwrap() {
                        let text = piece.as_ref();
                        if skip >= text.len() {
                            skip -= text.len();
                            continue;
                        }
                        let text = &text[skip..];
                        skip = 0;
                        let mut copied = 0;
                        for end in memchr::memchr_iter(b'\n', text.as_bytes()) {
                            out.push_str(&text[copied..end]);
                            line_ranges.push(line_start..out.len());
                            remaining -= 1;
                            if remaining == 0 {
                                return Ok(());
                            }
                            out.push('\n');
                            line_start = out.len();
                            copied = end + 1;
                        }
                        out.push_str(&text[copied..]);
                    }
                }
                debug_assert_eq!(remaining, 1, "row counts agree with the text");
                line_ranges.push(line_start..out.len());
                Ok(())
            }
        }
    };
}

impl_lines!(AnchoredRopeFenwick2D);
impl_lines!(RopeFenwick2D);
impl_lines!(AnchoredFixedSumTreeRope2D);
impl_lines!(FixedSumTreeRope2D);

macro_rules! impl_line_spans {
    ($rope:ident) => {
        impl<U: TextUnit> SpanResolution<Row, U> for $rope
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_resolve_span(
                &self,
                row: Row,
            ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
                self.row_bounds(row)
            }
        }

        impl<U: TextUnit> SpanResolution<Point<U>, U> for $rope
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_resolve_span(
                &self,
                point: Point<U>,
            ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
                self.point_bounds(point)
            }
        }
    };
}

impl_line_spans!(AnchoredRopeFenwick2D);
impl_line_spans!(AnchoredFixedSumTreeRope2D);

macro_rules! anchored_point_bytes {
    ($rope:ty, $unit:ty) => {
        impl PositionResolution<Point<$unit>, ByteUnit> for $rope {
            fn try_resolve_position(
                &self,
                target: Point<$unit>,
            ) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
                let at = self.point_bounds(target)?.end;
                Ok(ByteUnit::position(self.byte_at(at)?))
            }
        }
    };
}

anchored_point_bytes!(AnchoredRopeFenwick2D, CharUnit);
anchored_point_bytes!(AnchoredRopeFenwick2D, Utf16Unit);
anchored_point_bytes!(AnchoredFixedSumTreeRope2D, CharUnit);
anchored_point_bytes!(AnchoredFixedSumTreeRope2D, Utf16Unit);
