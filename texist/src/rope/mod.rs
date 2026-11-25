//! UTF-8 ropes and their shared text measurements.

mod anchored_sumtree_rope;
mod bst;
mod sumtree_rope;
mod sumtree_storage;
mod text;

pub use anchored_sumtree_rope::{
    Anchor as SumTreeAnchor, AnchoredSumTreeRope, AnchoredSumTreeRope1D, AnchoredSumTreeRope2D,
    CoincidentAnchors as SumTreeCoincidentAnchors,
    MAX_LEAF_BYTES as ANCHORED_SUMTREE_MAX_LEAF_BYTES, Pair as SumTreeAnchorPair,
};
pub use bst::{
    RopeBst1D, RopeBst2D,
    segment::{RopeSegment1D, RopeSegment2D, RopeSegmentSummary1D, RopeSegmentSummary2D},
};
pub use sumtree_rope::{
    MAX_LEAF_WEIGHT as SUMTREE_MAX_LEAF_BYTES, MIN_LEAF_WEIGHT as SUMTREE_MIN_LEAF_BYTES,
    SumTreeRope, SumTreeRope1D, SumTreeRope2D,
};
pub use sumtree_storage::{ChunkCounts, ChunkDelta, RopeRows, SumTreeSegment};
pub use text::TextMetadata;

fn replace_error(error: crate::bst::EditError) -> crate::model::ReplaceTextError {
    use crate::{bst::EditError, model::ReplaceTextError};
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

fn batch_edit_error(error: crate::bst::EditError) -> crate::model::BatchTextEditError {
    use crate::{bst::EditError, model::BatchTextEditError};
    match error {
        EditError::OverlappingEdits => BatchTextEditError::OverlappingEdits,
        error => BatchTextEditError::Edit(replace_error(error)),
    }
}
