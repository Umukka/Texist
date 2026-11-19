//! Rope model entry points. BST-specific storage and implementations live in bst.

pub mod anchored_sumtree;
pub mod bst;
pub mod sumtree_rope;

pub use bst::{
    RopeBst1D, RopeBst2D, RopeSegment1D, RopeSegment2D, RopeSegmentSummary1D, RopeSegmentSummary2D,
    TextMetadata,
};

pub use anchored_sumtree::{AnchoredSumTree, ChunkedAplSumTreeRope};
pub use sumtree_rope::SumTreeRope;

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
