//! Typed absolute positions, lengths, and displacements.

use super::unit::TextUnit;
use std::{cmp::Ordering, marker::PhantomData, ops::Range};
use unyk::marker::PhantomInvariant;

/// A position representation.
///
/// Equality compares the representation; resolving equal document positions from
/// different representations or handles is a model operation.
pub trait TextPosition: Clone + Eq {}

/// An unsigned length measured in U, independent of a document location.
#[derive(Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct TextSize<U: TextUnit> {
    /// Unsigned length in U.
    pub raw: u32,
    /// Invariant marker keeping different coordinate units distinct.
    _unit: PhantomInvariant<U>,
}

impl<U: TextUnit> Copy for TextSize<U> {}

impl<U: TextUnit> Clone for TextSize<U> {
    fn clone(&self) -> Self {
        *self
    }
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
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct TextOffset<U: TextUnit> {
    /// Signed displacement in U.
    pub raw: i32,
    /// Invariant marker keeping different coordinate units distinct.
    _unit: PhantomInvariant<U>,
}

impl<U: TextUnit> Copy for TextOffset<U> {}

impl<U: TextUnit> Clone for TextOffset<U> {
    fn clone(&self) -> Self {
        *self
    }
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
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct AbsolutePosition<U: TextUnit> {
    /// Zero-based coordinate in U.
    pub raw: u32,
    /// Invariant marker distinguishing coordinate units without storing a unit value.
    _unit: PhantomInvariant<U>,
}

impl<U: TextUnit> Copy for AbsolutePosition<U> {}

impl<U: TextUnit> Clone for AbsolutePosition<U> {
    fn clone(&self) -> Self {
        *self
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
