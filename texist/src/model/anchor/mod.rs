//! Capabilities and query relations for models with anchors.
//!
//! Anchor identity is separate from position. Affinity controls insertion stickiness
//! and deletion-edge inclusion independently for each anchor. Coincident group
//! handles identify anchors on one boundary, rather than arbitrary collections.

mod operations;
mod query;
mod structural;

pub use super::{MoveAnchorByError, MoveAnchorToError, PositionResolution, SpanResolution};
pub use operations::{PositionOperations, SpanOperations};
pub use query::{
    AnchorContainsRelation, AnchorDistance, AtRelation, BetweenRelation, ContainsRelation,
    PositionQuery, PositionQueryResult, SpanQuery, SpanQueryResult, SurroundingAnchors,
};
pub use structural::{
    BatchStructuralEditError, StructuralEditError, StructuralEditModel, StructuralSpanEdit,
};

use super::{
    AnchorCreationError, BatchAnchorCreationError, DestroyAnchorError, InvalidHandle, TextOffset,
    TextPosition, TextPositionBatch, unit::TextUnit,
};
use std::hash::Hash;

/// Associated identity types used by an anchor-capable model.
pub trait AnchorModel: Sized {
    /// The model's anchor identity type, including document-edge sentinels.
    type Anchor: AnchorHandle;
    /// The models for anchors sharing a boundary.
    type CoincidentAnchors: CoincidentAnchorsHandle;
}

/// An opaque identity for a group sharing one text boundary.
///
/// It does not represent arbitrary anchors. Group validity and membership lifetime
/// are controlled by the model.
pub trait CoincidentAnchorsHandle: Copy + Eq + Hash {}

/// Inspect coincident-group membership without copying anchors.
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
}

/// What happens to an anchor when a deletion covers it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorDeleteBehaviour {
    /// Destroy the covered anchor.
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
    /// Release a live anchor.
    fn try_destroy_anchor(&mut self, anchor: Self::Anchor) -> Result<(), DestroyAnchorError>;

    #[inline(always)]
    fn destroy_anchor(&mut self, anchor: Self::Anchor) -> () {
        self.try_destroy_anchor(anchor)
            .expect("destroy anchor failed")
    }
}

/// Reposition an existing anchor without changing its identity or creation policies.
pub trait MoveAnchorTo<P: TextPosition>: AnchorModel {
    /// Move a live stored anchor to a target position.
    ///
    /// Returns an error for an invalid or sentinel source handle, or a target
    /// that cannot be resolved to a valid boundary. Errors leave the anchor unchanged.
    fn try_move_anchor_to(
        &mut self,
        anchor: Self::Anchor,
        target: P,
    ) -> Result<(), MoveAnchorToError>;

    /// Move an anchor to a target position, panicking on error.
    fn move_anchor_to(&mut self, anchor: Self::Anchor, target: P) {
        self.try_move_anchor_to(anchor, target)
            .expect("move anchor to failed");
    }
}

/// Reposition an existing anchor by a signed offset without changing its identity or creation policies.
pub trait MoveAnchorBy<U: TextUnit>: AnchorModel {
    /// Move a live stored anchor by a signed offset, clamping to document edges.
    ///
    /// Returns an error for an invalid or sentinel source handle or an invalid
    /// split in the requested unit. Errors leave the anchor unchanged.
    fn try_move_anchor_by(
        &mut self,
        anchor: Self::Anchor,
        offset: TextOffset<U>,
    ) -> Result<(), MoveAnchorByError>;

    /// Move an anchor by a signed offset, clamping to document edges and panicking on error.
    fn move_anchor_by(&mut self, anchor: Self::Anchor, offset: TextOffset<U>) {
        self.try_move_anchor_by(anchor, offset)
            .expect("move anchor by failed");
    }
}

/// An anchor identity supporting reserved document-start and document-end sentinels.
pub trait AnchorHandle: TextPosition + Hash {
    /// Reserved identity resolving to document start without a stored anchor entry.
    const START_SENTINEL: Self;
    /// Reserved identity resolving to document end without a stored anchor entry.
    const END_SENTINEL: Self;
}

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
