use crate::model::TextSize;

use super::{
    AbsolutePosition, BoundsSpan, PositionError, ReadTextSpan, TextOffset, TextPosition,
    TextPositionBatch, TextTransaction, anchor::PositionResolution, unit::TextUnit,
};

/// Replace the selection between a position and its signed offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit<'a, P: TextPosition, U: TextUnit> {
    /// Base position in the original document.
    pub base: P,
    /// Signed displacement from `base` to the other selection endpoint.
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
    pub new_size: TextSize<U>,
    /// Strictly increasing byte offsets of LF bytes relative to the replacement start.
    /// An empty slice represents a replacement with no LF bytes.
    pub new_lines: Box<[u32]>,
}

impl<P: TextPosition, U: TextUnit> StructuralEdit<P, U> {
    /// Construct a content-free edit for a position-aware model.
    #[inline]
    pub const fn new(
        base: P,
        offset: TextOffset<U>,
        new_size: TextSize<U>,
        new_lines: Box<[u32]>,
    ) -> Self {
        Self {
            base,
            offset,
            new_size,
            new_lines,
        }
    }

    /// Construct an insertion with a zero-width selection at `base`.
    #[inline(always)]
    pub const fn insert(base: P, new_size: TextSize<U>, new_lines: Box<[u32]>) -> Self {
        Self::new(base, TextOffset::new(0), new_size, new_lines)
    }

    /// Construct a deletion of the selection from `base` to `base + offset`.
    #[inline(always)]
    pub fn delete(base: P, offset: TextOffset<U>) -> Self {
        Self::new(base, offset, TextSize::zero(), Box::new([]))
    }

    /// Construct a replacement of the selection from `base` to `base + offset`.
    #[inline(always)]
    pub const fn replace(
        base: P,
        offset: TextOffset<U>,
        new_size: TextSize<U>,
        new_lines: Box<[u32]>,
    ) -> Self {
        Self::new(base, offset, new_size, new_lines)
    }
}

impl<'a, P: TextPosition, U: TextUnit> TextEdit<'a, P, U> {
    /// Zero selects an insertion point. A negative offset selects text before the base.
    #[inline]
    pub const fn new(base: P, offset: TextOffset<U>, content: &'a str) -> Self {
        Self {
            base,
            offset,
            content,
        }
    }

    /// Construct an insertion at `base` with no selected text.
    #[inline(always)]
    pub const fn insert(base: P, content: &'a str) -> Self {
        Self::new(base, TextOffset::new(0), content)
    }

    /// Construct a deletion of the selection from `base` to `base + offset`.
    #[inline(always)]
    pub const fn delete(base: P, offset: TextOffset<U>) -> Self {
        Self::new(base, offset, "")
    }

    /// Construct a replacement of the selection from `base` to `base + offset`.
    #[inline(always)]
    pub const fn replace(base: P, offset: TextOffset<U>, content: &'a str) -> Self {
        Self::new(base, offset, content)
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
        check_line_offsets(content, &edit.new_lines)?;
        Ok(Self::new(edit.base, edit.offset, content))
    }

    /// Construct a text edit from matching structural edit data and content.
    #[inline(always)]
    pub fn from_structural_edit(edit: StructuralEdit<P, U>, content: &'a str) -> Self {
        Self::try_from_structural_edit(edit, content)
            .expect("structural edit metadata differs from text")
    }

    /// Return the content-free structural edit represented by this edit.
    pub fn try_structural_edit(&self) -> Result<StructuralEdit<P, U>, TextEditContentError>
    where
        P: Clone,
    {
        let new_size =
            U::try_measure_str(self.content).ok_or(TextEditContentError::SizeOverflow)?;
        Ok(StructuralEdit {
            base: self.base.clone(),
            offset: self.offset,
            new_size: super::TextSize::new(new_size),
            new_lines: collect_line_offsets(self.content)?,
        })
    }

    /// Return the content-free structural edit represented by this edit.
    #[inline(always)]
    pub fn structural_edit(&self) -> StructuralEdit<P, U>
    where
        P: Clone,
    {
        self.try_structural_edit()
            .expect("text edit size cannot be represented")
    }
}

/// Apply the same offset and replacement at each position in the original document.
#[derive(Debug, PartialEq, Eq)]
pub struct TextEditBatch<'a, B: TextPositionBatch, U: TextUnit> {
    /// Base positions in the original document.
    pub positions: &'a B,
    /// Signed displacement shared by all selections.
    pub offset: TextOffset<U>,
    /// UTF-8 text to replace each selection.
    pub content: &'a str,
}

impl<B: TextPositionBatch, U: TextUnit> Copy for TextEditBatch<'_, B, U> {}

impl<B: TextPositionBatch, U: TextUnit> Clone for TextEditBatch<'_, B, U> {
    fn clone(&self) -> Self {
        *self
    }
}

/// Content-free snapshot batch for models that track positions without storing text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralEditBatch<'a, B: TextPositionBatch, U: TextUnit> {
    /// Base positions in the original document.
    pub positions: &'a B,
    /// Signed displacement shared by all selections.
    pub offset: TextOffset<U>,
    /// Replacement content size in U.
    pub new_size: TextSize<U>,
    /// Strictly increasing byte offsets of LF bytes relative to the replacement start.
    /// An empty slice represents a replacement with no LF bytes.
    pub new_lines: Box<[u32]>,
}

impl<'a, B: TextPositionBatch, U: TextUnit> StructuralEditBatch<'a, B, U> {
    /// Construct a content-free snapshot batch.
    #[inline]
    pub const fn new(
        positions: &'a B,
        offset: TextOffset<U>,
        new_size: TextSize<U>,
        new_lines: Box<[u32]>,
    ) -> Self {
        Self {
            positions,
            offset,
            new_size,
            new_lines,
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
    /// The supplied LF offsets differ from those in the replacement text.
    LineBreakMismatch,
}

impl std::fmt::Display for TextEditContentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for TextEditContentError {}

impl<'a, B: TextPositionBatch, U: TextUnit> TextEditBatch<'a, B, U> {
    /// Construct a batch edit using one offset and replacement for every base position.
    #[inline]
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
        check_line_offsets(content, &edit.new_lines)?;
        Ok(Self::new(edit.positions, edit.offset, content))
    }

    /// Construct a text batch from matching structural edit data and content.
    #[inline(always)]
    pub fn from_structural_edit(edit: StructuralEditBatch<'a, B, U>, content: &'a str) -> Self {
        Self::try_from_structural_edit(edit, content)
            .expect("structural batch metadata differs from text")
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
            new_lines: collect_line_offsets(self.content)?,
        })
    }
}

fn collect_line_offsets(text: &str) -> Result<Box<[u32]>, TextEditContentError> {
    u32::try_from(text.len()).map_err(|_| TextEditContentError::SizeOverflow)?;
    Ok(memchr::memchr_iter(b'\n', text.as_bytes())
        .map(|at| at as u32)
        .collect())
}

fn check_line_offsets(text: &str, offsets: &[u32]) -> Result<(), TextEditContentError> {
    if memchr::memchr_iter(b'\n', text.as_bytes()).eq(offsets.iter().map(|&at| at as usize)) {
        Ok(())
    } else {
        Err(TextEditContentError::LineBreakMismatch)
    }
}

pub(crate) fn validate_line_offsets(
    size: u32,
    offsets: &[u32],
) -> Result<(), super::StructuralOffsetEditError> {
    if offsets.last().is_some_and(|&at| at >= size)
        || offsets.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(super::StructuralOffsetEditError::InvalidLineBreakOffsets);
    }
    Ok(())
}

/// Checked text editing in document coordinates.
pub trait EditText<U: TextUnit> {
    /// Replace the selection between the base and its displaced position.
    /// A zero offset inserts. An empty replacement deletes the selection.
    /// Returns the deleted UTF-8 text (empty for a pure insertion).
    ///
    /// Invalid positions and size overflow leave the model unchanged.
    /// If mutation hits a storage limit after partially applying the edit, the
    /// error is returned without the deleted text.
    fn try_apply_edit<P: TextPosition>(
        &mut self,
        edit: TextEdit<'_, P, U>,
    ) -> Result<Box<str>, ReplaceTextError>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>;

    /// Apply a shared offset and replacement to each position in the snapshot.
    /// Returns deleted text in the same order as the input positions.
    /// Invalid positions, overlapping selections, and size overflow leave the
    /// model unchanged. A backend storage limit may leave a batch partially applied.
    fn try_apply_batch<B: TextPositionBatch>(
        &mut self,
        edit: TextEditBatch<'_, B, U>,
    ) -> Result<Vec<Box<str>>, BatchTextEditError>
    where
        Self: PositionResolution<B::Member, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>;

    /// Apply independently specified edits to the original document.
    ///
    /// Returns the removed text in input order. Bounds, scalar boundaries,
    /// and size are validated before mutation. A backend storage limit may
    /// leave a transaction partially applied.
    fn try_apply_transaction(
        &mut self,
        transaction: &TextTransaction<U>,
    ) -> Result<Vec<Box<str>>, ReplaceTextError>;

    /// Apply a transaction, panicking if it fails.
    fn apply_transaction(&mut self, transaction: &TextTransaction<U>) -> Vec<Box<str>> {
        self.try_apply_transaction(transaction)
            .expect("text transaction failed")
    }

    /// Insert text at a position.
    #[inline(always)]
    fn try_insert<P: TextPosition>(&mut self, at: P, content: &str) -> Result<(), ReplaceTextError>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_apply_edit(TextEdit::insert(at, content)).map(drop)
    }

    /// Delete the selection from `base` to `base + offset`.
    #[inline(always)]
    fn try_delete<P: TextPosition>(
        &mut self,
        base: P,
        offset: TextOffset<U>,
    ) -> Result<Box<str>, ReplaceTextError>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_apply_edit(TextEdit::delete(base, offset))
    }

    /// Replace the selection from `base` to `base + offset` with `content`.
    #[inline(always)]
    fn try_replace<P: TextPosition>(
        &mut self,
        base: P,
        offset: TextOffset<U>,
        content: &str,
    ) -> Result<Box<str>, ReplaceTextError>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_apply_edit(TextEdit::replace(base, offset, content))
    }

    /// Apply an offset edit, returning deleted text and panicking if it fails.
    #[inline(always)]
    fn apply_edit<P: TextPosition>(&mut self, edit: TextEdit<'_, P, U>) -> Box<str>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_apply_edit(edit).expect("text edit failed")
    }

    /// Apply an offset batch, returning deleted texts in input order and panicking if it fails.
    #[inline(always)]
    fn apply_batch<B: TextPositionBatch>(&mut self, edit: TextEditBatch<'_, B, U>) -> Vec<Box<str>>
    where
        Self: PositionResolution<B::Member, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_apply_batch(edit).expect("text edit batch failed")
    }

    /// Insert text at a position, panicking if the edit fails.
    #[inline(always)]
    fn insert<P: TextPosition>(&mut self, at: P, content: &str)
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_insert(at, content).expect("text insertion failed");
    }

    /// Delete the selection, panicking if the edit fails.
    #[inline(always)]
    fn delete<P: TextPosition>(&mut self, base: P, offset: TextOffset<U>) -> Box<str>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_delete(base, offset).expect("text deletion failed")
    }

    /// Replace the selection, panicking if the edit fails.
    #[inline(always)]
    fn replace<P: TextPosition>(
        &mut self,
        base: P,
        offset: TextOffset<U>,
        content: &str,
    ) -> Box<str>
    where
        Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        self.try_replace(base, offset, content)
            .expect("text replacement failed")
    }
}

/// A checked text replacement failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceTextError {
    /// A coordinate is outside the document.
    OutOfBounds,
    /// A coordinate does not identify a boundary required by the edit unit.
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
