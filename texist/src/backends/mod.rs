//! Concrete rope and anchor implementations of the shared model capabilities.

mod error;
mod fenwick;
mod relocate;
mod sumtree;
mod text;

pub use error::BackendEditError;
pub use fenwick::anchor::{
    Anchor as AnchorFenwickAnchor, AnchorFenwick, AnchorFenwick1D, AnchorFenwick2D,
    AnchorFenwickChunk, AnchorFenwickChunk1D, AnchorFenwickChunk2D, AnchoredFixedSumTree,
    CoincidentAnchors as AnchorFenwickCoincidentAnchors, EditError as AnchorFenwickEditError,
    FixedSumTreeAnchor1D, FixedSumTreeAnchor2D, Pair as AnchorFenwickAnchorPair,
};
pub use fenwick::anchor::{
    Anchor as FixedSumTreeAnchor, CoincidentAnchors as FixedSumTreeCoincidentAnchors,
    Pair as FixedSumTreeAnchorPair,
};
pub use fenwick::payloads::FenwickPayload;
pub use fenwick::rope::{
    AnchoredFixedSumTreeRope, AnchoredFixedSumTreeRope1D, AnchoredFixedSumTreeRope2D,
    AnchoredRopeFenwick, AnchoredRopeFenwick1D, AnchoredRopeFenwick2D, FixedSumTreeRope,
    FixedSumTreeRope1D, FixedSumTreeRope2D, RopeFenwick, RopeFenwick1D, RopeFenwick2D,
    RopeFenwickChunk, SlotRopeCursor,
};
pub use fenwick::slots::SlotSummary as FixedSumTreeChunkSummary;
pub use sumtree::anchor::{
    AdaptiveSumTreeAnchor1D, Anchor as SumTreeAnchor, AnchoredAdaptiveSumTree,
    AnchoredAdaptiveSumTreeRope, AnchoredAdaptiveSumTreeRope1D, AnchoredAdaptiveSumTreeRope2D,
    CoincidentAnchors as SumTreeCoincidentAnchors,
    MAX_LEAF_BYTES as ANCHORED_SUMTREE_MAX_LEAF_BYTES, Pair as SumTreeAnchorPair,
    SumTreeAnchorSegment,
};
pub use sumtree::bst::anchor::{
    Anchor as BstAnchor, AnchorBst, CoincidentAnchors as BstCoincidentAnchors,
    Pair as BstAnchorPair,
    structural::{
        StructuralAnchorBst1D, StructuralAnchorBst2D, StructuralSegment1D, StructuralSegment2D,
        StructuralSegmentSummary1D, StructuralSegmentSummary2D,
    },
};
pub use sumtree::bst::rope::{
    BstRopeMutationCursor, RopeBst1D, RopeBst2D,
    segment::{RopeSegment1D, RopeSegment2D, RopeSegmentSummary1D, RopeSegmentSummary2D},
};
pub use sumtree::rope::{
    AdaptiveRopeMutationCursor, AdaptiveSumTreeRope, AdaptiveSumTreeRope1D, AdaptiveSumTreeRope2D,
    MAX_LEAF_WEIGHT as SUMTREE_MAX_LEAF_BYTES, MIN_LEAF_WEIGHT as SUMTREE_MIN_LEAF_BYTES,
};
pub use sumtree::storage::SumTreeSegment;
pub use text::{ChunkCounts, ChunkDelta, RopeRows, TextMetadata};

fn replace_error(error: BackendEditError) -> crate::model::ReplaceTextError {
    use crate::model::ReplaceTextError;
    use BackendEditError as EditError;
    match error {
        EditError::OutOfBounds => ReplaceTextError::OutOfBounds,
        EditError::InvalidSplit => ReplaceTextError::InvalidSplit,
        EditError::SizeOverflow => ReplaceTextError::SizeOverflow,
        EditError::ReferenceOverflow | EditError::NodeIndexOverflow => {
            ReplaceTextError::StorageLimit
        }
        _ => unreachable!("unexpected error from an absolute text edit: {error}"),
    }
}

fn batch_edit_error(error: BackendEditError) -> crate::model::BatchTextEditError {
    use crate::model::BatchTextEditError;
    use BackendEditError as EditError;
    match error {
        EditError::OverlappingEdits => BatchTextEditError::OverlappingEdits,
        error => BatchTextEditError::Edit(replace_error(error)),
    }
}
