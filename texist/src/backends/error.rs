use crate::{
    model::{
        AnchorCreationError, BatchStructuralOffsetEditError, DestroyAnchorError, PositionError,
        StructuralOffsetEditError,
    },
    sumtree::bst::EditError as BstEditError,
};

/// A rejected boundary or text operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendEditError {
    /// A supplied coordinate falls outside the document.
    OutOfBounds,
    /// A coordinate does not identify a valid split in the text storage.
    InvalidSplit,
    /// A boundary, anchor, or pair slot is not occupied.
    InvalidHandle,
    /// A pair owns the anchor and must be destroyed as a unit.
    PairOwnedAnchor,
    /// Snapshot edit ranges overlap.
    OverlappingEdits,
    /// A batch of positions was not sorted.
    UnsortedPositions,
    /// The caller's output buffer is too short.
    OutputTooShort,
    /// The resulting size cannot be represented.
    SizeOverflow,
    /// A cut would exceed the boundary's reference limit.
    ReferenceOverflow,
    /// The requested cut cannot be represented by the implicit topology.
    NodeIndexOverflow,
    /// The supplied branch does not select a child.
    InvalidBranch,
}

impl std::fmt::Display for BackendEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::InvalidSplit => "invalid text split position",
            Self::InvalidHandle => "invalid handle",
            Self::PairOwnedAnchor => "owned anchors must be destroyed through their pair",
            Self::OverlappingEdits => "batch selections overlap",
            Self::UnsortedPositions => "positions must be nondecreasing",
            Self::OutputTooShort => "output buffer is too short",
            Self::SizeOverflow => "text size overflow",
            Self::ReferenceOverflow => "boundary reference count overflow",
            Self::NodeIndexOverflow => "node index overflow",
            Self::InvalidBranch => "branch offset must be zero or one",
        })
    }
}

impl std::error::Error for BackendEditError {}

impl From<BstEditError> for BackendEditError {
    fn from(error: BstEditError) -> Self {
        match error {
            BstEditError::OutOfBounds => Self::OutOfBounds,
            BstEditError::InvalidSplit => Self::InvalidSplit,
            BstEditError::InvalidHandle => Self::InvalidHandle,
            BstEditError::UnsortedPositions => Self::UnsortedPositions,
            BstEditError::OutputTooShort => Self::OutputTooShort,
            BstEditError::SizeOverflow => Self::SizeOverflow,
            BstEditError::ReferenceOverflow => Self::ReferenceOverflow,
            BstEditError::NodeIndexOverflow => Self::NodeIndexOverflow,
            BstEditError::InvalidBranch => Self::InvalidBranch,
        }
    }
}

impl From<BackendEditError> for PositionError {
    fn from(error: BackendEditError) -> Self {
        match error {
            BackendEditError::OutOfBounds => Self::OutOfBounds,
            BackendEditError::InvalidSplit => Self::InvalidSplit,
            BackendEditError::InvalidHandle => Self::InvalidHandle,
            error => unreachable!("unexpected position error: {error}"),
        }
    }
}

impl From<BackendEditError> for AnchorCreationError {
    fn from(error: BackendEditError) -> Self {
        match error {
            BackendEditError::ReferenceOverflow | BackendEditError::NodeIndexOverflow => {
                Self::StorageLimit
            }
            error => Self::Position(error.into()),
        }
    }
}

impl From<BackendEditError> for StructuralOffsetEditError {
    fn from(error: BackendEditError) -> Self {
        match error {
            BackendEditError::SizeOverflow => Self::SizeOverflow,
            BackendEditError::ReferenceOverflow | BackendEditError::NodeIndexOverflow => {
                Self::StorageLimit
            }
            error => PositionError::from(error).into(),
        }
    }
}

impl From<BackendEditError> for BatchStructuralOffsetEditError {
    fn from(error: BackendEditError) -> Self {
        if error == BackendEditError::OverlappingEdits {
            Self::OverlappingEdits
        } else {
            Self::Edit(error.into())
        }
    }
}

impl From<BackendEditError> for DestroyAnchorError {
    fn from(error: BackendEditError) -> Self {
        match error {
            BackendEditError::InvalidHandle => Self::InvalidHandle,
            BackendEditError::PairOwnedAnchor => Self::PairOwnedAnchor,
            error => unreachable!("unexpected anchor destruction error: {error}"),
        }
    }
}

impl From<BstEditError> for PositionError {
    fn from(error: BstEditError) -> Self {
        BackendEditError::from(error).into()
    }
}

impl From<BstEditError> for AnchorCreationError {
    fn from(error: BstEditError) -> Self {
        BackendEditError::from(error).into()
    }
}

impl From<BstEditError> for StructuralOffsetEditError {
    fn from(error: BstEditError) -> Self {
        BackendEditError::from(error).into()
    }
}
