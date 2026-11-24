//! A length-only absolute position list partitioned into fixed-identity chunks.

mod index;
mod storage;

use std::{cmp, num::NonZeroU32};
use unyk::collections::SlabPool;

use crate::model::{
    AbsolutePosition, AnchorCreationError, BatchStructuralOffsetEditError, BoundsSpan,
    DestroyAnchorError, Extent, InvalidHandle, PositionError, StructuralOffsetEditError,
    TextOffset, TextPosition, TextPositionBatch, TextSize, TextSpan, TextSpanBatch,
    anchor::{
        AnchorAffinity, AnchorHandle, AnchorModel, BatchCreateAnchors, BatchCreatePairs,
        BatchStructuralEditError, CoincidentAnchorAccess, CoincidentAnchorsHandle, CreateAnchor,
        CreatePair, DestroyAnchor, DestroyPair, PairAffinity, PairAnchors, PairHandle,
        PositionOperations, PositionResolution, SpanResolution, StructuralEditError,
        StructuralEditModel, StructuralSpanEdit,
    },
    unit::ByteUnit,
};

use super::relocate::ChunkEdit;
use index::Fenwick;
use storage::{Entry, LocalAnchor, PackedAnchors};

type Position = AbsolutePosition<ByteUnit>;
type Size = TextSize<ByteUnit>;
type Bounds = BoundsSpan<Position>;

/// Chunked Absolute Position List (CAPL) with fixed-identity chunks.
///
/// The chunk count is fixed at construction. Each chunk retains its identity
/// and can grow, shrink, or become empty.
/// A Fenwick tree tracks their sizes. Edits visit only intersecting chunks,
/// while anchor resolution reads the owning child and its prefix offset.
/// At a seam, Before anchors are stored on the left and After anchors on
/// the right. Inserting at the seam grows the left chunk.
/// Deletions destroy covered anchors and any pair owning a covered endpoint.
pub struct ChunkedApl {
    chunks: Vec<Chunk>,
    offsets: Fenwick,
    size: u32,
    pairs: SlabPool<BoundsSpan<Anchor>>,
    removed_pairs: Vec<Pair>,
}

struct Chunk {
    size: u32,
    anchors: PackedAnchors,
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

/// An owned pair of endpoints, which can live in different chunks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pair(NonZeroU32);

impl TextSpan for Pair {}

impl PairHandle for Pair {}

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
    PairOwnedAnchor,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::SizeOverflow => "text size overflow",
            Self::OverlappingEdits => "batch selections overlap",
            Self::InvalidHandle => "invalid anchor or pair handle",
            Self::PairOwnedAnchor => "destroy the pair to release its endpoint",
        })
    }
}

impl std::error::Error for EditError {}

impl From<EditError> for crate::bst::EditError {
    fn from(error: EditError) -> Self {
        match error {
            EditError::OutOfBounds => Self::OutOfBounds,
            EditError::SizeOverflow => Self::SizeOverflow,
            EditError::OverlappingEdits => Self::OverlappingEdits,
            EditError::InvalidHandle => Self::InvalidHandle,
            EditError::PairOwnedAnchor => Self::PairOwnedAnchor,
        }
    }
}

impl crate::model::TextLength<ByteUnit> for ChunkedApl {
    fn size_in(&self) -> Size {
        self.size()
    }
}

impl StructuralSpanEdit<ByteUnit> for ChunkedApl {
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

impl ChunkedApl {
    /// Partition `size` bytes into chunks of at most `initial_chunk_size`.
    /// Even an empty document has one chunk.
    ///
    /// # Panics
    ///
    /// Panics if `initial_chunk_size` is zero.
    pub fn with_size(size: Size, initial_chunk_size: Size) -> Self {
        let size = size.raw;
        let initial_chunk_size = initial_chunk_size.raw;
        assert!(
            initial_chunk_size != 0,
            "initial chunk size must be nonzero"
        );
        let count = size.div_ceil(initial_chunk_size).max(1) as usize;
        let offsets = Fenwick::new(count, |i| {
            (size - (i as u32 - 1) * initial_chunk_size).min(initial_chunk_size)
        });
        let chunks = (0..count)
            .map(|i| Chunk {
                size: (size - i as u32 * initial_chunk_size).min(initial_chunk_size),
                anchors: PackedAnchors::new(),
            })
            .collect();
        Self {
            chunks,
            offsets,
            size,
            pairs: SlabPool::new(),
            removed_pairs: Vec::new(),
        }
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
    ) -> Result<Anchor, EditError> {
        if position.raw > self.size {
            return Err(EditError::OutOfBounds);
        }
        Ok(self.create_anchor_in_bounds(position, affinity))
    }

    fn create_anchor_in_bounds(&mut self, position: Position, affinity: AnchorAffinity) -> Anchor {
        let (chunk, base) = self
            .offsets
            .locate(position.raw, affinity == AnchorAffinity::After);
        let local = self.chunks[chunk - 1]
            .anchors
            .allocate(position.raw - base, affinity);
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
        let local = self.entry(anchor)?.position;
        Ok(Position::new(
            self.offsets.prefix((anchor.chunk - 1) as usize) + local,
        ))
    }

    #[inline]
    fn entry(&self, anchor: Anchor) -> Result<&Entry, EditError> {
        let index = anchor
            .chunk
            .checked_sub(1)
            .ok_or(EditError::InvalidHandle)? as usize;
        self.chunks
            .get(index)
            .ok_or(EditError::InvalidHandle)?
            .anchors
            .entry(anchor.local)
            .map_err(|_| EditError::InvalidHandle)
    }

    pub fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), EditError> {
        if self.entry(anchor)?.pair.is_some() {
            return Err(EditError::PairOwnedAnchor);
        }
        self.chunks[(anchor.chunk - 1) as usize]
            .anchors
            .remove(anchor.local);
        Ok(())
    }

    pub fn try_create_pair(
        &mut self,
        bounds: Bounds,
        affinity: PairAffinity,
    ) -> Result<Pair, EditError> {
        if bounds.start.raw.max(bounds.end.raw) > self.size {
            return Err(EditError::OutOfBounds);
        }
        Ok(self.create_pair_in_bounds(bounds, affinity))
    }

    fn create_pair_in_bounds(&mut self, bounds: Bounds, affinity: PairAffinity) -> Pair {
        let (a, b) = affinity.anchors();
        let start = self.create_anchor_in_bounds(bounds.start, a);
        let end = self.create_anchor_in_bounds(bounds.end, b);
        let slot = self.pairs.acquire(BoundsSpan::new(start, end));
        let Some(id) = u32::try_from(slot).ok().and_then(NonZeroU32::new) else {
            self.pairs.release_strict(slot);
            self.chunks[(start.chunk - 1) as usize]
                .anchors
                .remove(start.local);
            self.chunks[(end.chunk - 1) as usize]
                .anchors
                .remove(end.local);
            panic!("pair ID exceeds the supported range");
        };
        let pair = Pair(id);
        for anchor in [start, end] {
            self.chunks[(anchor.chunk - 1) as usize]
                .anchors
                .set_pair(anchor.local, id);
        }
        pair
    }

    pub fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), EditError> {
        let endpoints = self
            .pairs
            .take(pair.0.get() as usize)
            .ok_or(EditError::InvalidHandle)?;
        self.remove_endpoints(endpoints);
        Ok(())
    }

    fn remove_endpoints(&mut self, endpoints: BoundsSpan<Anchor>) {
        for anchor in [endpoints.start, endpoints.end] {
            let child = &mut self.chunks[(anchor.chunk - 1) as usize].anchors;
            if child.entry(anchor.local).is_ok() {
                child.remove(anchor.local);
            }
        }
    }

    pub fn insert<P: TextPosition>(&mut self, at: P, inserted: Size)
    where
        Self: PositionResolution<P, ByteUnit>,
    {
        let at = self.resolve_position(at);
        self.try_replace_bounds(BoundsSpan::at(at), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub fn delete_span<S: TextSpan>(&mut self, span: S)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        self.replace_span(span, Size::new(0));
    }

    pub fn replace_span<S: TextSpan>(&mut self, span: S, inserted: Size)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        self.try_replace_bounds(self.resolve_span(span), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Replace the normalized range. Invalid input leaves the model unchanged.
    pub fn try_replace_bounds(&mut self, bounds: Bounds, inserted: Size) -> Result<(), EditError> {
        let (start, end) = normalized(bounds);
        if end > self.size {
            return Err(EditError::OutOfBounds);
        }
        (self.size - (end - start))
            .checked_add(inserted.raw)
            .ok_or(EditError::SizeOverflow)?;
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
        if !edits.is_sorted() {
            edits.sort_unstable();
        }
        let mut size = self.size;
        let mut right = size;
        for &(start, end) in edits.iter().rev() {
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
        if self.try_local_insert_batch(&edits, inserted.raw, size) {
            return Ok(());
        }
        for (start, end) in edits.into_iter().rev() {
            self.replace_valid(start, end, inserted.raw);
        }
        Ok(())
    }

    // Conservative fast path: all insertions lie strictly inside one chunk.
    // No deletion or pair invalidation; chunk seams use the original path.
    fn try_local_insert_batch(
        &mut self,
        edits: &[(u32, u32)],
        inserted: u32,
        final_size: u32,
    ) -> bool {
        if edits.len() < 2 || inserted == 0 || edits.iter().any(|(a, b)| a != b) {
            return false;
        }
        let (chunk, base) = self.offsets.locate(edits[0].0, false);
        let old_size = self.chunks[chunk - 1].size;
        if edits[0].0 <= base || edits.last().unwrap().0 >= base + old_size {
            return false;
        }
        let child = &mut self.chunks[chunk - 1];
        child.anchors.relocate(
            |local, affinity| {
                let absolute = base + local;
                let count = edits.partition_point(|&(at, _)| {
                    at < absolute || (at == absolute && affinity == AnchorAffinity::After)
                });
                Some(local + inserted * count as u32)
            },
            |_| unreachable!("insertion cannot remove anchors"),
        );
        child.size = old_size + (final_size - self.size);
        self.offsets.update(chunk, old_size, child.size);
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
        for (start, end) in edits.into_iter().rev() {
            self.replace_valid(start, end, inserted.raw);
        }
        Ok(())
    }

    fn replace_valid(&mut self, start: u32, end: u32, inserted: u32) {
        let deleting = start != end;
        if !deleting && inserted == 0 {
            return;
        }
        let (first, first_base) = self.offsets.locate(start, false);
        let first_end = first_base + self.chunks[first - 1].size;
        let (last, mut chunk_end) = if deleting && end >= first_end {
            let (last, base) = self.offsets.locate(end, true);
            (last, base + self.chunks[last - 1].size)
        } else {
            (first, first_end)
        };
        // Work right to left so all tail reductions precede growth in the
        // first chunk, including when the document is near u32::MAX.
        for index in (first..=last).rev() {
            let child = &mut self.chunks[index - 1];
            let old_size = child.size;
            let base = chunk_end - old_size;
            let local_start = start.max(base) - base;
            let local_end = end.min(chunk_end) - base;
            let edit = ChunkEdit {
                start: local_start,
                end: local_end,
                inserted: if index == first { inserted } else { 0 },
                deleting,
                starts_here: start >= base,
                ends_here: end <= chunk_end,
            };
            let pairs = &mut self.removed_pairs;
            child.anchors.relocate(
                |position, affinity| edit.relocate(position, affinity),
                |entry| {
                    if let Some(pair) = entry.pair {
                        pairs.push(Pair(pair));
                    }
                },
            );
            child.size = old_size - (local_end - local_start) + edit.inserted;
            self.offsets.update(index, old_size, child.size);
            chunk_end = base;
        }
        while let Some(pair) = self.removed_pairs.pop() {
            if let Some(endpoints) = self.pairs.take(pair.0.get() as usize) {
                self.remove_endpoints(endpoints);
            }
        }
        self.size = self.size - (end - start) + inserted;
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

impl AnchorModel for ChunkedApl {
    type Anchor = Anchor;
    type Pair = Pair;
    type CoincidentAnchors = CoincidentAnchors;
}

impl PositionResolution<Anchor, ByteUnit> for ChunkedApl {
    #[inline]
    fn try_resolve_position(&self, anchor: Anchor) -> Result<Position, PositionError> {
        self.try_resolve_anchor(anchor)
            .map_err(|error| crate::bst::EditError::from(error).into())
    }

    fn resolve_position(&self, anchor: Anchor) -> Position {
        self.try_resolve_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl PositionResolution<Position, ByteUnit> for ChunkedApl {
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

impl<P: TextPosition> PositionResolution<Extent<P, ByteUnit>, ByteUnit> for ChunkedApl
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

impl<P: TextPosition> PositionOperations<P> for ChunkedApl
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

impl<P: TextPosition> CreateAnchor<P> for ChunkedApl
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_create_anchor(
        &mut self,
        position: P,
        affinity: AnchorAffinity,
    ) -> Result<Anchor, AnchorCreationError> {
        let position = self.try_resolve_position(position)?;
        Ok(self.create_anchor_in_bounds(position, affinity))
    }

    fn create_anchor(&mut self, position: P, affinity: AnchorAffinity) -> Anchor {
        self.create_anchor_in_bounds(self.resolve_position(position), affinity)
    }
}

impl<B: TextPositionBatch> BatchCreateAnchors<B> for ChunkedApl where Self: CreateAnchor<B::Member> {}

impl DestroyAnchor for ChunkedApl {
    fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), DestroyAnchorError> {
        self.try_destroy_anchor(anchor)
            .map_err(|error| crate::bst::EditError::from(error).into())
    }

    fn destroy_anchor(&mut self, anchor: Anchor) {
        self.try_destroy_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl<P: TextPosition> SpanResolution<BoundsSpan<P>, ByteUnit> for ChunkedApl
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

impl SpanResolution<Pair, ByteUnit> for ChunkedApl {
    fn try_resolve_span(&self, pair: Pair) -> Result<Bounds, PositionError> {
        let span = self.try_pair_anchors(pair)?;
        self.try_resolve_position_pair(span.start, span.end)
    }

    fn resolve_span(&self, pair: Pair) -> Bounds {
        self.resolve_span(self.pair_anchors(pair))
    }
}

impl<S: TextSpan> CreatePair<S> for ChunkedApl
where
    Self: SpanResolution<S, ByteUnit> + AnchorModel<Pair = Pair>,
{
    fn try_create_pair(
        &mut self,
        span: S,
        affinity: PairAffinity,
    ) -> Result<Pair, AnchorCreationError> {
        let span = self.try_resolve_span(span)?;
        Ok(self.create_pair_in_bounds(span, affinity))
    }

    fn create_pair(&mut self, span: S, affinity: PairAffinity) -> Pair {
        self.create_pair_in_bounds(self.resolve_span(span), affinity)
    }
}

impl<B: TextSpanBatch> BatchCreatePairs<B> for ChunkedApl where Self: CreatePair<B::Member> {}

impl PairAnchors for ChunkedApl {
    fn try_pair_anchors(&self, pair: Pair) -> Result<BoundsSpan<Anchor>, InvalidHandle> {
        self.pairs
            .get(pair.0.get() as usize)
            .cloned()
            .ok_or(InvalidHandle)
    }

    fn pair_anchors(&self, pair: Pair) -> BoundsSpan<Anchor> {
        self.pairs[pair.0.get() as usize].clone()
    }
}

impl DestroyPair for ChunkedApl {
    fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), InvalidHandle> {
        self.try_destroy_pair(pair).map_err(|_| InvalidHandle)
    }

    fn destroy_pair(&mut self, pair: Pair) {
        self.try_destroy_pair(pair)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl CoincidentAnchorAccess for ChunkedApl {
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

    fn try_anchor_pair(&self, anchor: Anchor) -> Result<Option<Pair>, InvalidHandle> {
        Ok(self
            .entry(anchor)
            .map_err(|_| InvalidHandle)?
            .pair
            .map(Pair))
    }

    fn anchor_pair(&self, anchor: Anchor) -> Option<Pair> {
        self.entry(anchor)
            .expect("expected a live stored anchor")
            .pair
            .map(Pair)
    }
}

impl ChunkedApl {
    fn coincident_anchors_in_bounds(&self, at: u32) -> std::vec::IntoIter<Anchor> {
        let mut anchors = Vec::new();
        let (first, mut base) = self.offsets.locate(at, false);
        let (last, _) = self.offsets.locate(at, true);
        for chunk in first..=last {
            let child = &self.chunks[chunk - 1];
            for entry in child.anchors.entries() {
                if entry.position == at - base {
                    anchors.push(Anchor {
                        chunk: chunk as u32,
                        local: entry.anchor,
                    });
                }
            }
            base += child.size;
        }
        anchors.into_iter()
    }
}

impl<P: TextPosition> StructuralEditModel<P, ByteUnit> for ChunkedApl
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_apply_edit(
        &mut self,
        pos: P,
        offset: TextOffset<ByteUnit>,
        inserted: Size,
    ) -> Result<(), StructuralOffsetEditError> {
        let at = self.try_resolve_position(pos)?;
        let end = at.checked_shift(offset).ok_or(PositionError::OutOfBounds)?;
        self.try_replace_bounds(BoundsSpan::new(at, end), inserted)
            .map_err(|error| crate::bst::EditError::from(error).into())
    }

    fn apply_edit(&mut self, pos: P, offset: TextOffset<ByteUnit>, inserted: Size) {
        self.try_replace_bounds(offset_span(self.resolve_position(pos), offset), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    fn try_batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        offset: TextOffset<ByteUnit>,
        inserted: Size,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        let mut edits = Vec::with_capacity(positions.len() as usize);
        for i in 0..positions.len() {
            let at = self.try_resolve_position(positions.get(i))?;
            let end = at.checked_shift(offset).ok_or(PositionError::OutOfBounds)?;
            edits.push(normalized(BoundsSpan::new(at, end)));
        }
        self.replace_batch(edits, inserted)
            .map_err(|error| crate::bst::EditError::from(error).into())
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
            .map_err(|error| crate::bst::EditError::from(error).into())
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
