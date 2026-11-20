//! UTF-8 ropes and their shared text measurements.

pub mod bst;
pub mod leaf_apl;
pub mod sumtree_rope;
pub mod text;

mod sumtree_storage;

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
