//! Anchors over a sequence of fixed-identity chunks indexed by a fixed-size tree.

mod lines;

pub use lines::AnchorFenwickChunk2D;
mod storage;

use std::{cmp, collections::HashMap, ops::Range};
use unyk::collections::SmallVec;

use crate::model::{
    AbsolutePosition, AnchorCreationError, BatchStructuralOffsetEditError, BoundsSpan,
    DestroyAnchorError, Extent, InvalidHandle, PositionError, StructuralOffsetEditError,
    TextOffset, TextPosition, TextPositionBatch, TextSize, TextSpanBatch,
    anchor::{
        AnchorAffinity, AnchorDeleteBehaviour, AnchorHandle, AnchorModel, BatchCreateAnchors,
        BatchStructuralEditError, CoincidentAnchorAccess, CoincidentAnchorsHandle, CreateAnchor,
        DestroyAnchor, MoveAnchorBy, MoveAnchorByError, MoveAnchorTo, MoveAnchorToError,
        PositionOperations, PositionResolution, SpanResolution, StructuralEditError,
        StructuralEditModel, StructuralSpanEdit,
    },
    unit::{ByteUnit, TextUnit},
};

pub use super::payloads::FenwickPayload as AnchorFenwickChunk;
use super::{
    payloads::{is_split, locate_with_prefix, replace_parts_with},
    slots::{FenwickSlots, SlotStorage, SlotSummary, SumTreeSlots},
};
use crate::{fenwick::FenwickChunk, sumtree::Segment};
use std::marker::PhantomData;
pub(super) use storage::PackedAnchors;
use storage::{Entry, LocalAnchor};

type Position = AbsolutePosition<ByteUnit>;
type Size = TextSize<ByteUnit>;
type Bounds = BoundsSpan<Position>;

/// Anchors attached to fixed-identity chunks.
///
/// Discard the model if a chunk mutation panics and unwinds.
///
/// The chunk count is fixed at construction. Each chunk retains its identity
/// and can grow, shrink, or become empty. Its payload can split into
/// smaller pieces inside that slot.
/// A fixed-size index tracks their sizes. Edits visit only intersecting chunks,
/// while anchor resolution reads the owning child and its prefix offset.
/// At a seam, Before anchors are stored on the left and After anchors on
/// the right. Inserting at the seam grows the left chunk.
/// Covered anchors are destroyed or collapsed according to their creation policy.
pub struct ChunkedAnchors<C, I> {
    pub(super) chunks: I,
    payload: PhantomData<C>,
    size: u32,
    // Public handles keep their original slot. Only anchors that cross slots
    // on collapse have a forwarding entry, with a reverse lookup for enumeration.
    forwarded: HashMap<Anchor, Anchor>,
    origins: HashMap<Anchor, Anchor>,
}

/// Anchors attached to fixed-identity Fenwick chunks.
pub type AnchorFenwick<C> = ChunkedAnchors<C, FenwickSlots<C, PackedAnchors>>;
/// Anchors attached to fixed-depth SumTree leaf slots.
pub type AnchoredFixedSumTree<C> = ChunkedAnchors<C, SumTreeSlots<C, PackedAnchors>>;
/// A fixed-depth SumTree for byte anchors over external text.
pub type FixedSumTreeAnchor1D = AnchoredFixedSumTree<AnchorFenwickChunk1D>;
/// A fixed-depth SumTree for byte anchors and LF offsets over external text.
pub type FixedSumTreeAnchor2D = AnchoredFixedSumTree<AnchorFenwickChunk2D>;

/// A byte anchor index with length-only chunks.
pub type AnchorFenwick1D = AnchorFenwick<AnchorFenwickChunk1D>;
/// A byte anchor index with chunk-local LF offsets.
pub type AnchorFenwick2D = AnchorFenwick<AnchorFenwickChunk2D>;

/// Length-only payload for [`AnchorFenwick1D`].
pub struct AnchorFenwickChunk1D(u32);

impl FenwickChunk for AnchorFenwickChunk1D {
    type Summary = u32;

    fn summary(&self) -> u32 {
        self.0
    }
}

impl AnchorFenwickChunk for AnchorFenwickChunk1D {
    fn byte_count(summary: &u32) -> u32 {
        *summary
    }

    fn replace_bytes(&mut self, range: Range<u32>, replacement: Option<&Self>) {
        self.0 = self.0 - (range.end - range.start) + replacement.map_or(0, |chunk| chunk.0);
    }
}

impl Segment for AnchorFenwickChunk1D {
    type Summary = SlotSummary<Self>;

    fn summary(&self) -> Self::Summary {
        SlotSummary(self.0)
    }
}

/// A stable local handle and its owning chunk. Handles belong to the model
/// that created them. A child may reuse a released local identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Anchor {
    chunk: u32,
    local: LocalAnchor,
}

impl TextPosition for Anchor {}

impl AnchorHandle for Anchor {
    const START_SENTINEL: Self = Self {
        chunk: 0,
        local: LocalAnchor::START_SENTINEL,
    };
    const END_SENTINEL: Self = Self {
        chunk: 0,
        local: LocalAnchor::END_SENTINEL,
    };
}

/// A coincident group at a document coordinate. Reacquire after an edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CoincidentAnchors(u32);

impl CoincidentAnchorsHandle for CoincidentAnchors {}

/// An input to a checked operation could not be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    OutOfBounds,
    SizeOverflow,
    OverlappingEdits,
    InvalidHandle,
    InvalidSplit,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::SizeOverflow => "text size overflow",
            Self::OverlappingEdits => "batch selections overlap",
            Self::InvalidHandle => "invalid anchor handle",
            Self::InvalidSplit => "invalid chunk split position",
        })
    }
}

impl std::error::Error for EditError {}

impl From<EditError> for crate::backends::BackendEditError {
    fn from(error: EditError) -> Self {
        match error {
            EditError::OutOfBounds => Self::OutOfBounds,
            EditError::SizeOverflow => Self::SizeOverflow,
            EditError::OverlappingEdits => Self::OverlappingEdits,
            EditError::InvalidHandle => Self::InvalidHandle,
            EditError::InvalidSplit => Self::InvalidSplit,
        }
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> crate::model::TextLength<ByteUnit>
    for ChunkedAnchors<C, I>
{
    fn size_in(&self) -> Size {
        self.size()
    }
}

impl<I: SlotStorage<AnchorFenwickChunk1D, PackedAnchors>> StructuralSpanEdit<ByteUnit>
    for ChunkedAnchors<AnchorFenwickChunk1D, I>
{
    fn try_replace_span(
        &mut self,
        span: Bounds,
        inserted: Size,
    ) -> Result<(), StructuralEditError> {
        self.try_replace_bounds(span, inserted)
            .map_err(structural_edit_error)
    }

    fn try_batch_replace_spans(
        &mut self,
        spans: &impl TextSpanBatch<Member = Bounds>,
        inserted: Size,
    ) -> Result<(), BatchStructuralEditError> {
        self.try_batch_replace(spans, inserted)
            .map_err(|error| match error {
                EditError::OverlappingEdits => BatchStructuralEditError::OverlappingEdits,
                error => BatchStructuralEditError::Edit(structural_edit_error(error)),
            })
    }
}

fn structural_edit_error(error: EditError) -> StructuralEditError {
    match error {
        EditError::OutOfBounds => StructuralEditError::OutOfBounds,
        EditError::SizeOverflow => StructuralEditError::SizeOverflow,
        _ => unreachable!("unexpected error from an absolute length-only edit: {error}"),
    }
}

impl<I: SlotStorage<AnchorFenwickChunk1D, PackedAnchors>> ChunkedAnchors<AnchorFenwickChunk1D, I> {
    /// Partition `size` bytes into chunks of at most `initial_chunk_size`.
    /// Even an empty document has one chunk.
    ///
    /// # Panics
    ///
    /// Panics if `initial_chunk_size` is zero.
    pub fn with_size(size: Size, initial_chunk_size: Size) -> Self {
        Self::with_storage(size, initial_chunk_size, |range| {
            AnchorFenwickChunk1D(range.end - range.start)
        })
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> ChunkedAnchors<C, I> {
    /// Index a nonempty sequence of payloads in document order.
    ///
    /// Use one empty payload to represent an empty document. Panics if there
    /// are no chunks or if their total summary cannot be represented.
    pub fn from_chunks(chunks: impl IntoIterator<Item = C>) -> Self {
        let chunks = I::new(chunks, PackedAnchors::new);
        assert!(
            chunks.len() != 0,
            "anchor index requires at least one chunk"
        );
        assert!(
            u32::try_from(chunks.len()).is_ok(),
            "too many anchor chunks"
        );
        let size = C::byte_count(&chunks.prefix(chunks.len()));
        Self {
            chunks,
            payload: PhantomData,
            size,
            forwarded: HashMap::new(),
            origins: HashMap::new(),
        }
    }

    fn with_storage(
        size: Size,
        initial_chunk_size: Size,
        mut build_chunk: impl FnMut(Range<u32>) -> C,
    ) -> Self {
        let size = size.raw;
        let initial_chunk_size = initial_chunk_size.raw;
        assert!(
            initial_chunk_size != 0,
            "initial chunk size must be nonzero"
        );
        let count = size.div_ceil(initial_chunk_size).max(1);
        Self::from_chunks((0..count).map(|i| {
            let start = i * initial_chunk_size;
            build_chunk(start..start.saturating_add(initial_chunk_size).min(size))
        }))
    }

    /// Borrow the payload pieces in document order, across all Fenwick slots.
    pub fn chunks(&self) -> impl Iterator<Item = &C> {
        (1..=self.chunk_count()).flat_map(|index| self.chunk(index).unwrap())
    }

    /// Borrow the ordered payload pieces in one one-based Fenwick slot.
    pub fn chunk(&self, index: usize) -> Option<&[C]> {
        self.chunks.parts(index)
    }

    pub(in crate::backends::fenwick) fn locate_payload_by(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&C::Summary) -> u32,
    ) -> (&C, C::Summary) {
        let (slot, prefix) = self.chunks.locate_with_prefix(at, strict, &measure);
        locate_with_prefix(
            self.chunk(slot).unwrap(),
            at - measure(&prefix),
            strict,
            &measure,
            prefix,
        )
    }

    /// Return the combined summary of chunks 1 through `index`.
    pub fn chunk_prefix(&self, index: usize) -> C::Summary {
        self.chunks.prefix(index)
    }

    /// Look up a one-based chunk index and its preceding prefix in the
    /// supplied additive measure.
    ///
    /// Returns the first matching slot, or the last slot when none match.
    pub fn locate_by(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&C::Summary) -> u32,
    ) -> (usize, u32) {
        self.chunks.locate(at, strict, measure)
    }

    fn locate_byte(&self, at: u32, strict: bool) -> (usize, u32) {
        self.locate_by(at, strict, C::byte_count)
    }

    fn byte_prefix(&self, i: usize) -> u32 {
        C::byte_count(&self.chunk_prefix(i))
    }

    /// Document size in bytes.
    #[inline]
    pub fn size(&self) -> Size {
        Size::new(self.size)
    }

    /// The number of partitions, including empty ones.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn try_create_anchor(
        &mut self,
        position: Position,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, EditError> {
        let site = self.anchor_site(position, affinity)?;
        Ok(self.create_anchor_at(site, affinity, delete_behaviour))
    }

    fn anchor_site(
        &self,
        position: Position,
        affinity: AnchorAffinity,
    ) -> Result<(usize, u32), EditError> {
        if position.raw > self.size {
            return Err(EditError::OutOfBounds);
        }
        let (chunk, base) = self.locate_byte(position.raw, affinity == AnchorAffinity::After);
        let local = position.raw - base;
        if !is_split(self.chunk(chunk).unwrap(), local) {
            return Err(EditError::InvalidSplit);
        }
        Ok((chunk, local))
    }

    fn create_anchor_at(
        &mut self,
        (chunk, byte): (usize, u32),
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        let local = self
            .chunks
            .metadata_mut(chunk)
            .allocate(byte, affinity, delete_behaviour);
        Anchor {
            chunk: chunk as u32,
            local,
        }
    }

    #[inline]
    pub fn try_resolve_anchor(&self, anchor: Anchor) -> Result<Position, EditError> {
        if anchor.chunk == 0 {
            return match anchor.local {
                local if local == LocalAnchor::START_SENTINEL => Ok(Position::new(0)),
                local if local == LocalAnchor::END_SENTINEL => Ok(Position::new(self.size)),
                _ => Err(EditError::InvalidHandle),
            };
        }
        let anchor = self.physical_anchor(anchor);
        let local = self.physical_entry(anchor)?.position;
        Ok(Position::new(
            self.byte_prefix((anchor.chunk - 1) as usize) + local,
        ))
    }

    #[inline]
    fn physical_anchor(&self, anchor: Anchor) -> Anchor {
        self.forwarded.get(&anchor).copied().unwrap_or(anchor)
    }

    fn public_anchor(&self, physical: Anchor) -> Anchor {
        self.origins.get(&physical).copied().unwrap_or(physical)
    }

    fn move_anchor(&mut self, physical: Anchor, entry: Entry, slot: usize, byte: u32) {
        let origin = self.public_anchor(physical);
        if origin != physical {
            self.origins.remove(&physical);
            self.chunks
                .metadata_mut(physical.chunk as usize)
                .release_reserved(physical.local);
        }
        let moved = self.create_anchor_at((slot, byte), entry.affinity, entry.delete_behaviour);
        self.forwarded.insert(origin, moved);
        self.origins.insert(moved, origin);
    }

    fn forget_physical_anchor(&mut self, physical: Anchor) {
        if let Some(origin) = self.origins.remove(&physical) {
            self.forwarded.remove(&origin);
            self.chunks
                .metadata_mut(origin.chunk as usize)
                .release_reserved(origin.local);
        }
    }

    fn move_anchor_to_byte(&mut self, handle: Anchor, target: Position) -> Result<(), EditError> {
        let physical = self.physical_anchor(handle);
        let affinity = self.physical_entry(physical)?.affinity;
        let (slot, byte) = self.anchor_site(target, affinity)?;
        let source = physical.chunk as usize;
        if source == slot {
            self.chunks
                .metadata_mut(source)
                .set_position(physical.local, byte);
        } else {
            let entry = self
                .chunks
                .metadata_mut(source)
                .remove_and_reserve(physical.local);
            self.move_anchor(physical, entry, slot, byte);
        }
        Ok(())
    }

    #[inline]
    fn entry(&self, anchor: Anchor) -> Result<&Entry, EditError> {
        self.physical_entry(self.physical_anchor(anchor))
    }

    #[inline]
    fn physical_entry(&self, anchor: Anchor) -> Result<&Entry, EditError> {
        self.chunks
            .metadata(anchor.chunk as usize)
            .ok_or(EditError::InvalidHandle)?
            .entry(anchor.local)
            .map_err(|_| EditError::InvalidHandle)
    }

    pub fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), EditError> {
        self.entry(anchor)?;
        let physical = self.physical_anchor(anchor);
        self.chunks
            .metadata_mut(physical.chunk as usize)
            .remove(physical.local);
        self.forget_physical_anchor(physical);
        Ok(())
    }
}

impl<I: SlotStorage<AnchorFenwickChunk1D, PackedAnchors>> ChunkedAnchors<AnchorFenwickChunk1D, I> {
    pub fn insert<P: TextPosition>(&mut self, at: P, inserted: Size)
    where
        Self: PositionResolution<P, ByteUnit>,
    {
        let at = self.resolve_position(at);
        self.try_replace_bounds(BoundsSpan::at(at), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub fn delete_span<S>(&mut self, span: S)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        self.replace_span(span, Size::new(0));
    }

    pub fn replace_span<S>(&mut self, span: S, inserted: Size)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        self.try_replace_bounds(self.resolve_span(span), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Replace the normalized range. Invalid input leaves the model unchanged.
    pub fn try_replace_bounds(&mut self, bounds: Bounds, inserted: Size) -> Result<(), EditError> {
        let (start, end) = self.checked_bounds(bounds, inserted.raw)?;
        self.replace_valid(start, end, inserted.raw);
        Ok(())
    }

    /// Replace disjoint ranges expressed in the original coordinate space.
    /// Touching ranges and repeated insertions are allowed.
    pub fn try_batch_replace<B: TextSpanBatch<Member = Bounds>>(
        &mut self,
        bounds: &B,
        inserted: Size,
    ) -> Result<(), EditError> {
        self.replace_batch(
            (0..bounds.len())
                .map(|i| normalized(bounds.get(i)))
                .collect(),
            inserted,
        )
    }

    fn replace_batch(
        &mut self,
        mut edits: Vec<(u32, u32)>,
        inserted: Size,
    ) -> Result<(), EditError> {
        let size = self.validate_batch(&mut edits, inserted.raw)?;
        if self.try_local_insert_batch(&edits, inserted.raw, size) {
            return Ok(());
        }
        for (start, end) in edits.into_iter().rev() {
            self.replace_valid(start, end, inserted.raw);
        }
        Ok(())
    }

    // Conservative fast path: all insertions lie strictly inside one chunk.
    // No deletion; chunk seams use the original path.
    fn try_local_insert_batch(
        &mut self,
        edits: &[(u32, u32)],
        inserted: u32,
        final_size: u32,
    ) -> bool {
        if edits.len() < 2 || inserted == 0 || edits.iter().any(|(a, b)| a != b) {
            return false;
        }
        let (chunk, base) = self.locate_byte(edits[0].0, false);
        let old_size = self.chunks.summary(chunk);
        if edits[0].0 <= base || edits.last().unwrap().0 >= base + old_size {
            return false;
        }
        self.chunks.metadata_mut(chunk).relocate(
            |entry| {
                let local = entry.position;
                let affinity = entry.affinity;
                let absolute = base + local;
                let count = edits.partition_point(|&(at, _)| {
                    at < absolute || (at == absolute && affinity == AnchorAffinity::After)
                });
                Some(local + inserted * count as u32)
            },
            |_| unreachable!("insertion cannot remove anchors"),
        );
        self.chunks.replace(
            chunk,
            0..0,
            Some(&AnchorFenwickChunk1D(final_size - self.size)),
        );
        self.size = final_size;
        true
    }

    fn replace_batch_ordered_unchecked(
        &mut self,
        edits: Vec<(u32, u32)>,
        inserted: Size,
    ) -> Result<(), EditError> {
        let mut size = self.size;
        for &(start, end) in edits.iter().rev() {
            if end > self.size {
                return Err(EditError::OutOfBounds);
            }
            let removed = end.checked_sub(start).ok_or(EditError::OutOfBounds)?;
            size = size
                .checked_sub(removed)
                .and_then(|size| size.checked_add(inserted.raw))
                .ok_or(EditError::SizeOverflow)?;
        }
        if self.try_local_insert_batch(&edits, inserted.raw, size) {
            return Ok(());
        }
        for (start, end) in edits.into_iter().rev() {
            self.replace_valid(start, end, inserted.raw);
        }
        Ok(())
    }

    fn replace_valid(&mut self, start: u32, end: u32, inserted: u32) {
        self.replace_valid_chunk(start, end, &AnchorFenwickChunk1D(inserted));
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> ChunkedAnchors<C, I> {
    fn checked_bounds(&self, bounds: Bounds, inserted: u32) -> Result<(u32, u32), EditError> {
        let (start, end) = normalized(bounds);
        if end > self.size {
            return Err(EditError::OutOfBounds);
        }
        (self.size - (end - start))
            .checked_add(inserted)
            .ok_or(EditError::SizeOverflow)?;
        Ok((start, end))
    }

    pub(super) fn validate_batch(
        &self,
        edits: &mut [(u32, u32)],
        inserted: u32,
    ) -> Result<u32, EditError> {
        super::validate_batch(self.size, edits, inserted)
    }

    /// Replace normalized byte bounds with a chunk payload.
    ///
    /// The replacement goes in the first affected chunk. Later affected
    /// chunks lose only their selected bytes and retain their identities.
    pub fn try_replace_chunk_content(
        &mut self,
        bounds: Bounds,
        replacement: &C,
    ) -> Result<(), EditError> {
        let (start, end) = self.checked_bounds(bounds, C::byte_count(&replacement.summary()))?;
        for at in [start, end] {
            let (index, base) = self.locate_byte(at, false);
            if !is_split(self.chunk(index).unwrap(), at - base) {
                return Err(EditError::InvalidSplit);
            }
        }
        self.replace_valid_chunk(start, end, replacement);
        Ok(())
    }

    pub(super) fn replace_valid_chunk(&mut self, start: u32, end: u32, replacement: &C) {
        let inserted = C::byte_count(&replacement.summary());
        if start == end && inserted == 0 {
            return;
        }
        let changes = super::slot_edits(
            start..end,
            inserted,
            |at, strict| self.locate_byte(at, strict),
            |index| C::byte_count(&self.chunks.summary(index)),
        );
        self.apply_slot_edits(changes, |part, range, first| {
            part.replace_bytes(range, first.then_some(replacement));
            Vec::new()
        });
    }

    pub(in crate::backends::fenwick) fn slot_size(&self, index: usize) -> u32 {
        C::byte_count(&self.chunks.summary(index))
    }

    pub(super) fn apply_slot_edits(
        &mut self,
        changes: super::SlotEdits,
        replace: impl Fn(&mut C, Range<u32>, bool) -> Vec<C>,
    ) {
        if changes.range.is_empty() && changes.inserted == 0 {
            return;
        }
        let mut moved = SmallVec::<(Anchor, Entry), 4>::new();
        let mut removed = SmallVec::<Anchor, 4>::new();
        let origins = &self.origins;
        let mut chunk_end = changes.chunk_end;
        for index in (changes.first..=changes.last).rev() {
            let old_size = C::byte_count(&self.chunks.summary(index));
            let edit = changes.edit(index, &mut chunk_end, old_size);
            let crosses_slot = |entry: &Entry| {
                index != changes.first
                    && entry.delete_behaviour == AnchorDeleteBehaviour::Collapse
                    && entry.affinity == AnchorAffinity::Before
                    && edit.covers(entry.position, entry.affinity)
            };
            self.chunks.metadata_mut(index).relocate(
                |entry| {
                    if crosses_slot(entry) {
                        None
                    } else {
                        edit.relocate(entry.position, entry.affinity, entry.delete_behaviour)
                    }
                },
                |entry| {
                    let physical = Anchor {
                        chunk: index as u32,
                        local: entry.anchor,
                    };
                    if crosses_slot(&entry) {
                        moved.push((physical, entry));
                        true
                    } else {
                        if origins.contains_key(&physical) {
                            removed.push(physical);
                        }
                        false
                    }
                },
            );
            self.chunks.update(index, |parts, summary| {
                replace_parts_with(
                    parts,
                    summary,
                    edit.start..edit.end,
                    edit.inserted,
                    |part, range, first| replace(part, range, index == changes.first && first),
                );
            });
        }
        for physical in removed {
            self.forget_physical_anchor(physical);
        }
        if !moved.is_empty() {
            let byte = changes.range.start - self.byte_prefix(changes.first - 1);
            for (physical, entry) in moved {
                self.move_anchor(physical, entry, changes.first, byte);
            }
        }
        self.size = self.size - (changes.range.end - changes.range.start) + changes.inserted;
    }

    pub(super) fn apply_local_batch(
        &mut self,
        index: usize,
        base: u32,
        edits: &[(u32, u32)],
        inserted: u32,
        replace: impl Fn(&mut C, Range<u32>, bool) -> Vec<C>,
    ) {
        let mut shift = 0_i64;
        let mut moves = SmallVec::<_, 8>::new();
        for &(start, end) in edits {
            shift += i64::from(inserted) - i64::from(end - start);
            moves.push((start - base, end - base, shift));
        }
        let origins = &self.origins;
        let mut removed = SmallVec::<Anchor, 4>::new();
        self.chunks.metadata_mut(index).relocate(
            |entry| {
                let position = entry.position;
                let after = entry.affinity == AnchorAffinity::After;
                let count = moves.partition_point(|&(start, _, _)| {
                    start < position || (start == position && after)
                });
                let Some(&(start, end, shift)) = count.checked_sub(1).and_then(|i| moves.get(i))
                else {
                    return Some(position);
                };
                if start != end && (position < end || (position == end && !after)) {
                    match entry.delete_behaviour {
                        AnchorDeleteBehaviour::Destroy => None,
                        AnchorDeleteBehaviour::Collapse if after => {
                            Some((i64::from(end) + shift) as u32)
                        }
                        AnchorDeleteBehaviour::Collapse => {
                            let mut first = count - 1;
                            while first != 0 {
                                let (start, end, _) = moves[first - 1];
                                if start == end || end != moves[first].0 {
                                    break;
                                }
                                first -= 1;
                            }
                            let previous = first.checked_sub(1).map_or(0, |i| moves[i].2);
                            Some((i64::from(moves[first].0) + previous) as u32)
                        }
                    }
                } else {
                    Some((i64::from(position) + shift) as u32)
                }
            },
            |entry| {
                let physical = Anchor {
                    chunk: index as u32,
                    local: entry.anchor,
                };
                if origins.contains_key(&physical) {
                    removed.push(physical);
                }
                false
            },
        );
        for physical in removed {
            self.forget_physical_anchor(physical);
        }
        self.chunks.update(index, |parts, summary| {
            for &(start, end) in edits.iter().rev() {
                replace_parts_with(parts, summary, start - base..end - base, inserted, &replace);
            }
        });
        self.size = (i64::from(self.size) + shift) as u32;
    }
}

fn normalized(bounds: Bounds) -> (u32, u32) {
    let bounds = bounds.normalized();
    (bounds.start.raw, bounds.end.raw)
}

fn offset_span(start: Position, offset: TextOffset<ByteUnit>) -> Bounds {
    let end = start
        .checked_shift(offset)
        .expect("selection is out of bounds");
    BoundsSpan::new(start, end)
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> AnchorModel for ChunkedAnchors<C, I> {
    type Anchor = Anchor;
    type CoincidentAnchors = CoincidentAnchors;
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> PositionResolution<Anchor, ByteUnit>
    for ChunkedAnchors<C, I>
{
    #[inline]
    fn try_resolve_position(&self, anchor: Anchor) -> Result<Position, PositionError> {
        self.try_resolve_anchor(anchor)
            .map_err(|error| crate::backends::BackendEditError::from(error).into())
    }

    fn resolve_position(&self, anchor: Anchor) -> Position {
        self.try_resolve_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> PositionResolution<Position, ByteUnit>
    for ChunkedAnchors<C, I>
{
    fn try_resolve_position(&self, position: Position) -> Result<Position, PositionError> {
        (position.raw <= self.size)
            .then_some(position)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, position: Position) -> Position {
        assert!(position.raw <= self.size, "position is out of bounds");
        position
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>, P: TextPosition>
    PositionResolution<Extent<P, ByteUnit>, ByteUnit> for ChunkedAnchors<C, I>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_resolve_position(
        &self,
        position: Extent<P, ByteUnit>,
    ) -> Result<Position, PositionError> {
        self.try_resolve_position(position.base)?
            .checked_shift(position.offset)
            .filter(|at| at.raw <= self.size)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, position: Extent<P, ByteUnit>) -> Position {
        let base = self.resolve_position(position.base);
        let at = base
            .checked_shift(position.offset)
            .expect("position is out of bounds");
        assert!(at.raw <= self.size, "position is out of bounds");
        at
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>, P: TextPosition> PositionOperations<P>
    for ChunkedAnchors<C, I>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_compare_pos(&mut self, a: P, b: P) -> Result<cmp::Ordering, PositionError> {
        Ok(self
            .try_resolve_position(a)?
            .raw
            .cmp(&self.try_resolve_position(b)?.raw))
    }

    fn compare_pos(&mut self, a: P, b: P) -> cmp::Ordering {
        self.resolve_position(a)
            .raw
            .cmp(&self.resolve_position(b).raw)
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>, P: TextPosition> CreateAnchor<P>
    for ChunkedAnchors<C, I>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_create_anchor(
        &mut self,
        position: P,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, AnchorCreationError> {
        let position = self.try_resolve_position(position)?;
        self.try_create_anchor(position, affinity, delete_behaviour)
            .map_err(|error| crate::backends::BackendEditError::from(error).into())
    }

    fn create_anchor(
        &mut self,
        position: P,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        self.try_create_anchor(self.resolve_position(position), affinity, delete_behaviour)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>, B: TextPositionBatch>
    BatchCreateAnchors<B> for ChunkedAnchors<C, I>
where
    Self: CreateAnchor<B::Member>,
{
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> DestroyAnchor
    for ChunkedAnchors<C, I>
{
    fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), DestroyAnchorError> {
        self.try_destroy_anchor(anchor)
            .map_err(|error| crate::backends::BackendEditError::from(error).into())
    }

    fn destroy_anchor(&mut self, anchor: Anchor) {
        self.try_destroy_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>, P: TextPosition> MoveAnchorTo<P>
    for ChunkedAnchors<C, I>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_move_anchor_to(&mut self, handle: Anchor, target: P) -> Result<(), MoveAnchorToError> {
        if matches!(handle, Anchor::START_SENTINEL | Anchor::END_SENTINEL) {
            return Err(MoveAnchorToError::Sentinel);
        }
        let target = self
            .try_resolve_position(target)
            .map_err(MoveAnchorToError::Target)?;
        self.move_anchor_to_byte(handle, target)
            .map_err(|error| match error {
                EditError::InvalidHandle => MoveAnchorToError::InvalidHandle,
                error => {
                    MoveAnchorToError::Target(crate::backends::BackendEditError::from(error).into())
                }
            })
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>, U: TextUnit> MoveAnchorBy<U>
    for ChunkedAnchors<C, I>
where
    Self: PositionResolution<AbsolutePosition<U>, ByteUnit>
        + PositionResolution<Anchor, U>
        + crate::model::TextLength<U>,
{
    fn try_move_anchor_by(
        &mut self,
        handle: Anchor,
        offset: TextOffset<U>,
    ) -> Result<(), MoveAnchorByError> {
        if matches!(handle, Anchor::START_SENTINEL | Anchor::END_SENTINEL) {
            return Err(MoveAnchorByError::Sentinel);
        }
        let at = <Self as PositionResolution<Anchor, U>>::try_resolve_position(self, handle)?;
        let size = <Self as crate::model::TextLength<U>>::size_in(self).raw;
        let target = AbsolutePosition::<U>::new(at.raw.saturating_add_signed(offset.raw).min(size));
        Ok(self.try_move_anchor_to(handle, target)?)
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>, P: TextPosition>
    SpanResolution<BoundsSpan<P>, ByteUnit> for ChunkedAnchors<C, I>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_resolve_span(&self, span: BoundsSpan<P>) -> Result<Bounds, PositionError> {
        self.try_resolve_position_pair(span.start, span.end)
    }

    fn resolve_span(&self, span: BoundsSpan<P>) -> Bounds {
        self.resolve_position_pair(span.start, span.end)
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> CoincidentAnchorAccess
    for ChunkedAnchors<C, I>
{
    fn try_coincident_anchors_of(
        &self,
        anchor: Anchor,
    ) -> Result<CoincidentAnchors, InvalidHandle> {
        if anchor.chunk == 0 {
            return Err(InvalidHandle);
        }
        Ok(CoincidentAnchors(
            self.try_resolve_anchor(anchor)
                .map_err(|_| InvalidHandle)?
                .raw,
        ))
    }

    fn coincident_anchors_of(&self, anchor: Anchor) -> CoincidentAnchors {
        assert!(anchor.chunk != 0, "expected a stored anchor");
        CoincidentAnchors(self.resolve_position(anchor).raw)
    }

    fn try_coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> Result<impl ExactSizeIterator<Item = Anchor> + '_, InvalidHandle> {
        if group.0 > self.size {
            return Err(InvalidHandle);
        }
        Ok(self.coincident_anchors_in_bounds(group.0))
    }

    fn coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> impl ExactSizeIterator<Item = Anchor> + '_ {
        if group.0 > self.size {
            return Vec::new().into_iter();
        }
        self.coincident_anchors_in_bounds(group.0)
    }
}

impl<C: AnchorFenwickChunk, I: SlotStorage<C, PackedAnchors>> ChunkedAnchors<C, I> {
    fn coincident_anchors_in_bounds(&self, at: u32) -> std::vec::IntoIter<Anchor> {
        let mut anchors = Vec::new();
        let (first, mut base) = self.locate_byte(at, false);
        let (last, _) = self.locate_byte(at, true);
        for chunk in first..=last {
            for entry in self.chunks.metadata(chunk).unwrap().entries() {
                if entry.position == at - base {
                    anchors.push(self.public_anchor(Anchor {
                        chunk: chunk as u32,
                        local: entry.anchor,
                    }));
                }
            }
            base += C::byte_count(&self.chunks.summary(chunk));
        }
        anchors.into_iter()
    }
}

impl<I: SlotStorage<AnchorFenwickChunk1D, PackedAnchors>, P: TextPosition>
    StructuralEditModel<P, ByteUnit> for ChunkedAnchors<AnchorFenwickChunk1D, I>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_apply_structural_edit(
        &mut self,
        edit: crate::model::StructuralEdit<P, ByteUnit>,
    ) -> Result<(), StructuralOffsetEditError> {
        let crate::model::StructuralEdit {
            base: pos,
            offset,
            new_size,
            ..
        } = edit;
        let inserted = new_size;
        let at = self.try_resolve_position(pos)?;
        let end = at.checked_shift(offset).ok_or(PositionError::OutOfBounds)?;
        self.try_replace_bounds(BoundsSpan::new(at, end), inserted)
            .map_err(|error| crate::backends::BackendEditError::from(error).into())
    }

    fn apply_edit(&mut self, pos: P, offset: TextOffset<ByteUnit>, inserted: Size) {
        self.try_replace_bounds(offset_span(self.resolve_position(pos), offset), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    fn try_apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: crate::model::StructuralEditBatch<'_, B, ByteUnit>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        let crate::model::StructuralEditBatch {
            positions,
            offset,
            new_size,
            ..
        } = edit;
        let inserted = new_size;
        let mut edits = Vec::with_capacity(positions.len() as usize);
        for i in 0..positions.len() {
            let at = self.try_resolve_position(positions.get(i))?;
            let end = at.checked_shift(offset).ok_or(PositionError::OutOfBounds)?;
            edits.push(normalized(BoundsSpan::new(at, end)));
        }
        self.replace_batch(edits, inserted)
            .map_err(|error| crate::backends::BackendEditError::from(error).into())
    }

    unsafe fn try_apply_structural_batch_unchecked<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: crate::model::StructuralEditBatch<'_, B, ByteUnit>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        let mut edits = Vec::with_capacity(edit.positions.len() as usize);
        for i in 0..edit.positions.len() {
            let at = self.try_resolve_position(edit.positions.get(i))?;
            let end = at
                .checked_shift(edit.offset)
                .ok_or(PositionError::OutOfBounds)?;
            edits.push(normalized(BoundsSpan::new(at, end)));
        }
        self.replace_batch_ordered_unchecked(edits, edit.new_size)
            .map_err(|error| crate::backends::BackendEditError::from(error).into())
    }

    fn batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        offset: TextOffset<ByteUnit>,
        inserted: Size,
    ) {
        let edits = (0..positions.len())
            .map(|i| normalized(offset_span(self.resolve_position(positions.get(i)), offset)))
            .collect();
        self.replace_batch(edits, inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}
