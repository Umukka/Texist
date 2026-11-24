//! Capabilities and query relations for models with anchors and owned pairs.
//!
//! Anchor identity is separate from position. Affinity controls insertion stickiness
//! and deletion-edge inclusion independently for each anchor. Coincident group
//! handles identify anchors on one boundary, rather than arbitrary collections.

use super::{
    AbsolutePosition, BoundsSpan, StructuralEdit, StructuralEditBatch, TextOffset, TextPosition,
    TextSize, TextSpan, TextUnit,
};
use crate::model::{
    AnchorCreationError, BatchAnchorCreationError, BatchStructuralOffsetEditError,
    DestroyAnchorError, InvalidHandle, PositionError, StructuralOffsetEditError, TextPositionBatch,
    TextSpanBatch,
};
use std::{cmp, collections::HashSet, hash::Hash};

/// Associated identity types used by an anchor-capable model.
pub trait AnchorModel: Sized {
    /// The model's anchor identity type, including document-edge sentinels.
    type Anchor: AnchorHandle;
    /// The model's identity for a pair owning two endpoint anchors.
    type Pair: PairHandle;
    /// The models for anchors sharing a boundary.
    type CoincidentAnchors: CoincidentAnchorsHandle;
}

/// An opaque identity for a group sharing one text boundary.
///
/// It does not represent arbitrary anchors. Group validity and membership lifetime
/// are controlled by the model.
pub trait CoincidentAnchorsHandle: Copy + Eq + Hash {}

/// Inspect coincident-group membership and pair ownership without copying anchors.
pub trait CoincidentAnchorAccess: AnchorModel {
    /// Return the current reverse-group identity for a live stored anchor.
    fn try_coincident_anchors_of(
        &self,
        anchor: Self::Anchor,
    ) -> Result<Self::CoincidentAnchors, InvalidHandle>;

    #[inline(always)]
    fn coincident_anchors_of(&self, anchor: Self::Anchor) -> Self::CoincidentAnchors {
        self.try_coincident_anchors_of(anchor)
            .expect("coincident anchors of failed")
    }

    /// Enumerates the group's current members. Enumeration order is unspecified.
    fn try_coincident_anchors(
        &self,
        group: Self::CoincidentAnchors,
    ) -> Result<impl ExactSizeIterator<Item = Self::Anchor> + '_, InvalidHandle>;

    #[inline(always)]
    fn coincident_anchors(
        &self,
        group: Self::CoincidentAnchors,
    ) -> impl ExactSizeIterator<Item = Self::Anchor> + '_ {
        self.try_coincident_anchors(group)
            .expect("invalid coincident group")
    }

    /// Return the pair owning this endpoint, or None for an independently owned anchor.
    fn try_anchor_pair(&self, anchor: Self::Anchor) -> Result<Option<Self::Pair>, InvalidHandle>;

    #[inline(always)]
    fn anchor_pair(&self, anchor: Self::Anchor) -> Option<Self::Pair> {
        self.try_anchor_pair(anchor).expect("anchor pair failed")
    }
}

/// Create an independently owned anchor from a position representation.
///
/// The input may carry a unit or be unit-independent, such as another anchor.
pub trait CreateAnchor<P: TextPosition>: AnchorModel {
    /// Create an independently owned anchor at pos with the supplied affinity.
    ///
    /// Inputs may be unit-bound coordinates or unit-independent identities. Cloning
    /// an identity must not require unit conversion merely to retain its boundary.
    fn try_create_anchor(
        &mut self,
        pos: P,
        affinity: AnchorAffinity,
    ) -> Result<Self::Anchor, AnchorCreationError>;

    #[inline(always)]
    fn create_anchor(&mut self, pos: P, affinity: AnchorAffinity) -> Self::Anchor {
        self.try_create_anchor(pos, affinity)
            .expect("create anchor failed")
    }
}

/// Create one anchor per batch member, preserving input order in the output.
pub trait BatchCreateAnchors<B: TextPositionBatch>: CreateAnchor<B::Member> {
    /// Write one newly owned anchor per input into out, preserving input order.
    ///
    /// A short output buffer is rejected before writing. If creation fails during the
    /// default per-member loop, earlier members remain owned by the caller in the output.
    #[inline]
    fn try_batch_create_anchors(
        &mut self,
        batch: &B,
        out: &mut [Self::Anchor],
        affinity: AnchorAffinity,
    ) -> Result<(), BatchAnchorCreationError> {
        let count = batch.len() as usize;
        let out = out
            .get_mut(..count)
            .ok_or(BatchAnchorCreationError::OutputTooShort)?;
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .try_create_anchor(batch.get(i as u32), affinity)
                .map_err(|error| BatchAnchorCreationError::Create {
                    completed: i as u32,
                    error,
                })?;
        }
        Ok(())
    }

    /// Create a batch, panicking on failure.
    #[inline(always)]
    fn batch_create_anchors(
        &mut self,
        batch: &B,
        out: &mut [Self::Anchor],
        affinity: AnchorAffinity,
    ) {
        self.try_batch_create_anchors(batch, out, affinity)
            .expect("batch creation failed");
    }
}

/// Destroy an independently owned anchor and release its structural reference.
pub trait DestroyAnchor: AnchorModel {
    /// Release an independently owned anchor; pair endpoints must instead be destroyed through their pair.
    fn try_destroy_anchor(&mut self, anchor: Self::Anchor) -> Result<(), DestroyAnchorError>;

    #[inline(always)]
    fn destroy_anchor(&mut self, anchor: Self::Anchor) -> () {
        self.try_destroy_anchor(anchor)
            .expect("destroy anchor failed")
    }
}

/// Create a span identity owning two anchors with endpoint affinities.
pub trait CreatePair<S: TextSpan>: AnchorModel {
    /// Create two owned endpoint anchors with the selected pair-affinity policy.
    fn try_create_pair(
        &mut self,
        span: S,
        affinity: PairAffinity,
    ) -> Result<Self::Pair, AnchorCreationError>;

    #[inline(always)]
    fn create_pair(&mut self, span: S, affinity: PairAffinity) -> Self::Pair {
        self.try_create_pair(span, affinity)
            .expect("create pair failed")
    }
}

/// Create one owned pair per batch span, preserving input order.
pub trait BatchCreatePairs<B: TextSpanBatch>: CreatePair<B::Member> {
    /// A short output buffer is rejected before writing. If creation fails during the
    /// default per-member loop, earlier members remain owned by the caller in the output.
    #[inline]
    fn try_batch_create_pairs(
        &mut self,
        batch: &B,
        out: &mut [Self::Pair],
        affinity: PairAffinity,
    ) -> Result<(), BatchAnchorCreationError> {
        let count = batch.len() as usize;
        let out = out
            .get_mut(..count)
            .ok_or(BatchAnchorCreationError::OutputTooShort)?;
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .try_create_pair(batch.get(i as u32), affinity)
                .map_err(|error| BatchAnchorCreationError::Create {
                    completed: i as u32,
                    error,
                })?;
        }
        Ok(())
    }

    /// Create a batch, panicking on failure.
    #[inline(always)]
    fn batch_create_pairs(&mut self, batch: &B, out: &mut [Self::Pair], affinity: PairAffinity) {
        self.try_batch_create_pairs(batch, out, affinity)
            .expect("batch creation failed");
    }
}

/// Destroy a pair together with both owned endpoint anchors.
pub trait DestroyPair: AnchorModel {
    /// Remove a live pair and release both owned endpoint anchors.
    fn try_destroy_pair(&mut self, pair: Self::Pair) -> Result<(), InvalidHandle>;

    #[inline(always)]
    fn destroy_pair(&mut self, pair: Self::Pair) -> () {
        self.try_destroy_pair(pair).expect("destroy pair failed")
    }
}

/// Borrow the endpoint identities owned by a pair.
pub trait PairAnchors: AnchorModel {
    /// Return the endpoint identities owned by a live pair without transferring ownership.
    fn try_pair_anchors(&self, pair: Self::Pair)
    -> Result<BoundsSpan<Self::Anchor>, InvalidHandle>;

    #[inline(always)]
    fn pair_anchors(&self, pair: Self::Pair) -> BoundsSpan<Self::Anchor> {
        self.try_pair_anchors(pair).expect("pair anchors failed")
    }
}

/// Query exact groups, strict neighbors, and containing pairs around a position.
pub trait PositionQuery<P: TextPosition, U: TextUnit>: AnchorModel {
    /// Return exact and surrounding relations for a position in the selected query unit.
    fn query_position(&mut self, pos: P) -> PositionQueryResult<Self, U>;

    /// Return strict neighbors and the pairs containing this position.
    #[inline]
    fn query_position_between(&mut self, pos: P) -> BetweenRelation<Self, U> {
        self.query_position(pos).between
    }

    /// Return strict neighboring groups with distances in U, without requiring pair results.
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

/// Query endpoint relations, contained identities, and enclosing pairs for a span.
pub trait SpanQuery<S: TextSpan, U: TextUnit>: AnchorModel {
    /// Queries normalized bounds. Contained anchors use [start, end); contained
    /// pairs fit wholly inside, with empty pairs included only at positions in
    /// that interval. Empty query spans contain no anchors or pairs and use
    /// position containment when finding enclosing pairs.
    fn query_span(&mut self, span: S) -> SpanQueryResult<Self, U>;

    /// Collect anchors and pairs contained by the normalized span.
    #[inline]
    fn query_span_contains(&mut self, span: S) -> ContainsRelation<Self> {
        self.query_span(span).contains
    }

    /// Collect anchors in the normalized half-open span without requiring pair results.
    #[inline]
    fn query_span_contains_anchors(&mut self, span: S) -> AnchorContainsRelation<Self::Anchor> {
        self.query_span_contains(span).anchors
    }

    /// Collect wholly contained pairs; empty query spans contain no pairs.
    #[inline]
    fn query_span_contains_pairs(&mut self, span: S) -> PairContainsRelation<Self::Pair> {
        self.query_span_contains(span).pairs
    }

    /// Return the outer strict neighbors and pairs enclosing the complete span.
    #[inline]
    fn query_span_between(&mut self, span: S) -> BetweenRelation<Self, U> {
        self.query_span(span).between
    }

    /// Return strict neighbors outside normalized span bounds without scanning pair ownership.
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
    fn try_query_span_contains_pairs(
        &mut self,
        span: S,
    ) -> Result<PairContainsRelation<Self::Pair>, PositionError>
    where
        Self: SpanResolution<S, U> + SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>,
    {
        let span = self.try_resolve_span(span)?;
        Ok(
            <Self as SpanQuery<BoundsSpan<AbsolutePosition<U>>, U>>::query_span_contains_pairs(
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

/// Resolve a position representation to an absolute coordinate in U.
pub trait PositionResolution<P: TextPosition, U: TextUnit> {
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(&self, pos: P) -> Result<AbsolutePosition<U>, PositionError>;

    #[inline(always)]
    fn resolve_position(&self, pos: P) -> AbsolutePosition<U> {
        self.try_resolve_position(pos)
            .expect("resolve position failed")
    }

    /// Resolve two positions in caller order.
    fn try_resolve_position_pair(
        &self,
        first: P,
        second: P,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let same = first == second;
        let start = self.try_resolve_position(first)?;
        let end = if same {
            start
        } else {
            self.try_resolve_position(second)?
        };
        Ok(BoundsSpan::new(start, end))
    }

    /// Resolve two positions in caller order, sharing a lookup when supported.
    #[inline]
    fn resolve_position_pair(&self, first: P, second: P) -> BoundsSpan<AbsolutePosition<U>> {
        BoundsSpan::new(self.resolve_position(first), self.resolve_position(second))
    }
}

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

/// Resolve span endpoints and lengths in a chosen coordinate unit.
pub trait SpanResolution<S: TextSpan, U: TextUnit>: AnchorModel {
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(&self, span: S) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError>;

    #[inline(always)]
    fn resolve_span(&self, span: S) -> BoundsSpan<AbsolutePosition<U>> {
        self.try_resolve_span(span).expect("resolve span failed")
    }

    /// Return the length of a span whose endpoints can be resolved in the document.
    fn try_resolve_span_size(&self, span: S) -> Result<TextSize<U>, PositionError> {
        Ok(self.try_resolve_span(span)?.size())
    }

    /// Return the unsigned span length in U. Offset-based forms can compute it without resolving their base.
    #[inline(always)]
    fn resolve_span_size(&self, span: S) -> TextSize<U> {
        self.resolve_span(span).size()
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

/// Replace a signed selection using length-only structural metadata.
///
/// This capability does not supply replacement text or line-break metadata.
pub trait StructuralEditModel<P: TextPosition, U: TextUnit>: AnchorModel {
    /// Replace the range from the position to the displaced position.
    fn try_apply_edit(
        &mut self,
        pos: P,
        selection_offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) -> Result<(), StructuralOffsetEditError>;

    /// Resolve the batch against the original document and replace each selection.
    fn try_batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        selection_offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) -> Result<(), BatchStructuralOffsetEditError>;

    /// Insert a length-only span at `at`.
    #[inline(always)]
    fn try_insert(
        &mut self,
        at: P,
        new_size: TextSize<U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_structural_edit(StructuralEdit::insert(at, new_size))
    }

    /// Delete the selection from `base` to `base + offset`.
    #[inline(always)]
    fn try_delete(
        &mut self,
        base: P,
        offset: TextOffset<U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_structural_edit(StructuralEdit::delete(base, offset))
    }

    /// Replace the selection with a length-only span.
    #[inline(always)]
    fn try_replace(
        &mut self,
        base: P,
        offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_structural_edit(StructuralEdit::replace(base, offset, new_size))
    }

    /// Apply a snapshot batch whose resolved selections are already ordered and disjoint.
    /// Implementations may skip sorting and overlap validation.
    ///
    /// Invalid positions, bounds, size overflow, and model storage limits are still
    /// reported where the implementation can check them without sorting the batch.
    ///
    /// # Safety
    /// In original-document coordinates, the normalized selection ranges produced by
    /// `positions` and `selection_offset` must be in nondecreasing order and must not
    /// overlap. Repeated zero-width selections at the same position are allowed.
    /// Violating this requirement may corrupt the model's structural invariants.
    #[inline(always)]
    unsafe fn try_apply_structural_batch_unchecked<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, U>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        self.try_batch_apply_edit(edit.positions, edit.offset, edit.new_size)
    }

    /// Apply content-free edit data to this anchor model.
    #[inline(always)]
    fn try_apply_structural_edit(
        &mut self,
        edit: StructuralEdit<P, U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_edit(edit.base, edit.offset, edit.new_size)
    }

    /// Apply a content-free snapshot batch to this anchor model.
    #[inline(always)]
    fn try_apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, U>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        self.try_batch_apply_edit(edit.positions, edit.offset, edit.new_size)
    }

    #[inline(always)]
    fn apply_edit(&mut self, pos: P, selection_offset: TextOffset<U>, new_size: TextSize<U>) {
        self.try_apply_edit(pos, selection_offset, new_size)
            .expect("structural edit failed");
    }

    /// Insert a length-only span, panicking if the structural edit fails.
    #[inline(always)]
    fn insert(&mut self, at: P, new_size: TextSize<U>) {
        self.try_insert(at, new_size)
            .expect("structural insertion failed");
    }

    /// Delete a length-only span, panicking if the structural edit fails.
    #[inline(always)]
    fn delete(&mut self, base: P, offset: TextOffset<U>) {
        self.try_delete(base, offset)
            .expect("structural deletion failed");
    }

    /// Replace a length-only span, panicking if the structural edit fails.
    #[inline(always)]
    fn replace(&mut self, base: P, offset: TextOffset<U>, new_size: TextSize<U>) {
        self.try_replace(base, offset, new_size)
            .expect("structural replacement failed");
    }

    #[inline(always)]
    fn batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        selection_offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) {
        self.try_batch_apply_edit(positions, selection_offset, new_size)
            .expect("structural edit batch failed");
    }

    /// Apply content-free edit data, panicking if it fails.
    #[inline(always)]
    fn apply_structural_edit(&mut self, edit: StructuralEdit<P, U>) {
        self.try_apply_structural_edit(edit)
            .expect("structural edit failed");
    }

    /// Apply a content-free snapshot batch, panicking if it fails.
    #[inline(always)]
    fn apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, U>,
    ) {
        self.try_apply_structural_batch(edit)
            .expect("structural edit batch failed");
    }
}

/// A checked length-only replacement failed without changing anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralEditError {
    /// A coordinate is outside the document.
    OutOfBounds,
    /// The resulting document size cannot be represented.
    SizeOverflow,
    /// The anchor model cannot store the resulting state.
    StorageLimit,
}

impl std::fmt::Display for StructuralEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::SizeOverflow => "document size overflow",
            Self::StorageLimit => "anchor edit reached a model storage limit",
        })
    }
}

impl std::error::Error for StructuralEditError {}

/// A checked batch of length-only edits failed without changing anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchStructuralEditError {
    /// A replacement failed validation or hit a model limit.
    Edit(StructuralEditError),
    /// The original document spans overlap.
    OverlappingEdits,
}

impl std::fmt::Display for BatchStructuralEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Edit(error) => error.fmt(f),
            Self::OverlappingEdits => f.write_str("batch selections overlap"),
        }
    }
}

impl std::error::Error for BatchStructuralEditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Edit(error) => Some(error),
            Self::OverlappingEdits => None,
        }
    }
}

/// Checked length-only edits on absolute coordinates.
///
/// A deletion destroys anchors in the interior, After anchors at its start,
/// and Before anchors at its end. Destroying either endpoint destroys the
/// owning pair. On insertion, Before anchors stay before the inserted
/// length and After anchors move after it.
///
/// These operations accept absolute coordinates. Errors describe invalid
/// bounds, size overflow, or a storage limit. A batch can also
/// reject overlapping spans.
///
/// A rejected edit leaves the model unchanged. This lets a rope validate its
/// text edit, apply the anchor edit, and then commit the planned text change.
pub trait StructuralSpanEdit<U: TextUnit>: AnchorModel {
    /// Replace normalized bounds with the supplied length.
    fn try_replace_span(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        inserted: TextSize<U>,
    ) -> Result<(), StructuralEditError>;

    /// Replace disjoint spans in the original coordinate space. Touching
    /// spans and repeated insertions are allowed.
    fn try_batch_replace_spans(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        inserted: TextSize<U>,
    ) -> Result<(), BatchStructuralEditError>;

    /// Replace explicit bounds, panicking if the structural edit fails.
    #[inline(always)]
    fn replace_span(&mut self, span: BoundsSpan<AbsolutePosition<U>>, inserted: TextSize<U>) {
        self.try_replace_span(span, inserted)
            .expect("structural replacement failed");
    }

    /// Replace explicit bounds in snapshot coordinates, panicking on failure.
    #[inline(always)]
    fn batch_replace_spans(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        inserted: TextSize<U>,
    ) {
        self.try_batch_replace_spans(spans, inserted)
            .expect("structural replacement batch failed");
    }
}

/// An anchor identity supporting reserved document-start and document-end sentinels.
pub trait AnchorHandle: TextPosition + Hash {
    /// Reserved identity resolving to document start without a stored anchor entry.
    const START_SENTINEL: Self;
    /// Reserved identity resolving to document end without a stored anchor entry.
    const END_SENTINEL: Self;
}

/// An opaque identity for an owned pair of endpoint anchors.
pub trait PairHandle: TextSpan + Hash {}

/// Independent stickiness and deletion-edge inclusion for one anchor.
///
/// At an insertion Before stays before the text and After moves after it. For
/// deletion, After at the start and Before at the end are included in destruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorAffinity {
    /// Stay before insertion; exclude this endpoint at deletion start and include it at deletion end.
    Before,
    /// Move after insertion; include this endpoint at deletion start and exclude it at deletion end.
    After,
}

/// A convenience policy selecting affinities for the two owned endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairAffinity {
    /// Use After at the start and Before at the end; each endpoint retains independent stickiness.
    Inner,
    /// Use Before at the start and After at the end; each endpoint retains independent stickiness.
    Outer,
}

impl PairAffinity {
    /// Return the endpoint affinities: Inner is (After, Before), Outer is (Before, After).
    #[inline]
    pub const fn anchors(self) -> (AnchorAffinity, AnchorAffinity) {
        match self {
            PairAffinity::Inner => (AnchorAffinity::After, AnchorAffinity::Before),
            PairAffinity::Outer => (AnchorAffinity::Before, AnchorAffinity::After),
        }
    }
}

/// Contained identities, endpoint relations, and enclosing pairs for a span.
#[derive(Clone, PartialEq, Eq)]
pub struct SpanQueryResult<M: AnchorModel, U: TextUnit> {
    /// Anchors and pairs contained in normalized query bounds.
    pub contains: ContainsRelation<M>,
    /// Exact, surrounding, and pair-containment relations at the normalized start.
    pub left: PositionQueryResult<M, U>,
    /// Exact, surrounding, and pair-containment relations at the normalized end.
    pub right: PositionQueryResult<M, U>,
    /// Outer strict neighbors and pairs enclosing the complete span.
    pub between: BetweenRelation<M, U>,
}

/// Exact coincident anchors and surrounding/containing relations at a position.
#[derive(Clone, PartialEq, Eq)]
pub struct PositionQueryResult<M: AnchorModel, U: TextUnit> {
    /// The exact coincident group, if any.
    pub at: Option<AtRelation<M>>,
    /// Strict surrounding groups and pairs containing the query position.
    pub between: BetweenRelation<M, U>,
}

/// Strict surrounding anchor groups together with containing pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BetweenRelation<M: AnchorModel, U: TextUnit> {
    /// Strict neighboring groups with distances in the selected coordinate unit.
    pub surrounding_anchors: SurroundingAnchors<M::CoincidentAnchors, U>,
    /// All pairs containing the query position (or span), in unspecified order.
    /// Position containment is half-open; empty pairs contain no positions.
    pub pairs: Box<[M::Pair]>,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchorDistance<H: CoincidentAnchorsHandle, U: TextUnit> {
    /// None means document start on the left, or document end on the right.
    pub anchors: Option<H>,
    /// Nonnegative separation measured in U.
    pub distance: TextSize<U>,
}

impl<H: CoincidentAnchorsHandle, U: TextUnit> AnchorDistance<H, U> {
    /// Construct a typed distance to a group or document-edge fallback.
    pub const fn new(anchors: Option<H>, distance: TextSize<U>) -> Self {
        Self { anchors, distance }
    }
}

/// Owned query results for anchors and pairs contained in a span.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ContainsRelation<M: AnchorModel> {
    /// Contained anchor identities, owned by the query result.
    pub anchors: AnchorContainsRelation<M::Anchor>,
    /// Wholly contained pair identities, owned by the query result.
    pub pairs: PairContainsRelation<M::Pair>,
}

impl<M: AnchorModel> From<ContainsRelation<M>>
    for (
        AnchorContainsRelation<M::Anchor>,
        PairContainsRelation<M::Pair>,
    )
{
    /// Consume the relation into its component values.
    #[inline]
    fn from(value: ContainsRelation<M>) -> Self {
        (value.anchors, value.pairs)
    }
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

/// An owned collection of contained pair identities; enumeration order is unspecified.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct PairContainsRelation<H: PairHandle>(pub Box<[H]>);

impl<H: PairHandle> From<Box<[H]>> for PairContainsRelation<H> {
    /// Transfer the supplied representation into its wrapper without changing member order.
    #[inline]
    fn from(value: Box<[H]>) -> Self {
        Self(value)
    }
}

impl<H: PairHandle> From<PairContainsRelation<H>> for Box<[H]> {
    /// Consume the wrapper and return its owned identity array.
    #[inline]
    fn from(value: PairContainsRelation<H>) -> Self {
        value.0
    }
}

impl<H: PairHandle> From<PairContainsRelation<H>> for HashSet<H> {
    /// Consume the query result into a set of unique identities.
    #[inline]
    fn from(value: PairContainsRelation<H>) -> Self {
        value.0.into_iter().collect()
    }
}
