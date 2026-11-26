//! Position comparison and span operations.

use super::{AnchorModel, SpanResolution};
use crate::model::{
    AbsolutePosition, BoundsSpan, PositionError, TextPosition, TextSize, TextSpan, unit::TextUnit,
};
use std::cmp;

/// Compare positions in document order rather than by handle identity.
pub trait PositionOperations<P: TextPosition>: AnchorModel {
    /// Compare document coordinates; handle identities must not be used as positional ordering.
    fn try_compare_pos(&mut self, p1: P, p2: P) -> Result<cmp::Ordering, PositionError>;

    #[inline(always)]
    fn compare_pos(&mut self, p1: P, p2: P) -> cmp::Ordering {
        self.try_compare_pos(p1, p2).expect("compare pos failed")
    }

    /// Test whether the two positions compare equal in document order.
    #[inline]
    fn is_eq_pos(&mut self, p1: P, p2: P) -> bool {
        self.compare_pos(p1, p2) == cmp::Ordering::Equal
    }

    /// Test whether the two positions differ in document order.
    #[inline]
    fn is_ne_pos(&mut self, p1: P, p2: P) -> bool {
        self.compare_pos(p1, p2) != cmp::Ordering::Equal
    }

    /// Test whether the first position is strictly after the second.
    #[inline]
    fn is_gt_pos(&mut self, p1: P, p2: P) -> bool {
        self.compare_pos(p1, p2) == cmp::Ordering::Greater
    }

    /// Test whether the first position is strictly before the second.
    #[inline]
    fn is_lt_pos(&mut self, p1: P, p2: P) -> bool {
        self.compare_pos(p1, p2) == cmp::Ordering::Less
    }

    /// Test whether the first position is at or after the second.
    #[inline]
    fn is_ge_pos(&mut self, p1: P, p2: P) -> bool {
        matches!(
            self.compare_pos(p1, p2),
            cmp::Ordering::Greater | cmp::Ordering::Equal
        )
    }

    /// Test whether the first position is at or before the second.
    #[inline]
    fn is_le_pos(&mut self, p1: P, p2: P) -> bool {
        matches!(
            self.compare_pos(p1, p2),
            cmp::Ordering::Less | cmp::Ordering::Equal
        )
    }
    fn try_is_eq_pos(&mut self, p1: P, p2: P) -> Result<bool, PositionError> {
        Ok(self.try_compare_pos(p1, p2)? == cmp::Ordering::Equal)
    }

    fn try_is_ne_pos(&mut self, p1: P, p2: P) -> Result<bool, PositionError> {
        Ok(self.try_compare_pos(p1, p2)? != cmp::Ordering::Equal)
    }

    fn try_is_lt_pos(&mut self, p1: P, p2: P) -> Result<bool, PositionError> {
        Ok(self.try_compare_pos(p1, p2)? == cmp::Ordering::Less)
    }

    fn try_is_gt_pos(&mut self, p1: P, p2: P) -> Result<bool, PositionError> {
        Ok(self.try_compare_pos(p1, p2)? == cmp::Ordering::Greater)
    }

    fn try_is_le_pos(&mut self, p1: P, p2: P) -> Result<bool, PositionError> {
        Ok(self.try_compare_pos(p1, p2)? != cmp::Ordering::Greater)
    }

    fn try_is_ge_pos(&mut self, p1: P, p2: P) -> Result<bool, PositionError> {
        Ok(self.try_compare_pos(p1, p2)? != cmp::Ordering::Less)
    }
}

/// Intersection and contiguous union of normalized spans.
///
/// An empty intersection is None. Touching nonempty spans can form a union;
/// disjoint nonempty spans cannot. Empty spans are ignored in unions; two empty
/// spans select the earlier position.
pub trait SpanOperations<S: TextSpan, U: TextUnit>: AnchorModel {
    /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
    fn resolve_intersection(&mut self, s1: S, s2: S) -> Option<BoundsSpan<AbsolutePosition<U>>>;

    /// Return the intersection length, using zero for empty or disjoint spans.
    fn intersection_size(&mut self, s1: S, s2: S) -> TextSize<U> {
        if let Some(span) = self.resolve_intersection(s1, s2) {
            span.size()
        } else {
            TextSize::zero()
        }
    }

    /// Return a contiguous normalized union, or None for disjoint nonempty spans.
    ///
    /// Touching spans join; empty operands are ignored, with two empties choosing
    /// the earlier coordinate.
    fn resolve_union(&mut self, s1: S, s2: S) -> Option<BoundsSpan<AbsolutePosition<U>>>;

    /// Return the contiguous union length, or zero when no contiguous union exists.
    fn union_size(&mut self, s1: S, s2: S) -> TextSize<U> {
        if let Some(span) = self.resolve_union(s1, s2) {
            span.size()
        } else {
            TextSize::zero()
        }
    }
    fn try_resolve_intersection(
        &mut self,
        s1: S,
        s2: S,
    ) -> Result<Option<BoundsSpan<AbsolutePosition<U>>>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanOperations<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let s1 = self.try_resolve_span(s1)?;
        let s2 = self.try_resolve_span(s2)?;
        Ok(<Self as SpanOperations<
            BoundsSpan<AbsolutePosition<U>>,
            U,
        >>::resolve_intersection(self, s1, s2))
    }

    fn try_intersection_size(&mut self, s1: S, s2: S) -> Result<TextSize<U>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanOperations<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let s1 = self.try_resolve_span(s1)?;
        let s2 = self.try_resolve_span(s2)?;
        Ok(<Self as SpanOperations<
            BoundsSpan<AbsolutePosition<U>>,
            U,
        >>::intersection_size(self, s1, s2))
    }

    fn try_resolve_union(
        &mut self,
        s1: S,
        s2: S,
    ) -> Result<Option<BoundsSpan<AbsolutePosition<U>>>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanOperations<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let s1 = self.try_resolve_span(s1)?;
        let s2 = self.try_resolve_span(s2)?;
        Ok(<Self as SpanOperations<
            BoundsSpan<AbsolutePosition<U>>,
            U,
        >>::resolve_union(self, s1, s2))
    }

    fn try_union_size(&mut self, s1: S, s2: S) -> Result<TextSize<U>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanOperations<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let s1 = self.try_resolve_span(s1)?;
        let s2 = self.try_resolve_span(s2)?;
        Ok(<Self as SpanOperations<
            BoundsSpan<AbsolutePosition<U>>,
            U,
        >>::union_size(self, s1, s2))
    }
}
