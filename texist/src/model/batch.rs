//! Borrowed and derived collections of positions and spans.

use super::{
    AbsolutePosition, Extent, OffsetSpan, SortedBatchError, TextOffset, TextPosition, TextSpan,
    unit::TextUnit,
};
use std::slice;

/// An indexed, ordered collection of position representations.
pub trait TextPositionBatch: Sized {
    /// The representation returned for each indexed batch member.
    type Member: TextPosition;

    /// Return the batch member at idx; panic if the index is out of bounds.
    fn get(&self, idx: u32) -> Self::Member;

    /// Return the batch member count as a u32 coordinate-sized value.
    fn len(&self) -> u32;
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
