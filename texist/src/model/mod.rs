//! Position and span representations, batches, and text model capabilities.
//!
//! Units describe coordinates, not storage. Constructors generally store coordinates
//! without checking document bounds; models resolve and validate them when needed.
//! Bounds may be reversed; operations that normalize them say so in their contract.
//! An extent is both an offset position and the span from its base to that position.

pub mod anchor;
mod edit;
mod error;
pub mod unit;

pub use edit::{
    BatchTextEditError, EditText, ReplaceTextError, StructuralEdit, StructuralEditBatch, TextEdit,
    TextEditBatch, TextEditContentError,
};
pub use error::{
    AnchorCreationError, BatchAnchorCreationError, BatchStructuralOffsetEditError,
    DestroyAnchorError, InvalidHandle, PositionError, SortedBatchError, StructuralOffsetEditError,
};

use std::{
    cmp::Ordering,
    io::{self, Read, Write},
    marker::PhantomData,
    ops::Range,
    slice,
};
use unit::TextUnit;
use unyk::marker::PhantomInvariant;

/// Extract UTF-8 text for a model-resolvable span.
pub trait ReadTextSpan<S: TextSpan> {
    /// Read normalized bounds, requiring valid UTF-8 split points for nonempty spans.
    #[inline]
    fn try_read_span(&self, span: S) -> Result<String, PositionError> {
        let mut out = String::new();
        self.try_read_span_into(span, &mut out)?;
        Ok(out)
    }

    /// Append the text for a valid span. Rejected input leaves the output unchanged.
    fn try_read_span_into(&self, span: S, out: &mut String) -> Result<(), PositionError>;

    #[inline(always)]
    fn read_span(&self, span: S) -> String {
        self.try_read_span(span).expect("text span read failed")
    }

    #[inline(always)]
    fn read_span_into(&self, span: S, out: &mut String) {
        self.try_read_span_into(span, out)
            .expect("text span read failed");
    }
}

/// Construct a text model by reading UTF-8 text from a standard reader.
pub trait FromTextReader: Sized {
    /// Read the complete input and construct the model.
    fn try_from_reader(reader: impl Read) -> io::Result<Self>;
}

/// Write a model's complete UTF-8 document to a standard writer.
pub trait WriteText {
    /// Write the complete document, propagating writer errors.
    fn try_write_to(&self, writer: impl Write) -> io::Result<()>;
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

/// Read a unit value at a model-resolvable position in the requested unit.
pub trait ReadTextPosition<P: TextPosition, U: TextUnit> {
    /// Resolve pos in U and read the unit beginning there. EOF has no unit
    /// to read. UTF-16 reads can select either surrogate of a scalar value.
    fn try_read_position(&self, pos: P) -> Result<U, PositionError>;

    #[inline(always)]
    fn read_position(&self, pos: P) -> U {
        self.try_read_position(pos)
            .expect("text position read failed")
    }
}

/// Measure document length in the selected coordinate unit.
pub trait TextLength<U: TextUnit> {
    fn size_in(&self) -> TextSize<U>;
}

/// A position representation.
///
/// Equality compares the representation; resolving equal document positions from
/// different representations or handles is a model operation.
pub trait TextPosition: Clone + Eq {}

/// An indexed, ordered collection of position representations.
pub trait TextPositionBatch: Sized {
    /// The representation returned for each indexed batch member.
    type Member: TextPosition;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member;

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32;
}

/// A span representation.
pub trait TextSpan: Clone + Eq {}

/// An indexed, ordered collection of span representations.
pub trait TextSpanBatch: Sized {
    /// The representation returned for each indexed batch member.
    type Member: TextSpan;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member;

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32;
}

/// An unsigned length measured in U, independent of a document location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct TextSize<U: TextUnit> {
    /// Unsigned length in U.
    pub raw: u32,
    /// Invariant marker keeping different coordinate units distinct.
    _unit: PhantomInvariant<U>,
}

impl<U: TextUnit> PartialOrd for TextSize<U> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<U: TextUnit> Ord for TextSize<U> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.raw.cmp(&other.raw)
    }
}

impl<U: TextUnit> TextSize<U> {
    /// Construct a length in U without associating it with a document.
    #[inline]
    pub const fn new(raw: u32) -> Self {
        Self {
            raw,
            _unit: PhantomData,
        }
    }

    /// Construct a zero length in U.
    #[inline(always)]
    pub const fn zero() -> Self {
        Self::new(0)
    }
}

/// A signed displacement measured in U. Negative values point toward the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct TextOffset<U: TextUnit> {
    /// Signed displacement in U.
    pub raw: i32,
    /// Invariant marker keeping different coordinate units distinct.
    _unit: PhantomInvariant<U>,
}

impl<U: TextUnit> TextOffset<U> {
    /// Construct a signed displacement in U.
    #[inline]
    pub const fn new(raw: i32) -> Self {
        Self {
            raw,
            _unit: PhantomData,
        }
    }

    /// Subtract `other` from this displacement, returning `None` on overflow.
    #[inline]
    pub const fn checked_sub(self, other: Self) -> Option<Self> {
        match self.raw.checked_sub(other.raw) {
            Some(raw) => Some(Self::new(raw)),
            None => None,
        }
    }

    /// Construct the raw signed range self.raw..other.raw without normalizing its endpoints.
    #[inline]
    pub const fn raw_range(self, other: Self) -> Range<i32> {
        self.raw..other.raw
    }
}

impl<U: TextUnit> From<i32> for TextOffset<U> {
    /// Wrap a signed displacement in its typed offset representation.
    #[inline]
    fn from(value: i32) -> Self {
        Self::new(value)
    }
}

/// A zero-based document coordinate measured in U.
///
/// Construction does not validate document length or storage boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct AbsolutePosition<U: TextUnit> {
    /// Zero-based coordinate in U.
    pub raw: u32,
    /// Invariant marker distinguishing coordinate units without storing a unit value.
    _unit: PhantomInvariant<U>,
}

/// A packed batch of nondecreasing absolute positions, allowing duplicates.
///
/// Its order is the precondition used by the BST's shared-descent creation path.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct SortedAbsolutePositionBatch<'a, U: TextUnit>(&'a [AbsolutePosition<U>]);

impl<'a, U: TextUnit> SortedAbsolutePositionBatch<'a, U> {
    /// Borrow absolute positions already in nondecreasing order, including duplicates.
    ///
    /// Panics if the positions are out of order. Use this batch with shared-descent
    /// anchor creation when an editor already has all target positions.
    pub fn from_sorted(positions: &'a [AbsolutePosition<U>]) -> Self {
        Self::try_from_sorted(positions).expect("invalid sorted position batch")
    }

    /// Check that the positions are nondecreasing and fit in a batch.
    pub fn try_from_sorted(positions: &'a [AbsolutePosition<U>]) -> Result<Self, SortedBatchError> {
        if positions.len() > u32::MAX as usize {
            return Err(SortedBatchError::TooLong);
        }
        if !positions.is_sorted_by(|a, b| a.raw <= b.raw) {
            return Err(SortedBatchError::Unsorted);
        }
        Ok(Self(positions))
    }

    /// Borrow a batch whose order the caller already established.
    ///
    /// # Safety
    /// Positions must be nondecreasing, including duplicates, and the slice
    /// length must fit in a `u32`.
    pub const unsafe fn from_sorted_unchecked(positions: &'a [AbsolutePosition<U>]) -> Self {
        Self(positions)
    }

    /// Borrow the packed u32 coordinates using AbsolutePosition's transparent representation.
    pub(crate) fn as_raw_ref(&self) -> &[u32] {
        let ptr = self.0.as_ptr() as *const u32;
        let len = self.0.len();
        unsafe { slice::from_raw_parts(ptr, len) }
    }
}

impl<U: TextUnit> TextPositionBatch for SortedAbsolutePositionBatch<'_, U> {
    /// The representation returned for each indexed batch member.
    type Member = AbsolutePosition<U>;

    /// Return the batch member at idx; panic if the index is out of bounds.
    #[inline]
    fn get(&self, idx: u32) -> Self::Member {
        self.0[idx as usize]
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    #[inline]
    fn len(&self) -> u32 {
        self.0.len() as u32
    }
}

impl<U: TextUnit> AbsolutePosition<U> {
    /// Store an absolute coordinate in U without validating document bounds.
    #[inline]
    pub const fn new(raw: u32) -> Self {
        Self {
            raw,
            _unit: PhantomData,
        }
    }

    /// Return this position minus `other` as a signed displacement.
    ///
    /// Panics if the difference does not fit in a `TextOffset<U>`.
    #[inline]
    pub const fn offset_from(self, other: Self) -> TextOffset<U> {
        self.checked_offset_from(other)
            .expect("position difference does not fit in a signed offset")
    }

    /// Shift by a signed displacement, returning `None` if the result is outside
    /// the coordinate's `u32` range. Document bounds are checked separately.
    #[inline]
    pub const fn checked_shift(self, by: TextOffset<U>) -> Option<Self> {
        match self.raw.checked_add_signed(by.raw) {
            Some(raw) => Some(Self::new(raw)),
            None => None,
        }
    }

    /// Return this position minus `other`, or `None` if the difference cannot
    /// be represented by a signed displacement.
    #[inline]
    pub const fn checked_offset_from(self, other: Self) -> Option<TextOffset<U>> {
        match self.raw.checked_signed_diff(other.raw) {
            Some(raw) => Some(TextOffset::new(raw)),
            None => None,
        }
    }

    /// Return the unsigned distance between two positions in the same unit.
    #[inline]
    pub const fn distance_to(self, other: Self) -> TextSize<U> {
        TextSize::new(self.raw.abs_diff(other.raw))
    }
}

impl<U: TextUnit> TextPosition for AbsolutePosition<U> {}

/// Two positions of the same representation.
///
/// Endpoint order is preserved in this value; consumers normalize where specified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundsSpan<P: TextPosition> {
    /// First endpoint as supplied, which may follow end.
    pub start: P,
    /// Second endpoint as supplied; consumers normalize where their contract requires it.
    pub end: P,
}

impl<U: TextUnit> BoundsSpan<AbsolutePosition<U>> {
    /// Return the unsigned endpoint distance in U without resolving any base position.
    #[inline]
    pub const fn size(&self) -> TextSize<U> {
        self.start.distance_to(self.end)
    }

    /// Return the same bounds with the earlier position first.
    #[inline]
    pub const fn normalized(&self) -> Self {
        if self.start.raw <= self.end.raw {
            Self::new(self.start, self.end)
        } else {
            Self::new(self.end, self.start)
        }
    }

    /// Return whether both endpoints have the same absolute coordinate.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start.raw == self.end.raw
    }
}

impl<P: TextPosition> BoundsSpan<P> {
    /// Store both endpoints unchanged, including reversed bounds.
    #[inline]
    pub const fn new(start: P, end: P) -> Self {
        Self { start, end }
    }

    /// Construct a collapsed selection at one position.
    #[inline]
    pub fn at(position: P) -> Self {
        Self::new(position.clone(), position)
    }
}

impl<P: TextPosition> TextSpan for BoundsSpan<P> {}

/// Two signed offsets from one common base position.
///
/// Resolution evaluates the base once, then adds start and end independently.
/// Its length depends only on the offsets, not on the base's document location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetSpan<P: TextPosition, U: TextUnit> {
    /// The one position resolved before either displacement is added.
    pub base: P,
    /// Signed displacement from base to the first endpoint.
    pub start: TextOffset<U>,
    /// Signed displacement from base to the second endpoint.
    pub end: TextOffset<U>,
}

impl<P: TextPosition, U: TextUnit> OffsetSpan<P, U> {
    /// Store one base and two independent signed offsets without resolving the base.
    #[inline]
    pub const fn new(base: P, start: TextOffset<U>, end: TextOffset<U>) -> Self {
        Self { base, start, end }
    }

    /// Return the unsigned endpoint distance in U without resolving any base position.
    #[inline]
    pub const fn size(&self) -> TextSize<U> {
        TextSize::new(self.start.raw.abs_diff(self.end.raw))
    }

    /// Return the start as an extent from a cloned base.
    #[inline]
    pub fn start(&self) -> Extent<P, U> {
        Extent {
            base: self.base.clone(),
            offset: self.start,
        }
    }

    /// Return the end as an extent from a cloned base.
    #[inline]
    pub fn end(&self) -> Extent<P, U> {
        Extent {
            base: self.base.clone(),
            offset: self.end,
        }
    }
}

impl<P: TextPosition, U: TextUnit> TextSpan for OffsetSpan<P, U> {}

/// Position bases sharing the same start and end displacements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetSpanBatch<B: TextPositionBatch, U: TextUnit> {
    /// Indexed position bases; each member reuses the same two offsets.
    pub bases: B,
    /// Start displacement shared by every member.
    pub start: TextOffset<U>,
    /// End displacement shared by every member.
    pub end: TextOffset<U>,
}

impl<B: TextPositionBatch, U: TextUnit> TextSpanBatch for OffsetSpanBatch<B, U> {
    /// The representation returned for each indexed batch member.
    type Member = OffsetSpan<B::Member, U>;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member {
        OffsetSpan {
            base: self.bases.get(idx),
            start: self.start,
            end: self.end,
        }
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32 {
        self.bases.len()
    }
}

/// A zero-based logical row, also representing its content span.
///
/// In the BST models the span excludes the LF terminator; a trailing LF leaves
/// a final empty row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Row(u32);

impl TextSpan for Row {}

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point<U: TextUnit> {
    /// Zero-based logical row.
    pub row: Row,
    /// Column measured in U from the row start.
    pub col: TextSize<U>,
}

impl<U: TextUnit> TextPosition for Point<U> {}

impl<U: TextUnit> TextSpan for Point<U> {}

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

/// A signed offset from a base, usable as both a position and a span.
///
/// As a span its endpoints are the base and the displaced position. Resolution
/// evaluates the base once; a negative offset can produce reversed bounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extent<P: TextPosition, U: TextUnit> {
    /// Undisplaced position and start-role endpoint when used as a span.
    pub base: P,
    /// Signed displacement to the position or end-role endpoint.
    pub offset: TextOffset<U>,
}

impl<P: TextPosition, U: TextUnit> TextPosition for Extent<P, U> {}

impl<P: TextPosition, U: TextUnit> TextSpan for Extent<P, U> {}

impl<P: TextPosition, U: TextUnit> Extent<P, U> {
    /// Construct a displacement from a base position without resolving it.
    #[inline]
    pub const fn new(base: P, offset: TextOffset<U>) -> Self {
        Self { base, offset }
    }

    /// Return the unsigned length from the base to the displaced position.
    #[inline]
    pub const fn size(&self) -> TextSize<U> {
        TextSize::new(self.offset.raw.unsigned_abs())
    }

    /// Clone the undisplaced base, the start endpoint of the extent span.
    #[inline]
    pub fn start(&self) -> P {
        self.base.clone()
    }

    /// Clone the displaced extent, the end endpoint of the span.
    #[inline]
    pub fn end(&self) -> Self {
        self.clone()
    }
}

impl<P: TextPosition, U: TextUnit> From<Extent<P, U>> for OffsetSpan<P, U> {
    /// Keep the base and express the extent as a span from zero to its displacement.
    #[inline]
    fn from(extent: Extent<P, U>) -> Self {
        Self::new(extent.base, TextOffset::new(0), extent.offset)
    }
}

/// Position bases sharing one signed displacement, usable as positions or spans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtentBatch<B: TextPositionBatch, U: TextUnit> {
    /// Indexed bases, preserving caller order.
    pub bases: B,
    /// Signed displacement reused for every member.
    pub offset: TextOffset<U>,
}

impl<B: TextPositionBatch, U: TextUnit> TextPositionBatch for ExtentBatch<B, U> {
    /// The representation returned for each indexed batch member.
    type Member = Extent<B::Member, U>;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member {
        Extent {
            base: self.bases.get(idx),
            offset: self.offset,
        }
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32 {
        self.bases.len()
    }
}

impl<B: TextPositionBatch, U: TextUnit> TextSpanBatch for ExtentBatch<B, U> {
    /// The representation returned for each indexed batch member.
    type Member = Extent<B::Member, U>;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member {
        Extent {
            base: self.bases.get(idx),
            offset: self.offset,
        }
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32 {
        self.bases.len()
    }
}

/// A borrowed batch of positions in caller-supplied order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionSliceBatch<'a, P: TextPosition>(&'a [P]);

impl<'a, P: TextPosition> PositionSliceBatch<'a, P> {
    /// Borrow positions without allocating a batch buffer.
    ///
    /// Panics if the slice length exceeds `u32::MAX`.
    #[inline]
    pub const fn new(positions: &'a [P]) -> Self {
        assert!(
            positions.len() <= u32::MAX as usize,
            "position batch is too long"
        );
        Self(positions)
    }
}

impl<P: TextPosition> TextPositionBatch for PositionSliceBatch<'_, P> {
    type Member = P;

    #[inline]
    fn get(&self, idx: u32) -> P {
        self.0[idx as usize].clone()
    }

    #[inline]
    fn len(&self) -> u32 {
        self.0.len() as u32
    }
}

/// A borrowed batch of spans in caller-supplied order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanSliceBatch<'a, S: TextSpan>(&'a [S]);

impl<'a, S: TextSpan> SpanSliceBatch<'a, S> {
    /// Borrow spans without allocating a batch buffer.
    ///
    /// Panics if the slice length exceeds `u32::MAX`.
    #[inline]
    pub const fn new(spans: &'a [S]) -> Self {
        assert!(spans.len() <= u32::MAX as usize, "span batch is too long");
        Self(spans)
    }
}

impl<S: TextSpan> TextSpanBatch for SpanSliceBatch<'_, S> {
    type Member = S;

    #[inline]
    fn get(&self, idx: u32) -> S {
        self.0[idx as usize].clone()
    }

    #[inline]
    fn len(&self) -> u32 {
        self.0.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AbsolutePosition, AnchorCreationError, BatchAnchorCreationError, BoundsSpan, Extent,
        ExtentBatch, InvalidHandle, OffsetSpan, OffsetSpanBatch, Point, PositionError,
        PositionSliceBatch, Row, SortedAbsolutePositionBatch, SortedBatchError, TextEditBatch,
        TextOffset, TextSize,
    };
    use crate::{
        anchor::bst::{Anchor, structural::StructuralAnchorBst1D},
        model::{
            EditText, ReadTextPosition, ReadTextSpan, VisitTextLines,
            anchor::{
                AnchorAffinity, AnchorHandle, BatchCreateAnchors, BatchCreatePairs,
                CoincidentAnchorAccess, CreateAnchor, CreatePair, DestroyAnchor, DestroyPair,
                PairAffinity, PositionQuery, PositionResolution, SpanResolution,
                StructuralEditModel,
            },
            unit::{ByteUnit, CharUnit, Utf16Unit},
        },
        rope::bst::RopeBst2D,
    };

    #[test]
    fn checked_reads_preserve_the_output_on_invalid_input() {
        let rope = RopeBst2D::from_text("a".repeat(2048) + "é");
        let at = AbsolutePosition::<ByteUnit>::new;
        let mut out = String::from("existing");
        assert_eq!(
            rope.try_read_span_into(BoundsSpan::new(at(0), at(2049)), &mut out),
            Err(PositionError::InvalidSplit)
        );
        assert_eq!(out, "existing");
        assert_eq!(
            rope.try_read_position(at(2050)),
            Err(PositionError::OutOfBounds)
        );
        let mut lines = String::from("existing");
        let mut line_ranges = vec![0..8];
        assert_eq!(
            VisitTextLines::try_read_lines_into(&rope, 1..3, &mut lines, &mut line_ranges),
            Err(PositionError::OutOfBounds)
        );
        assert_eq!(lines, "existing");
        assert_eq!(line_ranges, [0..8]);
    }

    #[test]
    fn checked_anchor_batches_validate_buffers_and_report_completed_entries() {
        let mut model = StructuralAnchorBst1D::with_size(TextSize::new(4));
        let at = AbsolutePosition::<ByteUnit>::new;
        let positions = [at(2), at(1)];
        assert_eq!(
            SortedAbsolutePositionBatch::try_from_sorted(&positions),
            Err(SortedBatchError::Unsorted)
        );
        let positions = [at(2), at(2)];
        // SAFETY: These coordinates are nondecreasing and there are two entries.
        let sorted = unsafe { SortedAbsolutePositionBatch::from_sorted_unchecked(&positions) };
        let mut out = [Anchor::START_SENTINEL; 2];
        assert_eq!(
            BatchCreateAnchors::try_batch_create_anchors(
                &mut model,
                &sorted,
                &mut out[..1],
                AnchorAffinity::After
            ),
            Err(BatchAnchorCreationError::OutputTooShort)
        );
        assert_eq!(out, [Anchor::START_SENTINEL; 2]);
        BatchCreateAnchors::try_batch_create_anchors(
            &mut model,
            &sorted,
            &mut out,
            AnchorAffinity::After,
        )
        .unwrap();
        for anchor in out {
            assert_eq!(model.try_resolve_position(anchor), Ok(at(2)));
        }

        let positions = [at(1), at(5)];
        let batch = PositionSliceBatch::new(&positions);
        assert_eq!(
            BatchCreateAnchors::try_batch_create_anchors(
                &mut model,
                &batch,
                &mut out,
                AnchorAffinity::After
            ),
            Err(BatchAnchorCreationError::Create {
                completed: 1,
                error: AnchorCreationError::Position(PositionError::OutOfBounds)
            })
        );
        let released = out[0];
        model.destroy_anchor(released);
        assert_eq!(model.try_anchor_pair(released), Err(InvalidHandle));
        assert!(matches!(
            model.try_query_position_at(at(5)),
            Err(PositionError::OutOfBounds)
        ));
    }

    #[test]
    fn absolute_position_arithmetic_checks_coordinate_and_offset_ranges() {
        let at = AbsolutePosition::<ByteUnit>::new;
        let offset = TextOffset::<ByteUnit>::new;
        let high = at(i32::MAX as u32 + 1);
        let low = at(i32::MAX as u32);
        assert_eq!(low.checked_shift(offset(1)), Some(high));
        assert_eq!(high.checked_shift(offset(-1)), Some(low));
        assert_eq!(at(0).checked_shift(offset(-1)), None);
        assert_eq!(at(u32::MAX).checked_shift(offset(1)), None);
        assert_eq!(high.offset_from(low), offset(1));
        assert_eq!(low.offset_from(high), offset(-1));
        assert_eq!(at(0).checked_offset_from(high), Some(offset(i32::MIN)));
        assert_eq!(high.checked_offset_from(at(0)), None);
        assert_eq!(at(0).checked_offset_from(at(u32::MAX)), None);
        assert_eq!(at(u32::MAX).distance_to(at(0)), TextSize::new(u32::MAX));
    }

    #[test]
    fn text_offset_subtraction_checks_both_limits() {
        let offset = TextOffset::<ByteUnit>::new;
        assert_eq!(offset(3).checked_sub(offset(-2)), Some(offset(5)));
        assert_eq!(
            offset(-1).checked_sub(offset(i32::MAX)),
            Some(offset(i32::MIN))
        );
        assert_eq!(offset(i32::MIN).checked_sub(offset(1)), None);
        assert_eq!(offset(i32::MAX).checked_sub(offset(-1)), None);
    }

    #[test]
    fn span_utilities_preserve_direction_until_normalized() {
        let at = AbsolutePosition::<CharUnit>::new;
        let reversed = BoundsSpan::new(at(9), at(4));
        assert_eq!(reversed.normalized(), BoundsSpan::new(at(4), at(9)));
        assert_eq!(reversed.start, at(9));
        assert_eq!(reversed.size(), TextSize::new(5));
        assert!(!reversed.is_empty());
        assert!(BoundsSpan::at(at(9)).is_empty());

        let offset = TextOffset::<CharUnit>::new;
        let extent = Extent::new(at(9), offset(i32::MIN));
        assert_eq!(extent.size(), TextSize::new(i32::MIN.unsigned_abs()));
        assert_eq!(
            OffsetSpan::from(extent),
            OffsetSpan::new(at(9), offset(0), offset(i32::MIN))
        );
        let span = OffsetSpan::new(at(9), offset(i32::MIN), offset(i32::MAX));
        assert_eq!(span.size(), TextSize::new(u32::MAX));
    }

    #[test]
    fn point_extent_rejects_unrepresentable_columns() {
        let row = Row::new(7);
        let point = Point::<Utf16Unit>::new(row, TextSize::new(i32::MAX as u32));
        let end = Extent::new(row.start(), TextOffset::new(i32::MAX));
        assert_eq!(point.checked_as_extent(), Some(end.clone()));
        assert_eq!(point.end(), end);
        assert_eq!(
            Point::<Utf16Unit>::new(row, TextSize::new(i32::MAX as u32 + 1)).checked_as_extent(),
            None
        );
    }

    #[test]
    fn borrowed_batches_work_with_model_operations() {
        let at = AbsolutePosition::<ByteUnit>::new;
        let positions = [at(4), at(0), at(4)];
        let mut model = StructuralAnchorBst1D::with_size(TextSize::new(5));
        let mut borrowed = [Anchor::START_SENTINEL; 3];
        model.batch_create_anchors(
            &PositionSliceBatch::new(&positions),
            &mut borrowed,
            AnchorAffinity::After,
        );
        assert_eq!(
            borrowed.map(|anchor| model.resolve_position(anchor)),
            positions
        );
        let next = model.query_position_right(at(2));
        assert_eq!(next.distance, TextSize::new(2));
        StructuralEditModel::batch_apply_edit(
            &mut model,
            &PositionSliceBatch::new(&positions),
            TextOffset::new(0),
            TextSize::new(1),
        );
        assert_eq!(model.size(), TextSize::new(8));

        let mut rope = RopeBst2D::from_text("abcde");
        let positions = [at(0), at(4)];
        EditText::try_apply_batch(
            &mut rope,
            TextEditBatch::new(
                &PositionSliceBatch::new(&positions),
                TextOffset::new(1),
                "!",
            ),
        )
        .unwrap();
        assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(5))), "!bcd!");
        assert_eq!(
            EditText::try_apply_edit(
                &mut rope,
                super::TextEdit::new(at(99), TextOffset::new(0), "x"),
            ),
            Err(super::ReplaceTextError::OutOfBounds)
        );
        rope.apply_edit(super::TextEdit::new(at(5), TextOffset::new(0), "!"));
        assert_eq!(rope.read_span(BoundsSpan::new(at(0), at(6))), "!bcd!!");
    }

    /// Sorted batches exercise the packed-coordinate view and transparent output-buffer adapter together.
    #[test]
    fn sorted_anchor_batches_preserve_duplicates_and_release_references() {
        let mut model = StructuralAnchorBst1D::with_size(TextSize::new(10));
        let values = [0, 0, 2, 5, 5, 9, 10];
        let batch = values.map(AbsolutePosition::new);
        let batch = SortedAbsolutePositionBatch::<ByteUnit>::from_sorted(&batch);
        let mut out = vec![Anchor::START_SENTINEL; values.len()];
        model.batch_create_anchors(&batch, &mut out, AnchorAffinity::After);
        for (&handle, position) in out.iter().zip(values) {
            let actual: AbsolutePosition<ByteUnit> = model.resolve_position(handle);
            assert_eq!(actual.raw, position);
            let count = model
                .coincident_anchors(model.coincident_anchors_of(handle))
                .count();
            assert_eq!(
                count,
                values.iter().filter(|&&other| other == position).count()
            );
        }
        for handle in out {
            model.destroy_anchor(handle);
        }
        for value in values {
            assert!(
                model
                    .query_position_at(AbsolutePosition::<ByteUnit>::new(value))
                    .is_none()
            );
        }
        assert_eq!(model.size(), TextSize::new(10));
    }

    /// Character and UTF-16 batches must convert native positions before splitting UTF-8 storage.
    #[test]
    fn sorted_batches_convert_unicode_coordinates() {
        macro_rules! exercise {
            ($unit:ty, $values:expr) => {{
                let values = $values;
                let mut model = RopeBst2D::from_text("aé🙂\nx");
                let batch = values.map(AbsolutePosition::new);
                let batch = SortedAbsolutePositionBatch::<$unit>::from_sorted(&batch);
                let mut out = vec![Anchor::START_SENTINEL; values.len()];
                model.batch_create_anchors(&batch, &mut out, AnchorAffinity::Before);
                for (&handle, byte) in out.iter().zip([0, 1, 3, 3, 7, 8, 9]) {
                    let actual: AbsolutePosition<ByteUnit> = model.resolve_position(handle);
                    assert_eq!(actual.raw, byte);
                }
                for handle in out {
                    model.destroy_anchor(handle);
                }
                assert_eq!(
                    model.read_span(BoundsSpan::new(
                        Anchor::START_SENTINEL,
                        Anchor::END_SENTINEL
                    )),
                    "aé🙂\nx"
                );
            }};
        }
        exercise!(CharUnit, [0, 1, 2, 2, 3, 4, 5]);
        exercise!(Utf16Unit, [0, 1, 2, 2, 4, 5, 6]);
    }

    /// Shared-offset batches work both as positions and as owned pair spans.
    #[test]
    fn extent_and_offset_batches_create_independent_owned_results() {
        let mut model = StructuralAnchorBst1D::with_size(TextSize::new(20));
        let bases = vec![
            model.create_anchor(AbsolutePosition::<ByteUnit>::new(4), AnchorAffinity::Before),
            model.create_anchor(
                AbsolutePosition::<ByteUnit>::new(12),
                AnchorAffinity::Before,
            ),
        ];
        let extents: ExtentBatch<_, ByteUnit> = ExtentBatch {
            bases: PositionSliceBatch::new(&bases),
            offset: TextOffset::<ByteUnit>::new(2),
        };
        let mut anchors = [Anchor::START_SENTINEL; 2];
        model.batch_create_anchors(&extents, &mut anchors, AnchorAffinity::After);
        for (anchor, expected) in anchors.into_iter().zip([6, 14]) {
            let actual: AbsolutePosition<ByteUnit> = model.resolve_position(anchor);
            assert_eq!(actual.raw, expected);
        }
        let first = model.create_pair(BoundsSpan::new(bases[0], bases[0]), PairAffinity::Outer);
        let offsets: OffsetSpanBatch<_, ByteUnit> = OffsetSpanBatch {
            bases: PositionSliceBatch::new(&bases),
            start: TextOffset::<ByteUnit>::new(-1),
            end: TextOffset::new(3),
        };
        let mut pairs = [first; 2];
        model.batch_create_pairs(&offsets, &mut pairs, PairAffinity::Inner);
        for (pair, (start, end)) in pairs.into_iter().zip([(3, 7), (11, 15)]) {
            let actual: BoundsSpan<AbsolutePosition<ByteUnit>> = model.resolve_span(pair);
            assert_eq!((actual.start.raw, actual.end.raw), (start, end));
            model.destroy_pair(pair);
        }
        model.destroy_pair(first);
    }
}
