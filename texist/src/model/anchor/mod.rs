//! Capabilities and query relations for models with anchors and owned pairs.
//!
//! Anchor identity is separate from position. Affinity controls insertion stickiness
//! and deletion-edge inclusion independently for each anchor. Coincident group
//! handles identify anchors on one boundary, rather than arbitrary collections.

mod operations;
mod query;
mod structural;

pub use super::{PositionResolution, SpanResolution};
pub use operations::{PositionOperations, SpanOperations};
pub use query::{
    AnchorContainsRelation, AnchorDistance, AtRelation, BetweenRelation, ContainsRelation,
    PairContainsRelation, PositionQuery, PositionQueryResult, SpanQuery, SpanQueryResult,
    SurroundingAnchors,
};
pub use structural::{
    BatchStructuralEditError, StructuralEditError, StructuralEditModel, StructuralSpanEdit,
};

use super::{
    AnchorCreationError, BatchAnchorCreationError, BoundsSpan, DestroyAnchorError, InvalidHandle,
    TextPosition, TextPositionBatch, TextSpan, TextSpanBatch,
};
use std::hash::Hash;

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

/// What happens to an anchor when a deletion covers it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorDeleteBehaviour {
    /// Destroy the handle and its owning pair, if any.
    #[default]
    Destroy,
    /// Keep the handle at the deletion seam. Affinity determines which
    /// side of any replacement text it follows.
    Collapse,
}

/// Create an independently owned anchor from a position representation.
///
/// The input may carry a unit or be unit-independent, such as another anchor.
pub trait CreateAnchor<P: TextPosition>: AnchorModel {
    /// Create an independently owned anchor with the supplied affinity and deletion behaviour.
    ///
    /// Inputs may be unit-bound coordinates or unit-independent identities. Cloning
    /// an identity must not require unit conversion merely to retain its boundary.
    fn try_create_anchor(
        &mut self,
        pos: P,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Self::Anchor, AnchorCreationError>;

    #[inline(always)]
    fn create_anchor(
        &mut self,
        pos: P,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Self::Anchor {
        self.try_create_anchor(pos, affinity, delete_behaviour)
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
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<(), BatchAnchorCreationError> {
        let count = batch.len() as usize;
        let out = out
            .get_mut(..count)
            .ok_or(BatchAnchorCreationError::OutputTooShort)?;
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .try_create_anchor(batch.get(i as u32), affinity, delete_behaviour)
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
        delete_behaviour: AnchorDeleteBehaviour,
    ) {
        self.try_batch_create_anchors(batch, out, affinity, delete_behaviour)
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
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Self::Pair, AnchorCreationError>;

    #[inline(always)]
    fn create_pair(
        &mut self,
        span: S,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Self::Pair {
        self.try_create_pair(span, affinity, delete_behaviour)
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
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<(), BatchAnchorCreationError> {
        let count = batch.len() as usize;
        let out = out
            .get_mut(..count)
            .ok_or(BatchAnchorCreationError::OutputTooShort)?;
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .try_create_pair(batch.get(i as u32), affinity, delete_behaviour)
                .map_err(|error| BatchAnchorCreationError::Create {
                    completed: i as u32,
                    error,
                })?;
        }
        Ok(())
    }

    /// Create a batch, panicking on failure.
    #[inline(always)]
    fn batch_create_pairs(
        &mut self,
        batch: &B,
        out: &mut [Self::Pair],
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) {
        self.try_batch_create_pairs(batch, out, affinity, delete_behaviour)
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
/// At an insertion Before stays before the text and After moves after it. A
/// deletion covers After at its start and Before at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorAffinity {
    /// Stay before inserted text. Deletions cover this anchor at their end.
    Before,
    /// Move after inserted text. Deletions cover this anchor at their start.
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
