use std::fmt;

macro_rules! error_enum {
    ($(#[$attr:meta])* $name:ident { $($(#[$doc:meta])* $variant:ident => $message:literal),+ $(,)? }) => {
        $(#[$attr])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($(#[$doc])* $variant),+
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self { $(Self::$variant => $message),+ })
            }
        }

        impl std::error::Error for $name {}
    };
}

error_enum! {
    /// An input coordinate or handle could not be resolved.
    PositionError {
        /// The coordinate is outside the document.
        OutOfBounds => "coordinate is out of bounds",
        /// The coordinate cannot be used as a split point in the requested unit.
        InvalidSplit => "coordinate is not a valid text split",
        /// The supplied handle has no live entry.
        InvalidHandle => "invalid model handle",
    }
}

error_enum! {
    /// A sorted batch could not be constructed.
    SortedBatchError {
        /// The positions are not nondecreasing.
        Unsorted => "positions must be nondecreasing",
        /// The batch length exceeds the representation.
        TooLong => "position batch is too long",
    }
}

/// The supplied identity has no live entry in the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidHandle;

impl fmt::Display for InvalidHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid model handle")
    }
}

impl std::error::Error for InvalidHandle {}

error_enum! {
    /// An independently owned anchor could not be destroyed.
    DestroyAnchorError {
        /// The supplied anchor has no live entry.
        InvalidHandle => "invalid anchor handle",
    }
}

/// Moving an anchor to a supplied position failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveAnchorToError {
    /// The anchor to move has no live entry.
    InvalidHandle,
    /// A document-edge sentinel cannot be moved.
    Sentinel,
    /// The target could not be resolved to a valid boundary.
    Target(PositionError),
}

impl fmt::Display for MoveAnchorToError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHandle => f.write_str("invalid anchor handle"),
            Self::Sentinel => f.write_str("cannot move a document-edge sentinel"),
            Self::Target(error) => write!(f, "invalid anchor target: {error}"),
        }
    }
}

impl std::error::Error for MoveAnchorToError {}

/// Moving an anchor by a signed offset failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveAnchorByError {
    /// The anchor to move has no live entry.
    InvalidHandle,
    /// A document-edge sentinel cannot be moved.
    Sentinel,
    /// The anchor or its displaced position could not be resolved in the requested unit.
    Position(PositionError),
}

impl fmt::Display for MoveAnchorByError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHandle => f.write_str("invalid anchor handle"),
            Self::Sentinel => f.write_str("cannot move a document-edge sentinel"),
            Self::Position(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for MoveAnchorByError {}

impl From<MoveAnchorToError> for MoveAnchorByError {
    fn from(error: MoveAnchorToError) -> Self {
        match error {
            MoveAnchorToError::InvalidHandle => Self::InvalidHandle,
            MoveAnchorToError::Sentinel => Self::Sentinel,
            MoveAnchorToError::Target(error) => Self::Position(error),
        }
    }
}

impl From<PositionError> for MoveAnchorByError {
    fn from(error: PositionError) -> Self {
        match error {
            PositionError::InvalidHandle => Self::InvalidHandle,
            error => Self::Position(error),
        }
    }
}

/// Creating an anchor failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorCreationError {
    /// The input position, span, or handle could not be resolved.
    Position(PositionError),
    /// The model reached a topology or reference limit.
    StorageLimit,
}

impl From<InvalidHandle> for PositionError {
    fn from(_: InvalidHandle) -> Self {
        Self::InvalidHandle
    }
}

impl From<InvalidHandle> for AnchorCreationError {
    fn from(error: InvalidHandle) -> Self {
        Self::Position(error.into())
    }
}

impl From<PositionError> for AnchorCreationError {
    fn from(error: PositionError) -> Self {
        Self::Position(error)
    }
}

impl fmt::Display for AnchorCreationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Position(error) => error.fmt(f),
            Self::StorageLimit => f.write_str("anchor storage limit reached"),
        }
    }
}

impl std::error::Error for AnchorCreationError {}

/// Creating anchors in a caller-supplied buffer failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchAnchorCreationError {
    /// The output buffer cannot hold all batch members.
    OutputTooShort,
    /// A member could not be created. The caller owns the entries already written.
    Create {
        /// Number of entries written to the front of the output buffer.
        completed: u32,
        /// Why the batch stopped.
        error: AnchorCreationError,
    },
}

impl fmt::Display for BatchAnchorCreationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutputTooShort => f.write_str("output buffer is too short"),
            Self::Create { completed, error } => write!(f, "after {completed} entries: {error}"),
        }
    }
}

impl std::error::Error for BatchAnchorCreationError {}

error_enum! {
    /// A checked offset-based structural edit failed.
    StructuralOffsetEditError {
        /// An LF offset is outside the replacement or the offsets are not strictly increasing.
        InvalidLineBreakOffsets => "invalid replacement LF offsets",
        /// A coordinate is outside the document.
        OutOfBounds => "coordinate is out of bounds",
        /// A coordinate cannot be used as a split point.
        InvalidSplit => "coordinate is not a valid text split",
        /// The supplied input handle has no live entry.
        InvalidHandle => "invalid model handle",
        /// The resulting document size cannot be represented.
        SizeOverflow => "text size overflow",
        /// A model storage limit prevented the edit.
        StorageLimit => "model storage limit reached",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// A batch of checked offset-based structural edits failed.
pub enum BatchStructuralOffsetEditError {
    /// A member's edit failed.
    Edit(StructuralOffsetEditError),
    /// Snapshot selections overlap.
    OverlappingEdits,
}

impl From<StructuralOffsetEditError> for BatchStructuralOffsetEditError {
    fn from(error: StructuralOffsetEditError) -> Self {
        Self::Edit(error)
    }
}

impl fmt::Display for BatchStructuralOffsetEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Edit(error) => error.fmt(f),
            Self::OverlappingEdits => f.write_str("batch selections overlap"),
        }
    }
}

impl std::error::Error for BatchStructuralOffsetEditError {}

impl From<PositionError> for StructuralOffsetEditError {
    fn from(error: PositionError) -> Self {
        match error {
            PositionError::OutOfBounds => Self::OutOfBounds,
            PositionError::InvalidSplit => Self::InvalidSplit,
            PositionError::InvalidHandle => Self::InvalidHandle,
        }
    }
}

impl From<PositionError> for BatchStructuralOffsetEditError {
    fn from(error: PositionError) -> Self {
        Self::Edit(error.into())
    }
}
