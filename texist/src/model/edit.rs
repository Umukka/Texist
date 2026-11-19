use super::{AbsolutePosition, BoundsSpan, TextOffset, TextSpan, TextSpanBatch, unit::TextUnit};

/// A replacement and the span it edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEdit<'a, S: TextSpan> {
    /// The original document selection.
    pub selection: S,
    /// UTF-8 text to replace the selection.
    pub replacement: &'a str,
}

impl<'a, S: TextSpan> TextEdit<'a, S> {
    pub const fn new(selection: S, replacement: &'a str) -> Self {
        Self {
            selection,
            replacement,
        }
    }
}

impl<'a, U: TextUnit> TextEdit<'a, BoundsSpan<AbsolutePosition<U>>> {
    /// Form a selection from a position and signed displacement. Zero selects
    /// an insertion point. Negative distances select text before the position.
    pub fn from_offset(
        at: AbsolutePosition<U>,
        offset: TextOffset<U>,
        replacement: &'a str,
    ) -> Result<Self, ReplaceTextError> {
        let end = at
            .raw
            .checked_add_signed(offset.raw)
            .ok_or(ReplaceTextError::OutOfBounds)?;
        Ok(Self::new(
            BoundsSpan::new(at, AbsolutePosition::new(end)),
            replacement,
        ))
    }
}

/// Apply the same replacement to a batch of snapshot spans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEditBatch<'a, B: TextSpanBatch> {
    /// Selections in the original document.
    pub selections: &'a B,
    /// UTF-8 text to replace each selection.
    pub replacement: &'a str,
}

impl<'a, B: TextSpanBatch> TextEditBatch<'a, B> {
    pub const fn new(selections: &'a B, replacement: &'a str) -> Self {
        Self {
            selections,
            replacement,
        }
    }
}

/// Checked text editing in absolute document coordinates.
pub trait EditText<U: TextUnit> {
    /// Apply an edit to normalized half-open bounds. Both endpoints must
    /// identify Unicode scalar boundaries. Empty bounds insert, and an empty
    /// replacement deletes the selection.
    ///
    /// Invalid coordinates, split points, and sizes are rejected before editing.
    /// A storage limit found during mutation can leave part of the edit applied.
    fn apply_edit(
        &mut self,
        edit: TextEdit<'_, BoundsSpan<AbsolutePosition<U>>>,
    ) -> Result<(), ReplaceTextError>;

    /// Apply the replacement at each span using the original document's
    /// coordinates. Touching spans and repeated insertions are allowed.
    /// Nonempty spans cannot overlap or contain an insertion strictly inside
    /// them. Input validation runs before mutation.
    ///
    /// A storage limit found during mutation can leave part of the batch applied.
    fn apply_batch(
        &mut self,
        edit: TextEditBatch<'_, impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>>,
    ) -> Result<(), BatchTextEditError>;

    /// Replace normalized half-open bounds with UTF-8 text.
    fn replace(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &str,
    ) -> Result<(), ReplaceTextError> {
        self.apply_edit(TextEdit::new(span, text))
    }

    /// Apply the same replacement to a snapshot batch of spans.
    fn batch_replace(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) -> Result<(), BatchTextEditError> {
        self.apply_batch(TextEditBatch::new(spans, text))
    }

    /// Insert text at a scalar boundary.
    fn insert(&mut self, at: AbsolutePosition<U>, text: &str) -> Result<(), InsertTextError> {
        self.apply_edit(TextEdit::new(BoundsSpan::new(at, at), text))
            .map_err(Into::into)
    }

    /// Delete normalized half-open bounds.
    fn delete(&mut self, span: BoundsSpan<AbsolutePosition<U>>) -> Result<(), DeleteTextError> {
        self.apply_edit(TextEdit::new(span, ""))
            .map_err(DeleteTextError::from_replace)
    }
}

/// A checked text insertion failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum InsertTextError {
    /// A coordinate is outside the document.
    OutOfBounds,
    /// A coordinate does not identify a Unicode scalar boundary.
    InvalidSplit,
    /// The resulting document size cannot be represented.
    SizeOverflow,
    /// The model reached a storage limit. The edit may be partially applied.
    StorageLimit,
}

impl From<ReplaceTextError> for InsertTextError {
    fn from(error: ReplaceTextError) -> Self {
        match error {
            ReplaceTextError::OutOfBounds => Self::OutOfBounds,
            ReplaceTextError::InvalidSplit => Self::InvalidSplit,
            ReplaceTextError::StorageLimit => Self::StorageLimit,
            ReplaceTextError::SizeOverflow => Self::SizeOverflow,
        }
    }
}

impl std::fmt::Display for InsertTextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let error = match self {
            Self::OutOfBounds => ReplaceTextError::OutOfBounds,
            Self::InvalidSplit => ReplaceTextError::InvalidSplit,
            Self::StorageLimit => ReplaceTextError::StorageLimit,
            Self::SizeOverflow => ReplaceTextError::SizeOverflow,
        };
        error.fmt(f)
    }
}

impl std::error::Error for InsertTextError {}

/// A checked text deletion failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeleteTextError {
    /// A coordinate is outside the document.
    OutOfBounds,
    /// A coordinate does not identify a Unicode scalar boundary.
    InvalidSplit,
    /// The model reached a storage limit. The edit may be partially applied.
    StorageLimit,
}

impl DeleteTextError {
    pub(crate) fn from_replace(error: ReplaceTextError) -> Self {
        match error {
            ReplaceTextError::OutOfBounds => Self::OutOfBounds,
            ReplaceTextError::InvalidSplit => Self::InvalidSplit,
            ReplaceTextError::StorageLimit => Self::StorageLimit,
            ReplaceTextError::SizeOverflow => unreachable!("a deletion cannot increase text size"),
        }
    }
}

impl std::fmt::Display for DeleteTextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let error = match self {
            Self::OutOfBounds => ReplaceTextError::OutOfBounds,
            Self::InvalidSplit => ReplaceTextError::InvalidSplit,
            Self::StorageLimit => ReplaceTextError::StorageLimit,
        };
        error.fmt(f)
    }
}

impl std::error::Error for DeleteTextError {}

/// A checked text replacement failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReplaceTextError {
    /// A coordinate is outside the document.
    OutOfBounds,
    /// A coordinate does not identify a Unicode scalar boundary.
    InvalidSplit,
    /// The resulting document size cannot be represented.
    SizeOverflow,
    /// The model reached a storage limit. The edit may be partially applied.
    StorageLimit,
}

impl std::fmt::Display for ReplaceTextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::InvalidSplit => "invalid text split position",
            Self::SizeOverflow => "text size overflow",
            Self::StorageLimit => "text edit reached a model storage limit",
        })
    }
}

impl std::error::Error for ReplaceTextError {}

/// A checked snapshot batch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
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
