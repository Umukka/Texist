//! Apply structural edits to anchor indexes.

use super::AnchorModel;
use crate::model::{
    AbsolutePosition, BatchStructuralOffsetEditError, BoundsSpan, StructuralEdit,
    StructuralEditBatch, StructuralOffsetEditError, TextOffset, TextPosition, TextPositionBatch,
    TextSize, TextSpanBatch, unit::TextUnit,
};

/// Replace a signed selection using structural metadata without retaining text.
///
/// Line-aware models use the replacement's LF byte offsets. Length-only
/// models ignore those offsets. Size-only convenience methods describe
/// replacements with zero LF bytes.
pub trait StructuralEditModel<P: TextPosition, U: TextUnit>: AnchorModel {
    /// Apply an edit using its replacement length and LF offsets.
    fn try_apply_structural_edit(
        &mut self,
        edit: StructuralEdit<P, U>,
    ) -> Result<(), StructuralOffsetEditError>;

    /// Resolve every selection in the original document and apply the shared replacement.
    fn try_apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, U>,
    ) -> Result<(), BatchStructuralOffsetEditError>;

    /// Replace the selection with a span containing no LF bytes.
    #[inline(always)]
    fn try_apply_edit(
        &mut self,
        pos: P,
        selection_offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_structural_edit(StructuralEdit::new(
            pos,
            selection_offset,
            new_size,
            Box::new([]),
        ))
    }

    /// Apply a snapshot batch with a replacement containing no LF bytes.
    #[inline(always)]
    fn try_batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        selection_offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        self.try_apply_structural_batch(StructuralEditBatch::new(
            positions,
            selection_offset,
            new_size,
            Box::new([]),
        ))
    }

    /// Insert a length-only span at `at`.
    #[inline(always)]
    fn try_insert(
        &mut self,
        at: P,
        new_size: TextSize<U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_structural_edit(StructuralEdit::insert(at, new_size, Box::new([])))
    }

    /// Delete the selection from `base` to `base + offset`.
    #[inline(always)]
    fn try_delete(
        &mut self,
        base: P,
        offset: TextOffset<U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_structural_edit(StructuralEdit::delete(base, offset))
    }

    /// Replace the selection with a length-only span.
    #[inline(always)]
    fn try_replace(
        &mut self,
        base: P,
        offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) -> Result<(), StructuralOffsetEditError> {
        self.try_apply_structural_edit(StructuralEdit::replace(
            base,
            offset,
            new_size,
            Box::new([]),
        ))
    }

    /// Apply a snapshot batch whose resolved selections are already ordered and disjoint.
    /// Implementations may skip sorting and overlap validation.
    ///
    /// Invalid positions, bounds, size overflow, and model storage limits are still
    /// reported where the implementation can check them without sorting the batch.
    ///
    /// # Safety
    /// In original-document coordinates, the normalized selection ranges produced by
    /// `positions` and `selection_offset` must be in nondecreasing order and must not
    /// overlap. Repeated zero-width selections at the same position are allowed.
    /// Violating this requirement may corrupt the model's structural invariants.
    #[inline(always)]
    unsafe fn try_apply_structural_batch_unchecked<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, U>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        self.try_apply_structural_batch(edit)
    }

    #[inline(always)]
    fn apply_edit(&mut self, pos: P, selection_offset: TextOffset<U>, new_size: TextSize<U>) {
        self.try_apply_edit(pos, selection_offset, new_size)
            .expect("structural edit failed");
    }

    /// Insert a length-only span, panicking if the structural edit fails.
    #[inline(always)]
    fn insert(&mut self, at: P, new_size: TextSize<U>) {
        self.try_insert(at, new_size)
            .expect("structural insertion failed");
    }

    /// Delete a length-only span, panicking if the structural edit fails.
    #[inline(always)]
    fn delete(&mut self, base: P, offset: TextOffset<U>) {
        self.try_delete(base, offset)
            .expect("structural deletion failed");
    }

    /// Replace a length-only span, panicking if the structural edit fails.
    #[inline(always)]
    fn replace(&mut self, base: P, offset: TextOffset<U>, new_size: TextSize<U>) {
        self.try_replace(base, offset, new_size)
            .expect("structural replacement failed");
    }

    #[inline(always)]
    fn batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        selection_offset: TextOffset<U>,
        new_size: TextSize<U>,
    ) {
        self.try_batch_apply_edit(positions, selection_offset, new_size)
            .expect("structural edit batch failed");
    }

    /// Apply content-free edit data, panicking if it fails.
    #[inline(always)]
    fn apply_structural_edit(&mut self, edit: StructuralEdit<P, U>) {
        self.try_apply_structural_edit(edit)
            .expect("structural edit failed");
    }

    /// Apply a content-free snapshot batch, panicking if it fails.
    #[inline(always)]
    fn apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, U>,
    ) {
        self.try_apply_structural_batch(edit)
            .expect("structural edit batch failed");
    }
}

/// A checked length-only replacement failed without changing anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralEditError {
    /// A coordinate is outside the document.
    OutOfBounds,
    /// The resulting document size cannot be represented.
    SizeOverflow,
    /// The anchor model cannot store the resulting state.
    StorageLimit,
}

impl std::fmt::Display for StructuralEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::SizeOverflow => "document size overflow",
            Self::StorageLimit => "anchor edit reached a model storage limit",
        })
    }
}

impl std::error::Error for StructuralEditError {}

/// A checked batch of length-only edits failed without changing anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchStructuralEditError {
    /// A replacement failed validation or hit a model limit.
    Edit(StructuralEditError),
    /// The original document spans overlap.
    OverlappingEdits,
}

impl std::fmt::Display for BatchStructuralEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Edit(error) => error.fmt(f),
            Self::OverlappingEdits => f.write_str("batch selections overlap"),
        }
    }
}

impl std::error::Error for BatchStructuralEditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Edit(error) => Some(error),
            Self::OverlappingEdits => None,
        }
    }
}

/// Checked length-only edits on absolute coordinates.
///
/// A deletion destroys anchors in the interior, After anchors at its start,
/// and Before anchors at its end. Destroying either endpoint destroys the
/// owning pair. On insertion, Before anchors stay before the inserted
/// length and After anchors move after it.
///
/// These operations accept absolute coordinates. Errors describe invalid
/// bounds, size overflow, or a storage limit. A batch can also
/// reject overlapping spans.
///
/// A rejected edit leaves the model unchanged. This lets a rope validate its
/// text edit, apply the anchor edit, and then commit the planned text change.
pub trait StructuralSpanEdit<U: TextUnit>: AnchorModel {
    /// Replace normalized bounds with the supplied length.
    fn try_replace_span(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        inserted: TextSize<U>,
    ) -> Result<(), StructuralEditError>;

    /// Replace disjoint spans in the original coordinate space. Touching
    /// spans and repeated insertions are allowed.
    fn try_batch_replace_spans(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        inserted: TextSize<U>,
    ) -> Result<(), BatchStructuralEditError>;

    /// Replace explicit bounds, panicking if the structural edit fails.
    #[inline(always)]
    fn replace_span(&mut self, span: BoundsSpan<AbsolutePosition<U>>, inserted: TextSize<U>) {
        self.try_replace_span(span, inserted)
            .expect("structural replacement failed");
    }

    /// Replace explicit bounds in snapshot coordinates, panicking on failure.
    #[inline(always)]
    fn batch_replace_spans(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        inserted: TextSize<U>,
    ) {
        self.try_batch_replace_spans(spans, inserted)
            .expect("structural replacement batch failed");
    }
}
