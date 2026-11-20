use super::{
    AbsolutePosition, BoundsSpan, Extent, SpanSliceBatch, TextOffset, TextPositionBatch,
    TextSpanBatch, unit::TextUnit,
};

/// Replace the selection between an absolute position and its signed offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit<'a, U: TextUnit> {
    /// An extent in the original document.
    pub selection: Extent<AbsolutePosition<U>, U>,
    /// UTF-8 text to replace the selection.
    pub replacement: &'a str,
}

impl<'a, U: TextUnit> TextEdit<'a, U> {
    /// Zero selects an insertion point. A negative offset selects text before the position.
    pub const fn new(
        position: AbsolutePosition<U>,
        selection_offset: TextOffset<U>,
        replacement: &'a str,
    ) -> Self {
        Self {
            selection: Extent::new(position, selection_offset),
            replacement,
        }
    }
}

/// Apply the same offset and replacement at each position in the original document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEditBatch<'a, B: TextPositionBatch<Member = AbsolutePosition<U>>, U: TextUnit> {
    /// Base positions in the original document.
    pub positions: &'a B,
    /// Signed displacement shared by all selections.
    pub selection_offset: TextOffset<U>,
    /// UTF-8 text to replace each selection.
    pub replacement: &'a str,
}

impl<'a, B: TextPositionBatch<Member = AbsolutePosition<U>>, U: TextUnit> TextEditBatch<'a, B, U> {
    pub const fn new(
        positions: &'a B,
        selection_offset: TextOffset<U>,
        replacement: &'a str,
    ) -> Self {
        Self {
            positions,
            selection_offset,
            replacement,
        }
    }
}

fn checked_bounds<U: TextUnit>(
    position: AbsolutePosition<U>,
    selection_offset: TextOffset<U>,
) -> Result<BoundsSpan<AbsolutePosition<U>>, ReplaceTextError> {
    let end = position
        .checked_shift(selection_offset)
        .ok_or(ReplaceTextError::OutOfBounds)?;
    Ok(BoundsSpan::new(position, end))
}

/// Checked text editing in absolute document coordinates.
pub trait EditText<U: TextUnit> {
    /// Replace the selection between the base and its displaced position.
    /// A zero offset inserts. An empty replacement deletes the selection.
    fn try_apply_edit(&mut self, edit: TextEdit<'_, U>) -> Result<(), ReplaceTextError> {
        let bounds = checked_bounds(edit.selection.base, edit.selection.offset)?;
        self.try_replace(bounds, edit.replacement)
    }

    /// Apply a shared offset and replacement to each position in the snapshot.
    /// Uses the same overlap and boundary rules as [Self::batch_replace].
    fn try_apply_batch(
        &mut self,
        edit: TextEditBatch<'_, impl TextPositionBatch<Member = AbsolutePosition<U>>, U>,
    ) -> Result<(), BatchTextEditError> {
        let count = edit.positions.len();
        let mut spans = Vec::with_capacity(count as usize);
        for i in 0..count {
            let span = checked_bounds(edit.positions.get(i), edit.selection_offset)
                .map_err(BatchTextEditError::Edit)?;
            spans.push(span);
        }
        self.try_batch_replace(&SpanSliceBatch::new(&spans), edit.replacement)
    }

    /// Replace normalized half-open bounds with UTF-8 text. Both endpoints must
    /// identify Unicode scalar boundaries. Invalid coordinates, split points,
    /// and sizes are rejected before editing. A storage limit found during
    /// mutation can leave part of the edit applied.
    fn try_replace(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &str,
    ) -> Result<(), ReplaceTextError>;

    /// Apply the same replacement to each span in the original document.
    /// Touching spans and repeated insertions are allowed. Nonempty spans
    /// cannot overlap or contain an insertion strictly inside them.
    /// Input validation runs before mutation. A storage limit found during
    /// mutation can leave part of the batch applied.
    fn try_batch_replace(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) -> Result<(), BatchTextEditError>;

    /// Insert text at a scalar boundary.
    fn try_insert(&mut self, at: AbsolutePosition<U>, text: &str) -> Result<(), InsertTextError> {
        self.try_replace(BoundsSpan::at(at), text)
            .map_err(Into::into)
    }

    /// Delete normalized half-open bounds.
    fn try_delete(&mut self, span: BoundsSpan<AbsolutePosition<U>>) -> Result<(), DeleteTextError> {
        self.try_replace(span, "")
            .map_err(DeleteTextError::from_replace)
    }

    /// Apply an offset edit, panicking if it fails.
    fn apply_edit(&mut self, edit: TextEdit<'_, U>) {
        self.try_apply_edit(edit).expect("text edit failed");
    }

    /// Apply an offset batch, panicking if it fails.
    fn apply_batch(
        &mut self,
        edit: TextEditBatch<'_, impl TextPositionBatch<Member = AbsolutePosition<U>>, U>,
    ) {
        self.try_apply_batch(edit).expect("text edit batch failed");
    }

    /// Replace explicit bounds, panicking if the replacement fails.
    fn replace(&mut self, span: BoundsSpan<AbsolutePosition<U>>, text: &str) {
        self.try_replace(span, text)
            .expect("text replacement failed");
    }

    /// Replace a batch of explicit bounds, panicking if any edit fails.
    fn batch_replace(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) {
        self.try_batch_replace(spans, text)
            .expect("text replacement batch failed");
    }

    /// Insert at a scalar boundary, panicking if the insertion fails.
    fn insert(&mut self, at: AbsolutePosition<U>, text: &str) {
        self.try_insert(at, text).expect("text insertion failed");
    }

    /// Delete explicit bounds, panicking if the deletion fails.
    fn delete(&mut self, span: BoundsSpan<AbsolutePosition<U>>) {
        self.try_delete(span).expect("text deletion failed");
    }
}

/// A checked text insertion failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
