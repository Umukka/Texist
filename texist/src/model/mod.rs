//! Position and span representations, batches, and text model capabilities.
//!
//! Units describe coordinates, not storage. Constructors generally store coordinates
//! without checking document bounds; models resolve and validate them when needed.
//! Bounds may be reversed; operations that normalize them say so in their contract.
//! An extent is both an offset position and the span from its base to that position.

pub mod anchor;
mod edit;
pub mod unit;

pub use edit::{
    BatchTextEditError, DeleteTextError, EditText, InsertTextError, ReplaceTextError, TextEdit,
    TextEditBatch,
};

use std::{marker::PhantomData, ops::Range, slice};
use unit::TextUnit;
use unyk::marker::PhantomInvariant;

/// Extract UTF-8 text for a model-resolvable span.
pub trait ReadTextSpan<S: TextSpan> {
    /// Read normalized, half-open bounds. A nonempty span must have endpoints
    /// on Unicode scalar boundaries so the result is valid UTF-8.
    fn read_span(&self, span: S) -> String;
    /// Append the selected text to out, preserving its existing contents.
    fn read_span_into(&self, span: S, out: &mut String) -> ();
}

/// Read a unit value at a model-resolvable position in the requested unit.
pub trait ReadTextPosition<P: TextPosition, U: TextUnit> {
    /// Resolve pos in U and read the unit beginning there. EOF has no unit
    /// to read. UTF-16 reads can select either surrogate of a scalar value.
    fn read_position(&self, pos: P) -> U;
}

/// Measure document length in the selected coordinate unit.
pub trait TextLength<U: TextUnit> {
    fn size_in(&self) -> u32;
}

/// Visit the starts of consecutive LF-delimited rows in the selected unit.
pub trait VisitRowStarts<U: TextUnit> {
    /// Visit a valid half-open range of zero-based rows in document order.
    /// Row zero starts at zero. A final LF is followed by an empty row.
    fn visit_row_starts(&self, rows: Range<u32>, visit: impl FnMut(AbsolutePosition<U>));
}

/// A position representation with a corresponding batch representation.
///
/// Equality compares the representation; resolving equal document positions from
/// different representations or handles is a model operation.
pub trait TextPosition: Clone + Eq {
    /// The batch representation for values of this position or span type.
    type Batch: TextPositionBatch<Member = Self>;
}

/// An indexed, ordered collection of position representations.
pub trait TextPositionBatch: Sized {
    /// The representation returned for each indexed batch member.
    type Member: TextPosition;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member;

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32;
}

/// A span representation with a corresponding batch representation.
pub trait TextSpan: Clone + Eq {
    /// The batch representation for values of this position or span type.
    type Batch: TextSpanBatch<Member = Self>;
}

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct TextSize<U: TextUnit> {
    /// Unsigned length in U.
    pub raw: u32,
    /// Invariant marker keeping different coordinate units distinct.
    _unit: PhantomInvariant<U>,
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
    #[inline]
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

    /// Return self minus other in the associated coordinate unit; this is subtraction, not displacement addition.
    #[inline]
    pub const fn offset(self, other: Self) -> Self {
        Self::new(self.raw - other.raw)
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
pub struct SortedAbsolutePositionBatch<U: TextUnit>(Box<[AbsolutePosition<U>]>);

impl<U: TextUnit> SortedAbsolutePositionBatch<U> {
    /// Wrap absolute positions already in nondecreasing order, including duplicates.
    ///
    /// Panics if the positions are out of order. Use this batch with shared-descent
    /// anchor creation when an editor already has all target positions.
    pub fn from_sorted(positions: Box<[AbsolutePosition<U>]>) -> Self {
        assert!(
            positions.is_sorted_by(|a, b| a.raw <= b.raw),
            "positions must be nondecreasing"
        );
        Self(positions)
    }

    /// Borrow the packed u32 coordinates using AbsolutePosition's transparent representation.
    pub(crate) fn as_raw_ref(&self) -> &[u32] {
        let ptr = self.0.as_ptr() as *const u32;
        let len = self.0.len();
        unsafe { slice::from_raw_parts(ptr, len) }
    }
}

impl<U: TextUnit> TextPositionBatch for SortedAbsolutePositionBatch<U> {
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

    /// Return self minus other in the associated coordinate unit; this is subtraction, not displacement addition.
    #[inline]
    pub const fn offset(self, other: Self) -> TextOffset<U> {
        TextOffset::new(self.raw as i32 - other.raw as i32)
    }
}

impl<U: TextUnit> TextPosition for AbsolutePosition<U> {
    /// The batch representation for values of this position or span type.
    type Batch = PositionArrayBatch<Self>;
}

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
        TextSize::new(self.start.raw.abs_diff(self.end.raw))
    }
}

impl<P: TextPosition> BoundsSpan<P> {
    /// Store both endpoints unchanged, including reversed bounds.
    #[inline]
    pub const fn new(start: P, end: P) -> Self {
        Self { start, end }
    }
}

impl<P: TextPosition> TextSpan for BoundsSpan<P> {
    /// The batch representation for values of this position or span type.
    type Batch = SpanArrayBatch<Self>;
}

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
        TextSize::new((self.start.raw - self.end.raw).unsigned_abs())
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

impl<P: TextPosition, U: TextUnit> TextSpan for OffsetSpan<P, U> {
    /// The batch representation for values of this position or span type.
    type Batch = OffsetSpanBatch<P, U>;
}

/// Position bases sharing the same start and end displacements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetSpanBatch<P: TextPosition, U: TextUnit> {
    /// Indexed position bases; each member reuses the same two offsets.
    pub bases: P::Batch,
    /// Start displacement shared by every member.
    pub start: TextOffset<U>,
    /// End displacement shared by every member.
    pub end: TextOffset<U>,
}

impl<P: TextPosition, U: TextUnit> TextSpanBatch for OffsetSpanBatch<P, U> {
    /// The representation returned for each indexed batch member.
    type Member = OffsetSpan<P, U>;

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
        self.bases.len() as u32
    }
}

/// A zero-based logical row, also representing its content span.
///
/// In the BST models the span excludes the LF terminator; a trailing LF leaves
/// a final empty row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Row(u32);

impl TextSpan for Row {
    /// The batch representation for values of this position or span type.
    type Batch = SpanArrayBatch<Self>;
}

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
    pub const fn row(self) -> Row {
        self.0
    }
}

impl TextPosition for LineStart {
    /// The batch representation for values of this position or span type.
    type Batch = PositionArrayBatch<Self>;
}

/// The content end of a logical row, excluding its terminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct LineEnd(Row);

impl LineEnd {
    /// Return the zero-based logical row named by this line position.
    pub const fn row(self) -> Row {
        self.0
    }
}

impl TextPosition for LineEnd {
    /// The batch representation for values of this position or span type.
    type Batch = PositionArrayBatch<Self>;
}

/// A zero-based row and a column measured in U.
///
/// As a position it denotes row start plus column. As a span it denotes the
/// prefix from row start to that column, excluding any line terminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point<U: TextUnit> {
    /// Zero-based logical row.
    pub row: Row,
    /// Column measured in U from the row start.
    pub col: u32,
    /// Invariant marker distinguishing column units.
    _unit: PhantomInvariant<U>,
}

impl<U: TextUnit> TextPosition for Point<U> {
    /// The batch representation for values of this position or span type.
    type Batch = PositionArrayBatch<Self>;
}

impl<U: TextUnit> TextSpan for Point<U> {
    /// The batch representation for values of this position or span type.
    type Batch = SpanArrayBatch<Self>;
}

impl<U: TextUnit> Point<U> {
    /// Store a zero-based row and a column in U without validating the row or line width.
    pub const fn new(row: Row, col: u32) -> Self {
        Self {
            row,
            col,
            _unit: PhantomData,
        }
    }

    /// Return the row-start position of this point's prefix span.
    #[inline]
    pub const fn start(&self) -> LineStart {
        LineStart(self.row)
    }

    /// Express the point as an extent from row start.
    ///
    /// The column is cast to i32; callers requiring the same nonnegative coordinate
    /// must keep it within the representable signed-offset range.
    #[inline]
    pub const fn end(&self) -> Extent<LineStart, U> {
        Extent {
            base: LineStart(self.row),
            offset: TextOffset::new(self.col as i32),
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

impl<P: TextPosition, U: TextUnit> TextPosition for Extent<P, U> {
    /// The batch representation for values of this position or span type.
    type Batch = ExtentBatch<P, U>;
}

impl<P: TextPosition, U: TextUnit> TextSpan for Extent<P, U> {
    /// The batch representation for values of this position or span type.
    type Batch = ExtentBatch<P, U>;
}

impl<P: TextPosition, U: TextUnit> Extent<P, U> {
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

/// Position bases sharing one signed displacement, usable as positions or spans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtentBatch<P: TextPosition, U: TextUnit> {
    /// Indexed bases, preserving caller order.
    pub bases: P::Batch,
    /// Signed displacement reused for every member.
    pub offset: TextOffset<U>,
}

impl<P: TextPosition, U: TextUnit> TextPositionBatch for ExtentBatch<P, U> {
    /// The representation returned for each indexed batch member.
    type Member = Extent<P, U>;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member {
        Extent {
            base: self.bases.get(idx),
            offset: self.offset,
        }
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32 {
        self.bases.len() as u32
    }
}

impl<P: TextPosition, U: TextUnit> TextSpanBatch for ExtentBatch<P, U> {
    /// The representation returned for each indexed batch member.
    type Member = Extent<P, U>;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member {
        Extent {
            base: self.bases.get(idx),
            offset: self.offset,
        }
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32 {
        self.bases.len() as u32
    }
}

/// An owned array of position representations, in caller-supplied order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct PositionArrayBatch<P: TextPosition>(pub Box<[P]>);

impl<P: TextPosition> From<Box<[P]>> for PositionArrayBatch<P> {
    /// Transfer the supplied representation into its wrapper without changing member order.
    fn from(value: Box<[P]>) -> Self {
        Self(value)
    }
}

impl<P: TextPosition> TextPositionBatch for PositionArrayBatch<P> {
    /// The representation returned for each indexed batch member.
    type Member = P;

    /// Return the batch member at idx; panic if the index is out of bounds.
    #[inline]
    fn get(&self, idx: u32) -> Self::Member {
        self.0[idx as usize].clone()
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    #[inline]
    fn len(&self) -> u32 {
        self.0.len() as u32
    }
}

/// An owned array of span representations, in caller-supplied order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct SpanArrayBatch<S: TextSpan>(pub Box<[S]>);

impl<S: TextSpan> From<Box<[S]>> for SpanArrayBatch<S> {
    /// Transfer the supplied representation into its wrapper without changing member order.
    fn from(value: Box<[S]>) -> Self {
        Self(value)
    }
}

impl<S: TextSpan> TextSpanBatch for SpanArrayBatch<S> {
    /// The representation returned for each indexed batch member.
    type Member = S;

    /// Return the batch member at idx; panic if the index is out of bounds.
    #[inline]
    fn get(&self, idx: u32) -> Self::Member {
        self.0[idx as usize].clone()
    }

    /// Return the batch member count as a u32 coordinate-sized value.
    #[inline]
    fn len(&self) -> u32 {
        self.0.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AbsolutePosition, BoundsSpan, ExtentBatch, OffsetSpanBatch, PositionArrayBatch,
        SortedAbsolutePositionBatch, TextOffset,
    };
    use crate::{
        anchor::bst::{Anchor, structural::StructuralAnchorBst1D},
        model::{
            ReadTextSpan,
            anchor::{
                AnchorAffinity, AnchorHandle, BatchCreateAnchors, BatchCreatePairs,
                CoincidentAnchorAccess, CreateAnchor, CreatePair, DestroyAnchor, DestroyPair,
                PairAffinity, PositionQuery, PositionResolution, SpanResolution,
            },
            unit::{ByteUnit, CharUnit, Utf16Unit},
        },
        rope::RopeBst2D,
    };

    /// Sorted batches exercise the packed-coordinate view and transparent output-buffer adapter together.
    #[test]
    fn sorted_anchor_batches_preserve_duplicates_and_release_references() {
        let mut model = StructuralAnchorBst1D::with_size(10);
        let values = [0, 0, 2, 5, 5, 9, 10];
        let batch = SortedAbsolutePositionBatch::<ByteUnit>::from_sorted(
            values.map(AbsolutePosition::new).into(),
        );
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
        assert_eq!(model.size(), 10);
    }

    /// Character and UTF-16 batches must convert native positions before splitting UTF-8 storage.
    #[test]
    fn sorted_batches_convert_unicode_coordinates() {
        macro_rules! exercise {
            ($unit:ty, $values:expr) => {{
                let values = $values;
                let mut model = RopeBst2D::from_text("aé🙂\nx");
                let batch = SortedAbsolutePositionBatch::<$unit>::from_sorted(
                    values.map(AbsolutePosition::new).into(),
                );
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
        let mut model = StructuralAnchorBst1D::with_size(20);
        let bases = PositionArrayBatch::from(
            vec![
                model.create_anchor(AbsolutePosition::<ByteUnit>::new(4), AnchorAffinity::Before),
                model.create_anchor(
                    AbsolutePosition::<ByteUnit>::new(12),
                    AnchorAffinity::Before,
                ),
            ]
            .into_boxed_slice(),
        );
        let extents: ExtentBatch<Anchor, ByteUnit> = ExtentBatch {
            bases: bases.clone(),
            offset: TextOffset::<ByteUnit>::new(2),
        };
        let mut anchors = [Anchor::START_SENTINEL; 2];
        model.batch_create_anchors(&extents, &mut anchors, AnchorAffinity::After);
        for (anchor, expected) in anchors.into_iter().zip([6, 14]) {
            let actual: AbsolutePosition<ByteUnit> = model.resolve_position(anchor);
            assert_eq!(actual.raw, expected);
        }
        let first = model.create_pair(BoundsSpan::new(bases.0[0], bases.0[0]), PairAffinity::Outer);
        let offsets: OffsetSpanBatch<Anchor, ByteUnit> = OffsetSpanBatch {
            bases,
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
