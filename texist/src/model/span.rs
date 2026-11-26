//! Representations of text ranges.

use super::{AbsolutePosition, TextOffset, TextPosition, TextSize, unit::TextUnit};

/// A span representation.
pub trait TextSpan: Clone + Eq {}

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
