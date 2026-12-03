//! Line coordinates and line lookup and reading capabilities.

use super::{
    AbsolutePosition, Extent, PositionError, ReadTextSpan, TextOffset, TextPosition, TextSize,
    unit::TextUnit,
};
use std::ops::Range;

/// A zero-based logical row, also representing its content span.
///
/// In the BST models the span excludes the LF terminator; a trailing LF leaves
/// a final empty row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Row(u32);

impl Row {
    /// Construct a zero-based logical row number without validating document bounds.
    #[inline]
    pub const fn new(x: u32) -> Self {
        Row(x)
    }

    /// Return the stored zero-based row number.
    #[inline]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// Construct the row's content-start position.
    #[inline]
    pub const fn start(&self) -> LineStart {
        LineStart(*self)
    }

    /// Construct the row's content-end position, excluding its terminator.
    #[inline]
    pub const fn end(&self) -> LineEnd {
        LineEnd(*self)
    }
}

/// The beginning of a zero-based logical row, without a bound coordinate unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct LineStart(Row);

impl LineStart {
    /// Return the zero-based logical row named by this line position.
    #[inline]
    pub const fn row(self) -> Row {
        self.0
    }
}

impl TextPosition for LineStart {}

/// The content end of a logical row, excluding its terminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct LineEnd(Row);

impl LineEnd {
    /// Return the zero-based logical row named by this line position.
    #[inline]
    pub const fn row(self) -> Row {
        self.0
    }
}

impl TextPosition for LineEnd {}

/// A zero-based row and a column measured in U.
///
/// Resolving this position yields the coordinate at the column. Reading it as
/// a span yields the row prefix ending at the column, excluding the line terminator.
#[derive(Debug, PartialEq, Eq)]
pub struct Point<U: TextUnit> {
    /// Zero-based logical row.
    pub row: Row,
    /// Column measured in U from the row start.
    pub col: TextSize<U>,
}

impl<U: TextUnit> Copy for Point<U> {}

impl<U: TextUnit> Clone for Point<U> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<U: TextUnit> TextPosition for Point<U> {}

impl<U: TextUnit> Point<U> {
    /// Store a zero-based row and a column in U without validating the row or line width.
    pub const fn new(row: Row, col: TextSize<U>) -> Self {
        Self { row, col }
    }

    /// Return the row-start position of this point's prefix span.
    #[inline]
    pub const fn start(&self) -> LineStart {
        LineStart(self.row)
    }

    /// Return the end of the row prefix as an extent from row start.
    ///
    /// Panics if the column does not fit in a signed displacement.
    #[inline(always)]
    pub const fn end(&self) -> Extent<LineStart, U> {
        self.checked_as_extent()
            .expect("column does not fit in a signed offset")
    }

    /// Express the point as an extent from row start, returning `None` if
    /// the column does not fit in a signed displacement.
    #[inline]
    pub const fn checked_as_extent(&self) -> Option<Extent<LineStart, U>> {
        if self.col.raw <= i32::MAX as u32 {
            Some(Extent::new(
                self.start(),
                TextOffset::new(self.col.raw as i32),
            ))
        } else {
            None
        }
    }
}

/// Number of LF-delimited lines, including the final empty line after a trailing LF.
pub trait TextLineCount {
    /// Return the LF-delimited line count, capped at `u32::MAX`.
    ///
    /// A final LF contributes an empty line. Counts use `u32` to match `Row`.
    fn line_count(&self) -> u32;
}

/// Find the zero-based line containing an absolute text position.
///
/// A position on an LF belongs to the line before it. A position immediately
/// after an LF belongs to the next line, including the final empty line after
/// a trailing LF.
pub trait TextLineIndex<U: TextUnit> {
    /// Return the line containing `position`, or an error when it is out of bounds.
    fn try_line_at(&self, position: AbsolutePosition<U>) -> Result<Row, PositionError>;

    #[inline(always)]
    fn line_at(&self, position: AbsolutePosition<U>) -> Row {
        self.try_line_at(position)
            .expect("text position is out of bounds")
    }
}

/// Visit the text of selected LF-delimited lines.
///
/// Line contents exclude their LF terminator. A trailing LF contributes an
/// empty final line. The callback's borrowed text is valid only for the call.
pub trait VisitTextLines: TextLineCount + ReadTextSpan<Row> {
    /// Append selected lines to `out` and append their content ranges to `line_ranges`.
    ///
    /// LF separators between selected lines are retained in `out` but excluded
    /// from each range. Ranges are byte offsets into the complete `out` buffer,
    /// including any text it contained before this call. Both outputs are left
    /// unchanged if the range is invalid or a line cannot be read.
    fn try_read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), PositionError> {
        if lines.start > lines.end || lines.end > self.line_count() {
            return Err(PositionError::OutOfBounds);
        }
        let original_len = out.len();
        let original_ranges_len = line_ranges.len();
        for index in lines.clone() {
            let row = Row::new(index);
            if index != lines.start {
                out.push('\n');
            }
            let start = out.len();
            if let Err(error) = self.try_read_span_into(row, out) {
                out.truncate(original_len);
                line_ranges.truncate(original_ranges_len);
                return Err(error);
            }
            line_ranges.push(start..out.len());
        }
        Ok(())
    }

    /// Append selected lines to `out`, panicking if the range is invalid.
    #[inline(always)]
    fn read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) {
        self.try_read_lines_into(lines, out, line_ranges)
            .expect("invalid line range");
    }

    /// Visit a half-open range of zero-based lines using a reusable buffer.
    fn try_visit_lines(
        &self,
        lines: Range<u32>,
        mut visit: impl FnMut(Row, &str),
    ) -> Result<(), PositionError> {
        let mut text = String::new();
        let mut ranges = Vec::new();
        self.try_read_lines_into(lines.clone(), &mut text, &mut ranges)?;
        for (index, range) in lines.zip(ranges) {
            let row = Row::new(index);
            visit(row, &text[range]);
        }
        Ok(())
    }

    #[inline(always)]
    fn visit_lines(&self, lines: Range<u32>, visit: impl FnMut(Row, &str)) {
        self.try_visit_lines(lines, visit)
            .expect("invalid line range");
    }
}

/// Append LF-delimited line-content ranges into a caller's output-range vector.
pub(crate) fn append_line_ranges(
    text: &str,
    base: usize,
    expected_lines: u32,
    ranges: &mut Vec<Range<usize>>,
) -> Result<(), PositionError> {
    let original_len = ranges.len();
    let mut start = 0;
    for (end, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            ranges.push(base + start..base + end);
            start = end + 1;
        }
    }
    ranges.push(base + start..base + text.len());
    if ranges.len() - original_len != expected_lines as usize {
        ranges.truncate(original_len);
        return Err(PositionError::OutOfBounds);
    }
    Ok(())
}

impl super::TextSpan for Row {}
impl<U: TextUnit> super::TextSpan for Point<U> {}
