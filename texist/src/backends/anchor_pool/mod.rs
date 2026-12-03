//! Anchor-only storage with direct absolute byte positions.

use super::{BackendEditError as EditError, relocate::ChunkEdit};
use crate::model::{
    AbsolutePosition, AnchorCreationError, BatchStructuralOffsetEditError, BoundsSpan,
    DestroyAnchorError, Extent, InvalidHandle, PositionError, PositionResolution, SpanResolution,
    StructuralEdit, StructuralEditBatch, StructuralOffsetEditError, TextLength, TextOffset,
    TextPosition, TextPositionBatch, TextSize, TextSpanBatch,
    anchor::{
        AnchorAffinity, AnchorDeleteBehaviour, AnchorHandle, AnchorModel, BatchCreateAnchors,
        BatchStructuralEditError, CoincidentAnchorAccess, CoincidentAnchorsHandle, CreateAnchor,
        DestroyAnchor, MoveAnchorBy, MoveAnchorByError, MoveAnchorTo, MoveAnchorToError,
        PositionOperations, StructuralEditError, StructuralEditModel, StructuralSpanEdit,
    },
    unit::ByteUnit,
};
use std::{cmp::Ordering, num::NonZeroUsize};
use unyk::collections::VecPool;

type BytePosition = AbsolutePosition<ByteUnit>;
type ByteSize = TextSize<ByteUnit>;
type ByteSpan = BoundsSpan<BytePosition>;

/// A byte-coordinate anchor index for text stored by the application.
///
/// Resolving or moving an anchor takes constant time. Each structural edit
/// scans the live anchors and updates their absolute byte positions. Every
/// in-bounds byte coordinate is accepted; the caller validates UTF-8 splits
/// against its text storage.
pub struct AnchorPool<L> {
    size: u32,
    anchors: VecPool<Entry>,
    lines: L,
}

/// A byte-coordinate anchor pool without line indexing.
pub type AnchorPool1D = AnchorPool<()>;
/// A byte-coordinate anchor pool with a sorted index of LF byte offsets.
pub type AnchorPool2D = AnchorPool<Vec<u32>>;

mod lines;

struct Entry {
    position: u32,
    affinity: AnchorAffinity,
    delete_behaviour: AnchorDeleteBehaviour,
}

/// A stored anchor identity in an anchor pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnchorPoolAnchor(NonZeroUsize);

impl TextPosition for AnchorPoolAnchor {}

impl AnchorHandle for AnchorPoolAnchor {
    const START_SENTINEL: Self = Self(NonZeroUsize::new(usize::MAX - 1).unwrap());
    const END_SENTINEL: Self = Self(NonZeroUsize::MAX);
}

/// A coincident group at a byte position. Reacquire it after mutations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnchorPoolCoincidentAnchors(u32);

impl CoincidentAnchorsHandle for AnchorPoolCoincidentAnchors {}

impl<L: Default> AnchorPool<L> {
    /// Create an index for an external document with the supplied byte length and zero LF breaks.
    pub fn with_size(size: ByteSize) -> Self {
        Self {
            size: size.raw,
            anchors: VecPool::new(),
            lines: L::default(),
        }
    }
}

impl<L> AnchorPool<L> {
    /// Return the current document byte length.
    pub fn size(&self) -> ByteSize {
        ByteUnit::size(self.size)
    }

    /// Return the number of live stored anchors.
    pub fn anchor_count(&self) -> usize {
        self.anchors.len()
    }

    fn checked_span<P: TextPosition>(
        &self,
        base: P,
        offset: TextOffset<ByteUnit>,
    ) -> Result<ByteSpan, PositionError>
    where
        Self: PositionResolution<P, ByteUnit>,
    {
        let start = self.try_resolve_position(base)?;
        let end = start
            .checked_shift(offset)
            .ok_or(PositionError::OutOfBounds)?;
        let end = PositionResolution::<BytePosition, ByteUnit>::try_resolve_position(self, end)?;
        Ok(BoundsSpan::new(start, end))
    }
}

impl<L> AnchorPool<L> {
    fn replace_absolute(
        &mut self,
        span: ByteSpan,
        inserted: ByteSize,
        new_lines: &[u32],
    ) -> Result<(), EditError>
    where
        L: lines::LineMetadata,
    {
        let span = span.normalized();
        if span.end.raw > self.size {
            return Err(EditError::OutOfBounds);
        }
        self.size = (self.size - span.size().raw)
            .checked_add(inserted.raw)
            .ok_or(EditError::SizeOverflow)?;
        self.apply_validated_edit(span.start.raw, span.end.raw, inserted.raw, new_lines);
        Ok(())
    }

    fn replace_batch(
        &mut self,
        mut spans: Vec<(u32, u32)>,
        inserted: ByteSize,
        new_lines: &[u32],
    ) -> Result<(), EditError>
    where
        L: lines::LineMetadata,
    {
        spans.sort_unstable();
        let mut size = self.size;
        let mut right = size;
        for &(start, end) in spans.iter().rev() {
            if end > self.size {
                return Err(EditError::OutOfBounds);
            }
            if end > right {
                return Err(EditError::OverlappingEdits);
            }
            size = (size - (end - start))
                .checked_add(inserted.raw)
                .ok_or(EditError::SizeOverflow)?;
            right = start;
        }
        for (start, end) in spans.into_iter().rev() {
            self.apply_validated_edit(start, end, inserted.raw, new_lines);
        }
        self.size = size;
        Ok(())
    }

    fn apply_validated_edit(&mut self, start: u32, end: u32, inserted: u32, new_lines: &[u32])
    where
        L: lines::LineMetadata,
    {
        if start == end && inserted == 0 {
            return;
        }
        let edit = ChunkEdit::within(start..end, inserted);
        self.lines.replace(start, end, inserted, new_lines);
        let mut removed = Vec::new();
        for (id, entry) in self.anchors.iter_mut() {
            if let Some(position) =
                edit.relocate(entry.position, entry.affinity, entry.delete_behaviour)
            {
                entry.position = position;
            } else {
                removed.push(id);
            }
        }
        for id in removed {
            assert!(self.anchors.take(id).is_some());
        }
    }
}

impl<L: Default> Default for AnchorPool<L> {
    fn default() -> Self {
        Self::with_size(ByteUnit::size(0))
    }
}

impl<L> AnchorModel for AnchorPool<L> {
    type Anchor = AnchorPoolAnchor;
    type CoincidentAnchors = AnchorPoolCoincidentAnchors;
}

impl<L> TextLength<ByteUnit> for AnchorPool<L> {
    fn size_in(&self) -> ByteSize {
        self.size()
    }
}

impl<L> PositionResolution<BytePosition, ByteUnit> for AnchorPool<L> {
    fn try_resolve_position(&self, pos: BytePosition) -> Result<BytePosition, PositionError> {
        (pos.raw <= self.size)
            .then_some(pos)
            .ok_or(PositionError::OutOfBounds)
    }
}

impl<L> PositionResolution<AnchorPoolAnchor, ByteUnit> for AnchorPool<L> {
    fn try_resolve_position(
        &self,
        anchor: AnchorPoolAnchor,
    ) -> Result<BytePosition, PositionError> {
        match anchor {
            AnchorPoolAnchor::START_SENTINEL => Ok(ByteUnit::position(0)),
            AnchorPoolAnchor::END_SENTINEL => Ok(ByteUnit::position(self.size)),
            _ => self
                .anchors
                .get(anchor.0.get())
                .map(|entry| ByteUnit::position(entry.position))
                .ok_or(PositionError::InvalidHandle),
        }
    }
}

impl<L, P: TextPosition> PositionResolution<Extent<P, ByteUnit>, ByteUnit> for AnchorPool<L>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_resolve_position(
        &self,
        pos: Extent<P, ByteUnit>,
    ) -> Result<BytePosition, PositionError> {
        Ok(self.checked_span(pos.base, pos.offset)?.end)
    }
}

impl<L, P: TextPosition> SpanResolution<BoundsSpan<P>, ByteUnit> for AnchorPool<L>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_resolve_span(&self, span: BoundsSpan<P>) -> Result<ByteSpan, PositionError> {
        self.try_resolve_position_pair(span.start, span.end)
    }
}

impl<L, P: TextPosition> SpanResolution<Extent<P, ByteUnit>, ByteUnit> for AnchorPool<L>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_resolve_span(&self, span: Extent<P, ByteUnit>) -> Result<ByteSpan, PositionError> {
        self.checked_span(span.base, span.offset)
    }

    fn resolve_span_size(&self, span: Extent<P, ByteUnit>) -> ByteSize {
        span.size()
    }
}

impl<L, P: TextPosition> PositionOperations<P> for AnchorPool<L>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_compare_pos(&mut self, p1: P, p2: P) -> Result<Ordering, PositionError> {
        let bounds = self.try_resolve_position_pair(p1, p2)?;
        Ok(bounds.start.raw.cmp(&bounds.end.raw))
    }
}

impl<L, P: TextPosition> CreateAnchor<P> for AnchorPool<L>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_create_anchor(
        &mut self,
        pos: P,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<AnchorPoolAnchor, AnchorCreationError> {
        let position = self.try_resolve_position(pos)?.raw;
        let id = self.anchors.acquire(Entry {
            position,
            affinity,
            delete_behaviour,
        });
        if id >= AnchorPoolAnchor::START_SENTINEL.0.get() {
            assert!(self.anchors.take(id).is_some());
            return Err(AnchorCreationError::StorageLimit);
        }
        Ok(AnchorPoolAnchor(
            NonZeroUsize::new(id).expect("nonzero slab index"),
        ))
    }
}

impl<L, B: TextPositionBatch> BatchCreateAnchors<B> for AnchorPool<L> where
    Self: CreateAnchor<B::Member>
{
}

impl<L> DestroyAnchor for AnchorPool<L> {
    fn try_destroy_anchor(&mut self, anchor: AnchorPoolAnchor) -> Result<(), DestroyAnchorError> {
        self.anchors
            .take(anchor.0.get())
            .map(drop)
            .ok_or(DestroyAnchorError::InvalidHandle)
    }
}

impl<L, P: TextPosition> MoveAnchorTo<P> for AnchorPool<L>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_move_anchor_to(
        &mut self,
        handle: AnchorPoolAnchor,
        target: P,
    ) -> Result<(), MoveAnchorToError> {
        if matches!(
            handle,
            AnchorPoolAnchor::START_SENTINEL | AnchorPoolAnchor::END_SENTINEL
        ) {
            return Err(MoveAnchorToError::Sentinel);
        }
        let target = self
            .try_resolve_position(target)
            .map_err(MoveAnchorToError::Target)?;
        self.anchors
            .get_mut(handle.0.get())
            .ok_or(MoveAnchorToError::InvalidHandle)?
            .position = target.raw;
        Ok(())
    }
}

impl<L> MoveAnchorBy<ByteUnit> for AnchorPool<L> {
    fn try_move_anchor_by(
        &mut self,
        handle: AnchorPoolAnchor,
        offset: TextOffset<ByteUnit>,
    ) -> Result<(), MoveAnchorByError> {
        let base = self.try_resolve_position(handle)?;
        let target = ByteUnit::position(base.raw.saturating_add_signed(offset.raw).min(self.size));
        Ok(self.try_move_anchor_to(handle, target)?)
    }
}

impl<L> CoincidentAnchorAccess for AnchorPool<L> {
    fn try_coincident_anchors_of(
        &self,
        anchor: AnchorPoolAnchor,
    ) -> Result<AnchorPoolCoincidentAnchors, InvalidHandle> {
        self.anchors
            .get(anchor.0.get())
            .map(|entry| AnchorPoolCoincidentAnchors(entry.position))
            .ok_or(InvalidHandle)
    }

    fn try_coincident_anchors(
        &self,
        group: AnchorPoolCoincidentAnchors,
    ) -> Result<impl ExactSizeIterator<Item = AnchorPoolAnchor> + '_, InvalidHandle> {
        let anchors: Vec<_> = self
            .anchors
            .iter()
            .filter(|(_, entry)| entry.position == group.0)
            .map(|(id, _)| AnchorPoolAnchor(NonZeroUsize::new(id).expect("nonzero slab index")))
            .collect();
        if anchors.is_empty() {
            return Err(InvalidHandle);
        }
        Ok(anchors.into_iter())
    }
}

impl<L: lines::LineMetadata, P: TextPosition> StructuralEditModel<P, ByteUnit> for AnchorPool<L>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_apply_structural_edit(
        &mut self,
        edit: StructuralEdit<P, ByteUnit>,
    ) -> Result<(), StructuralOffsetEditError> {
        L::validate(edit.new_size.raw, &edit.new_lines)?;
        let span = self.checked_span(edit.base, edit.offset)?;
        self.replace_absolute(span, edit.new_size, &edit.new_lines)
            .map_err(Into::into)
    }

    fn try_apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, ByteUnit>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        L::validate(edit.new_size.raw, &edit.new_lines)?;
        let mut spans = Vec::with_capacity(edit.positions.len() as usize);
        for index in 0..edit.positions.len() {
            let span = self
                .checked_span(edit.positions.get(index), edit.offset)?
                .normalized();
            spans.push((span.start.raw, span.end.raw));
        }
        self.replace_batch(spans, edit.new_size, &edit.new_lines)
            .map_err(Into::into)
    }
}

impl<L: lines::LineMetadata> StructuralSpanEdit<ByteUnit> for AnchorPool<L> {
    fn try_replace_span(
        &mut self,
        span: ByteSpan,
        inserted: ByteSize,
    ) -> Result<(), StructuralEditError> {
        self.replace_absolute(span, inserted, &[])
            .map_err(span_edit_error)
    }

    fn try_batch_replace_spans(
        &mut self,
        spans: &impl TextSpanBatch<Member = ByteSpan>,
        inserted: ByteSize,
    ) -> Result<(), BatchStructuralEditError> {
        let spans = (0..spans.len())
            .map(|index| {
                let span = spans.get(index).normalized();
                (span.start.raw, span.end.raw)
            })
            .collect();
        self.replace_batch(spans, inserted, &[])
            .map_err(|error| match error {
                EditError::OverlappingEdits => BatchStructuralEditError::OverlappingEdits,
                error => BatchStructuralEditError::Edit(span_edit_error(error)),
            })
    }
}

fn span_edit_error(error: EditError) -> StructuralEditError {
    match error {
        EditError::OutOfBounds => StructuralEditError::OutOfBounds,
        EditError::SizeOverflow => StructuralEditError::SizeOverflow,
        _ => unreachable!("unexpected AnchorPool span edit error: {error}"),
    }
}
