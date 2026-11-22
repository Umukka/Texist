use super::{
    AbsolutePosition, BoundsSpan, PositionError, ReadTextSpan, TextOffset, TextPosition,
    TextPositionBatch, anchor::PositionResolution, unit::TextUnit,
};

/// Replace the selection between a position and its signed offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit<'a, P: TextPosition, U: TextUnit> {
    /// Base position in the original document.
    pub position: P,
    /// Signed displacement from `position` to the other selection endpoint.
    pub offset: TextOffset<U>,
    /// UTF-8 text to replace the selection.
    pub content: &'a str,
}

/// Content-free edit data for models that track positions without storing text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralEdit<P: TextPosition, U: TextUnit> {
    /// Base position in the original document.
    pub base: P,
    /// Signed displacement from `base` to the other selection endpoint.
    pub offset: TextOffset<U>,
    /// Replacement content size in U.
    pub new_size: super::TextSize<U>,
}

impl<P: TextPosition, U: TextUnit> StructuralEdit<P, U> {
    /// Construct a content-free edit for a position-aware model.
    pub const fn new(base: P, offset: TextOffset<U>, new_size: super::TextSize<U>) -> Self {
        Self {
            base,
            offset,
            new_size,
        }
    }
}

impl<'a, P: TextPosition, U: TextUnit> TextEdit<'a, P, U> {
    /// Zero selects an insertion point. A negative offset selects text before the position.
    pub const fn new(position: P, offset: TextOffset<U>, content: &'a str) -> Self {
        Self {
            position,
            offset,
            content,
        }
    }

    /// Construct a text edit from matching structural edit data and content.
    pub fn try_from_structural_edit(
        edit: StructuralEdit<P, U>,
        content: &'a str,
    ) -> Result<Self, TextEditContentError> {
        let actual = U::try_measure_str(content).ok_or(TextEditContentError::SizeOverflow)?;
        if actual != edit.new_size.raw {
            return Err(TextEditContentError::SizeMismatch {
                expected: edit.new_size.raw,
                actual,
            });
        }
        Ok(Self::new(edit.base, edit.offset, content))
    }

    /// Construct a text edit from matching structural edit data and content.
    pub fn from_structural_edit(edit: StructuralEdit<P, U>, content: &'a str) -> Self {
        Self::try_from_structural_edit(edit, content)
            .expect("structural and text edit sizes differ")
    }

    /// Return the content-free structural edit represented by this edit.
    pub fn try_structural_edit(&self) -> Result<StructuralEdit<P, U>, TextEditContentError>
    where
        P: Clone,
    {
        let new_size =
            U::try_measure_str(self.content).ok_or(TextEditContentError::SizeOverflow)?;
        Ok(StructuralEdit {
            base: self.position.clone(),
            offset: self.offset,
            new_size: super::TextSize::new(new_size),
        })
    }

    /// Return the content-free structural edit represented by this edit.
    pub fn structural_edit(&self) -> StructuralEdit<P, U>
    where
        P: Clone,
    {
        self.try_structural_edit()
            .expect("text edit size cannot be represented")
    }

    /// Return an inverse structural edit anchored at its post-edit start.
    pub fn try_inverse_structural_edit(
        &self,
        post_edit_start: AbsolutePosition<U>,
        deleted: &str,
    ) -> Result<StructuralEdit<AbsolutePosition<U>, U>, TextEditContentError> {
        let inserted =
            U::try_measure_str(self.content).ok_or(TextEditContentError::SizeOverflow)?;
        let inserted = i32::try_from(inserted).map_err(|_| TextEditContentError::SizeOverflow)?;
        let deleted = U::try_measure_str(deleted).ok_or(TextEditContentError::SizeOverflow)?;
        Ok(StructuralEdit {
            base: post_edit_start,
            offset: TextOffset::new(inserted),
            new_size: super::TextSize::new(deleted),
        })
    }

    /// Return an inverse structural edit anchored at its post-edit start.
    pub fn inverse_structural_edit(
        &self,
        post_edit_start: AbsolutePosition<U>,
        deleted: &str,
    ) -> StructuralEdit<AbsolutePosition<U>, U> {
        self.try_inverse_structural_edit(post_edit_start, deleted)
            .expect("inverse structural edit size cannot be represented")
    }
}

/// Apply the same offset and replacement at each position in the original document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEditBatch<'a, B: TextPositionBatch, U: TextUnit> {
    /// Base positions in the original document.
    pub positions: &'a B,
    /// Signed displacement shared by all selections.
    pub offset: TextOffset<U>,
    /// UTF-8 text to replace each selection.
    pub content: &'a str,
}

/// Content-free snapshot batch for models that track positions without storing text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructuralEditBatch<'a, B: TextPositionBatch, U: TextUnit> {
    /// Base positions in the original document.
    pub positions: &'a B,
    /// Signed displacement shared by all selections.
    pub offset: TextOffset<U>,
    /// Replacement content size in U.
    pub new_size: super::TextSize<U>,
}

impl<'a, B: TextPositionBatch, U: TextUnit> StructuralEditBatch<'a, B, U> {
    /// Construct a content-free snapshot batch.
    pub const fn new(
        positions: &'a B,
        offset: TextOffset<U>,
        new_size: super::TextSize<U>,
    ) -> Self {
        Self {
            positions,
            offset,
            new_size,
        }
    }
}

/// A text edit could not be paired with its structural size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEditContentError {
    /// A text size cannot be represented in U.
    SizeOverflow,
    /// The structural edit's declared size differs from the supplied text.
    SizeMismatch { expected: u32, actual: u32 },
    /// Batch inputs have different lengths.
    BatchLengthMismatch {
        expected: usize,
        starts: usize,
        deleted: usize,
    },
}

impl std::fmt::Display for TextEditContentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for TextEditContentError {}

impl<'a, B: TextPositionBatch, U: TextUnit> TextEditBatch<'a, B, U> {
    pub const fn new(positions: &'a B, offset: TextOffset<U>, content: &'a str) -> Self {
        Self {
            positions,
            offset,
            content,
        }
    }

    /// Construct a text batch from matching structural edit data and content.
    pub fn try_from_structural_edit(
        edit: StructuralEditBatch<'a, B, U>,
        content: &'a str,
    ) -> Result<Self, TextEditContentError> {
        let actual = U::try_measure_str(content).ok_or(TextEditContentError::SizeOverflow)?;
        if actual != edit.new_size.raw {
            return Err(TextEditContentError::SizeMismatch {
                expected: edit.new_size.raw,
                actual,
            });
        }
        Ok(Self::new(edit.positions, edit.offset, content))
    }

    /// Construct a text batch from matching structural edit data and content.
    pub fn from_structural_edit(edit: StructuralEditBatch<'a, B, U>, content: &'a str) -> Self {
        Self::try_from_structural_edit(edit, content)
            .expect("structural and text batch sizes differ")
    }

    /// Return the content-free structural batch represented by this edit.
    pub fn try_structural_edit(
        &self,
    ) -> Result<StructuralEditBatch<'_, B, U>, TextEditContentError> {
        let new_size =
            U::try_measure_str(self.content).ok_or(TextEditContentError::SizeOverflow)?;
        Ok(StructuralEditBatch {
            positions: self.positions,
            offset: self.offset,
            new_size: super::TextSize::new(new_size),
        })
    }

    /// Return inverse structural edits in input order. `post_edit_starts` must
    /// contain each replacement's lower endpoint in the post-edit document.
    pub fn try_inverse_structural_edits(
        &self,
        post_edit_starts: &[AbsolutePosition<U>],
        deleted: &[String],
    ) -> Result<Vec<StructuralEdit<AbsolutePosition<U>, U>>, TextEditContentError> {
        let expected = self.positions.len() as usize;
        if post_edit_starts.len() != expected || deleted.len() != expected {
            return Err(TextEditContentError::BatchLengthMismatch {
                expected,
                starts: post_edit_starts.len(),
                deleted: deleted.len(),
            });
        }
        let inserted =
            U::try_measure_str(self.content).ok_or(TextEditContentError::SizeOverflow)?;
        let inserted = i32::try_from(inserted).map_err(|_| TextEditContentError::SizeOverflow)?;
        post_edit_starts
            .iter()
            .zip(deleted)
            .map(|(&base, deleted)| {
                let new_size =
                    U::try_measure_str(deleted).ok_or(TextEditContentError::SizeOverflow)?;
                Ok(StructuralEdit {
                    base,
                    offset: TextOffset::new(inserted),
                    new_size: super::TextSize::new(new_size),
                })
            })
            .collect()
    }
}

/// Checked text editing in document coordinates.
pub trait EditText<U: TextUnit> {
    /// Replace the selection between the base and its displaced position.
    /// A zero offset inserts. An empty replacement deletes the selection.
    /// Returns the deleted UTF-8 text (empty for a pure insertion).
    ///
    /// If mutation hits a storage limit after partially applying the edit, the
    /// error is returned without the deleted text.
    fn try_apply_edit<P: TextPosition>(
        &mut self,
        edit: TextEdit<'_, P, U>,
    ) -> Result<String, ReplaceTextError>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>;

    /// Apply a shared offset and replacement to each position in the snapshot.
    /// Returns deleted text in the same order as the input positions.
    /// Uses the same overlap and boundary rules as each model's batch edit.
    fn try_apply_batch<B: TextPositionBatch>(
        &mut self,
        edit: TextEditBatch<'_, B, U>,
    ) -> Result<Vec<String>, BatchTextEditError>
    where
        Self: PositionResolution<B::Member, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>;

    /// Apply an offset edit, returning deleted text and panicking if it fails.
    fn apply_edit<P: TextPosition>(&mut self, edit: TextEdit<'_, P, U>) -> String
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_apply_edit(edit).expect("text edit failed")
    }

    /// Apply an offset batch, returning deleted texts in input order and panicking if it fails.
    fn apply_batch<B: TextPositionBatch>(&mut self, edit: TextEditBatch<'_, B, U>) -> Vec<String>
    where
        Self: PositionResolution<B::Member, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_apply_batch(edit).expect("text edit batch failed")
    }

}

/// A checked text replacement failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceTextError {
    /// A coordinate is outside the document.
    OutOfBounds,
    /// A coordinate does not identify a Unicode scalar boundary.
    InvalidSplit,
    /// The supplied position handle has no live entry.
    InvalidHandle,
    /// The resulting document size cannot be represented.
    SizeOverflow,
    /// The model reached a storage limit. The edit may be partially applied.
    StorageLimit,
}

impl From<PositionError> for ReplaceTextError {
    fn from(error: PositionError) -> Self {
        match error {
            PositionError::OutOfBounds => Self::OutOfBounds,
            PositionError::InvalidSplit => Self::InvalidSplit,
            PositionError::InvalidHandle => Self::InvalidHandle,
        }
    }
}

impl std::fmt::Display for ReplaceTextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::InvalidSplit => "invalid text split position",
            Self::InvalidHandle => "invalid model handle",
            Self::SizeOverflow => "text size overflow",
            Self::StorageLimit => "text edit reached a model storage limit",
        })
    }
}

impl std::error::Error for ReplaceTextError {}

/// A checked snapshot batch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchTextEditError {
    /// A replacement failed validation or hit a storage limit.
    Edit(ReplaceTextError),
    /// The original document spans overlap.
    OverlappingEdits,
}

impl std::fmt::Display for BatchTextEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Edit(error) => error.fmt(f),
            Self::OverlappingEdits => f.write_str("batch selections overlap"),
        }
    }
}

impl std::error::Error for BatchTextEditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Edit(error) => Some(error),
            Self::OverlappingEdits => None,
        }
    }
}
