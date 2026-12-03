//! Queries over anchor positions.

use super::{
    AnchorHandle, AnchorModel, CoincidentAnchorsHandle, PositionResolution, SpanResolution,
};
use crate::model::{
    AbsolutePosition, BoundsSpan, PositionError, TextPosition, TextSize, unit::TextUnit,
};
use std::collections::HashSet;

/// Query exact groups, and strict neighbors around a position.
pub trait PositionQuery<P: TextPosition, U: TextUnit>: AnchorModel {
    /// Return exact and surrounding relations for a position in the selected query unit.
    fn query_position(&mut self, pos: P) -> PositionQueryResult<Self, U>;

    /// Return strict neighbors around this position.
    #[inline]
    fn query_position_between(&mut self, pos: P) -> BetweenRelation<Self, U> {
        self.query_position(pos).between
    }

    /// Return strict neighboring groups with distances in U,.
    #[inline]
    fn query_position_surrounding(
        &mut self,
        pos: P,
    ) -> SurroundingAnchors<Self::CoincidentAnchors, U> {
        self.query_position_between(pos).surrounding_anchors
    }

    /// Return the strictly preceding group and its distance, or the distance to document start.
    #[inline]
    fn query_position_left(&mut self, pos: P) -> AnchorDistance<Self::CoincidentAnchors, U> {
        self.query_position_surrounding(pos).left
    }

    /// Return the strictly following group and its distance, or the distance to document end.
    #[inline]
    fn query_position_right(&mut self, pos: P) -> AnchorDistance<Self::CoincidentAnchors, U> {
        self.query_position_surrounding(pos).right
    }

    /// Return the exact coincident group, if any, without retaining it.
    #[inline]
    fn query_position_at(&mut self, pos: P) -> Option<AtRelation<Self>> {
        self.query_position(pos).at
    }
    /// Validate the position and return the requested relation.
    fn try_query_position(&mut self, pos: P) -> Result<PositionQueryResult<Self, U>, PositionError>
    where
        Self: PositionResolution<P, U> + PositionQuery<AbsolutePosition<U>, U>,
    {
        let pos = self.try_resolve_position(pos)?;
        Ok(<Self as PositionQuery<AbsolutePosition<U>, U>>::query_position(self, pos))
    }

    /// Validate the position and return the requested relation.
    fn try_query_position_between(
        &mut self,
        pos: P,
    ) -> Result<BetweenRelation<Self, U>, PositionError>
    where
        Self: PositionResolution<P, U> + PositionQuery<AbsolutePosition<U>, U>,
    {
        let pos = self.try_resolve_position(pos)?;
        Ok(<Self as PositionQuery<AbsolutePosition<U>, U>>::query_position_between(self, pos))
    }

    /// Validate the position and return the requested relation.
    fn try_query_position_surrounding(
        &mut self,
        pos: P,
    ) -> Result<SurroundingAnchors<Self::CoincidentAnchors, U>, PositionError>
    where
        Self: PositionResolution<P, U> + PositionQuery<AbsolutePosition<U>, U>,
    {
        let pos = self.try_resolve_position(pos)?;
        Ok(<Self as PositionQuery<AbsolutePosition<U>, U>>::query_position_surrounding(self, pos))
    }

    /// Validate the position and return the requested relation.
    fn try_query_position_left(
        &mut self,
        pos: P,
    ) -> Result<AnchorDistance<Self::CoincidentAnchors, U>, PositionError>
    where
        Self: PositionResolution<P, U> + PositionQuery<AbsolutePosition<U>, U>,
    {
        let pos = self.try_resolve_position(pos)?;
        Ok(<Self as PositionQuery<AbsolutePosition<U>, U>>::query_position_left(self, pos))
    }

    /// Validate the position and return the requested relation.
    fn try_query_position_right(
        &mut self,
        pos: P,
    ) -> Result<AnchorDistance<Self::CoincidentAnchors, U>, PositionError>
    where
        Self: PositionResolution<P, U> + PositionQuery<AbsolutePosition<U>, U>,
    {
        let pos = self.try_resolve_position(pos)?;
        Ok(<Self as PositionQuery<AbsolutePosition<U>, U>>::query_position_right(self, pos))
    }

    /// Validate the position and return the requested relation.
    fn try_query_position_at(&mut self, pos: P) -> Result<Option<AtRelation<Self>>, PositionError>
    where
        Self: PositionResolution<P, U> + PositionQuery<AbsolutePosition<U>, U>,
    {
        let pos = self.try_resolve_position(pos)?;
        Ok(<Self as PositionQuery<AbsolutePosition<U>, U>>::query_position_at(self, pos))
    }
}

/// Query endpoint relations and contained identities for a span.
pub trait SpanQuery<S, U: TextUnit>: AnchorModel {
    /// Query normalized bounds. Contained anchors use [start, end).
    fn query_span(&mut self, span: S) -> SpanQueryResult<Self, U>;

    /// Collect anchors contained by the normalized span.
    #[inline]
    fn query_span_contains(&mut self, span: S) -> ContainsRelation<Self> {
        self.query_span(span).contains
    }

    /// Collect anchors in the normalized half-open span.
    #[inline]
    fn query_span_contains_anchors(&mut self, span: S) -> AnchorContainsRelation<Self::Anchor> {
        self.query_span_contains(span).anchors
    }

    /// Return the outer strict neighbors outside the span.
    #[inline]
    fn query_span_between(&mut self, span: S) -> BetweenRelation<Self, U> {
        self.query_span(span).between
    }

    /// Return strict neighbors outside normalized span bounds.
    #[inline]
    fn query_span_surrounding(
        &mut self,
        span: S,
    ) -> SurroundingAnchors<Self::CoincidentAnchors, U> {
        self.query_span(span).between.surrounding_anchors
    }
    /// Validate the span and return the requested relation.
    fn try_query_span(&mut self, span: S) -> Result<SpanQueryResult<Self, U>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let span = self.try_resolve_span(span)?;
        Ok(<Self as SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>>::query_span(self, span))
    }

    /// Validate the span and return the requested relation.
    fn try_query_span_contains(&mut self, span: S) -> Result<ContainsRelation<Self>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let span = self.try_resolve_span(span)?;
        Ok(
            <Self as SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>>::query_span_contains(
                self, span,
            ),
        )
    }

    /// Validate the span and return the requested relation.
    fn try_query_span_contains_anchors(
        &mut self,
        span: S,
    ) -> Result<AnchorContainsRelation<Self::Anchor>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let span = self.try_resolve_span(span)?;
        Ok(
            <Self as SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>>::query_span_contains_anchors(
                self, span,
            ),
        )
    }

    /// Validate the span and return the requested relation.
    fn try_query_span_between(&mut self, span: S) -> Result<BetweenRelation<Self, U>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let span = self.try_resolve_span(span)?;
        Ok(<Self as SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>>::query_span_between(self, span))
    }

    /// Validate the span and return the requested relation.
    fn try_query_span_surrounding(
        &mut self,
        span: S,
    ) -> Result<SurroundingAnchors<Self::CoincidentAnchors, U>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let span = self.try_resolve_span(span)?;
        Ok(
            <Self as SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>>::query_span_surrounding(
                self, span,
            ),
        )
    }
}

/// Contained identities and endpoint relations for a span.
#[derive(Clone, PartialEq, Eq)]
pub struct SpanQueryResult<M: AnchorModel, U: TextUnit> {
    /// Anchors contained in normalized query bounds.
    pub contains: ContainsRelation<M>,
    /// Exact and surrounding anchor relations at the normalized start.
    pub left: PositionQueryResult<M, U>,
    /// Exact and surrounding anchor relations at the normalized end.
    pub right: PositionQueryResult<M, U>,
    /// Outer strict neighbors outside the span.
    pub between: BetweenRelation<M, U>,
}

/// Exact coincident anchors and surrounding/containing relations at a position.
#[derive(Clone, PartialEq, Eq)]
pub struct PositionQueryResult<M: AnchorModel, U: TextUnit> {
    /// The exact coincident group, if any.
    pub at: Option<AtRelation<M>>,
    /// Strict surrounding groups.
    pub between: BetweenRelation<M, U>,
}

/// Strict surrounding anchor groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BetweenRelation<M: AnchorModel, U: TextUnit> {
    /// Strict neighboring groups with distances in the selected coordinate unit.
    pub surrounding_anchors: SurroundingAnchors<M::CoincidentAnchors, U>,
}

/// Strictly preceding and following groups, with distances in U.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurroundingAnchors<H: CoincidentAnchorsHandle, U: TextUnit> {
    /// Strictly preceding group, or document-start distance when absent.
    pub left: AnchorDistance<H, U>,
    /// Strictly following group, or document-end distance when absent.
    pub right: AnchorDistance<H, U>,
}

impl<H: CoincidentAnchorsHandle, U: TextUnit> From<SurroundingAnchors<H, U>>
    for (AnchorDistance<H, U>, AnchorDistance<H, U>)
{
    /// Consume the relation into its component values.
    #[inline]
    fn from(value: SurroundingAnchors<H, U>) -> Self {
        (value.left, value.right)
    }
}

/// The coincident anchor group exactly at a queried position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AtRelation<M: AnchorModel> {
    /// Opaque identity for all anchors sharing the exact boundary.
    pub anchors: M::CoincidentAnchors,
}

/// A surrounding coincident group and its nonnegative distance in U.
#[derive(Debug, PartialEq, Eq)]
pub struct AnchorDistance<H: CoincidentAnchorsHandle, U: TextUnit> {
    /// None means document start on the left, or document end on the right.
    pub anchors: Option<H>,
    /// Nonnegative separation measured in U.
    pub distance: TextSize<U>,
}

impl<H: CoincidentAnchorsHandle, U: TextUnit> Copy for AnchorDistance<H, U> {}

impl<H: CoincidentAnchorsHandle, U: TextUnit> Clone for AnchorDistance<H, U> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H: CoincidentAnchorsHandle, U: TextUnit> AnchorDistance<H, U> {
    /// Construct a typed distance to a group or document-edge fallback.
    pub const fn new(anchors: Option<H>, distance: TextSize<U>) -> Self {
        Self { anchors, distance }
    }
}

/// Owned query results for anchors contained in a span.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ContainsRelation<M: AnchorModel> {
    /// Contained anchor identities, owned by the query result.
    pub anchors: AnchorContainsRelation<M::Anchor>,
}

/// An owned collection of contained anchor identities; enumeration order is unspecified.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct AnchorContainsRelation<H: AnchorHandle>(pub Box<[H]>);

impl<H: AnchorHandle> From<Box<[H]>> for AnchorContainsRelation<H> {
    /// Transfer the supplied representation into its wrapper without changing member order.
    #[inline]
    fn from(value: Box<[H]>) -> Self {
        Self(value)
    }
}

impl<H: AnchorHandle> From<AnchorContainsRelation<H>> for Box<[H]> {
    /// Consume the wrapper and return its owned identity array.
    #[inline]
    fn from(value: AnchorContainsRelation<H>) -> Self {
        value.0
    }
}

impl<H: AnchorHandle> From<AnchorContainsRelation<H>> for HashSet<H> {
    /// Consume the query result into a set of unique identities.
    #[inline]
    fn from(value: AnchorContainsRelation<H>) -> Self {
        value.0.into_iter().collect()
    }
}
