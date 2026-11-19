//! A length-only meta model over independent, fixed-identity anchor chunks.

mod index;

use std::{cmp, collections::HashMap, num::NonZeroU32};
use unyk::collections::SlabPool;

use crate::model::{
    AbsolutePosition, BoundsSpan, Extent, PositionArrayBatch, SpanArrayBatch, TextOffset,
    TextPosition, TextPositionBatch, TextSize, TextSpan, TextSpanBatch,
    anchor::{
        AnchorAffinity, AnchorHandle, AnchorModel, BatchCreateAnchors, BatchCreatePairs,
        BatchStructuralEditError, CoincidentAnchorAccess, CoincidentAnchorsHandle, CreateAnchor,
        CreatePair, DestroyAnchor, DestroyPair, PairAffinity, PairAnchors, PairHandle,
        PositionOperations, PositionResolution, SpanResolution, StructuralEdit,
        StructuralEditError, StructuralSpanEdit,
    },
    unit::ByteUnit,
};

use index::Fenwick;

type Position = AbsolutePosition<ByteUnit>;
type Size = TextSize<ByteUnit>;
type Bounds = BoundsSpan<Position>;

/// One chunk's part of a document edit, in its original local coordinates.
///
/// An endpoint inside the document selection can coincide with a physical
/// chunk seam. On that seam both affinities are covered. At a selection's
/// actual start only After is covered, and at its actual end only Before.
#[derive(Clone, Copy, Debug)]
pub struct ChunkEdit {
    start: u32,
    end: u32,
    inserted: u32,
    deleting: bool,
    starts_here: bool,
    ends_here: bool,
}

impl ChunkEdit {
    /// Local interval whose length is removed. A deletion can have an empty
    /// local interval and still cover anchors at that boundary.
    pub fn range(self) -> std::ops::Range<u32> {
        self.start..self.end
    }

    /// Length of the inserted text assigned to this chunk.
    pub fn inserted(self) -> u32 {
        self.inserted
    }

    /// New position of a retained anchor, or None if it must be destroyed.
    #[inline]
    pub fn relocate(self, position: u32, affinity: AnchorAffinity) -> Option<u32> {
        let before = affinity == AnchorAffinity::Before;
        if self.deleting
            && (self.start..=self.end).contains(&position)
            && !(self.starts_here && position == self.start && before)
            && !(self.ends_here && position == self.end && !before)
        {
            return None;
        }
        if position < self.start || (position == self.start && before) {
            Some(position)
        } else {
            Some(position - (self.end - self.start) + self.inserted)
        }
    }
}

/// Local storage contract for a child of [`Chunked`].
///
/// The wrapper creates standalone local anchors and owns document-wide pairs.
/// Each child applies the wrapper's edit policy to its local coordinates,
/// independently of the policy its own public editing API uses.
pub trait ChunkModel: Sized {
    /// An identity for a live local anchor.
    type Anchor: AnchorHandle;

    /// Create a child of the given size with no live anchors.
    fn with_size(size: u32) -> Self;
    /// Return the child's current length.
    fn size(&self) -> u32;
    /// Create a standalone anchor at a valid local coordinate.
    fn create(&mut self, position: u32, affinity: AnchorAffinity) -> Self::Anchor;
    /// Resolve a stored handle, returning None for a vacant handle.
    fn resolve(&self, anchor: Self::Anchor) -> Option<u32>;
    /// Destroy a live standalone anchor.
    fn destroy(&mut self, anchor: Self::Anchor);
    /// Visit each live local anchor at this coordinate once.
    fn anchors_at(&self, position: u32, visit: impl FnMut(Self::Anchor));

    /// Update the local size and apply [`ChunkEdit::relocate`] to every
    /// affected anchor. Report each destroyed handle once, without
    /// allocating new anchors during this call.
    fn apply(&mut self, edit: ChunkEdit, removed: impl FnMut(Self::Anchor));
}

/// Document-wide anchor model with one independent `M` per initial chunk.
///
/// The chunk count is fixed at construction. Each chunk retains its identity
/// and can grow, shrink, or become empty.
/// A Fenwick tree tracks their sizes. Edits visit only intersecting chunks,
/// while anchor resolution reads the owning child and its prefix offset.
/// At a seam, Before anchors are stored on the left and After anchors on
/// the right. Inserting at the seam grows the left chunk.
/// Deletions destroy covered anchors and any pair owning a covered endpoint.
pub struct Chunked<M: ChunkModel> {
    chunks: Vec<M>,
    offsets: Fenwick,
    size: u32,
    pairs: SlabPool<BoundsSpan<Anchor<M::Anchor>>>,
    owners: HashMap<Anchor<M::Anchor>, Pair>,
    removed_pairs: Vec<Pair>,
}

/// A stable local handle and its owning chunk. Handles belong to the model
/// that created them. A child may reuse a released local identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Anchor<A: AnchorHandle> {
    chunk: usize,
    local: A,
}

impl<A: AnchorHandle> TextPosition for Anchor<A> {
    type Batch = PositionArrayBatch<Self>;
}

impl<A: AnchorHandle> AnchorHandle for Anchor<A> {
    const START_SENTINEL: Self = Self {
        chunk: 0,
        local: A::START_SENTINEL,
    };
    const END_SENTINEL: Self = Self {
        chunk: 0,
        local: A::END_SENTINEL,
    };
}

/// An owned pair of endpoints, which can live in different chunks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pair(NonZeroU32);

impl TextSpan for Pair {
    type Batch = SpanArrayBatch<Self>;
}

impl PairHandle for Pair {}

/// A coincident group at a document coordinate. Reacquire after an edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CoincidentAnchors(u32);

impl CoincidentAnchorsHandle for CoincidentAnchors {}

/// An input to a checked operation could not be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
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

impl<M: ChunkModel> crate::model::TextLength<ByteUnit> for Chunked<M> {
    fn size_in(&self) -> u32 {
        self.size()
    }
}

impl<M: ChunkModel> StructuralSpanEdit<ByteUnit> for Chunked<M> {
    fn collapse_span(&mut self, span: Bounds, inserted: Size) -> Result<(), StructuralEditError> {
        self.try_replace(span, inserted)
            .map_err(structural_edit_error)
    }

    fn batch_collapse_spans(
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

impl<M: ChunkModel> Chunked<M> {
    /// Partition `size` bytes into chunks of at most `initial_chunk_size`.
    /// Even an empty document has one chunk.
    ///
    /// # Panics
    ///
    /// Panics if `initial_chunk_size` is zero.
    pub fn with_size(size: u32, initial_chunk_size: u32) -> Self {
        assert!(
            initial_chunk_size != 0,
            "initial chunk size must be nonzero"
        );
        let count = size.div_ceil(initial_chunk_size).max(1) as usize;
        let offsets = Fenwick::new(count, |i| {
            (size - (i as u32 - 1) * initial_chunk_size).min(initial_chunk_size)
        });
        let chunks = (0..count)
            .map(|i| M::with_size((size - i as u32 * initial_chunk_size).min(initial_chunk_size)))
            .collect();
        Self {
            chunks,
            offsets,
            size,
            pairs: SlabPool::new(),
            owners: HashMap::new(),
            removed_pairs: Vec::new(),
        }
    }

    /// Document size in bytes.
    #[inline]
    pub fn size(&self) -> u32 {
        self.size
    }

    /// The number of partitions, including empty ones.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn try_create_anchor(
        &mut self,
        position: Position,
        affinity: AnchorAffinity,
    ) -> Result<Anchor<M::Anchor>, EditError> {
        if position.raw > self.size {
            return Err(EditError::OutOfBounds);
        }
        let (chunk, base) = self
            .offsets
            .locate(position.raw, affinity == AnchorAffinity::After);
        let local = self.chunks[chunk - 1].create(position.raw - base, affinity);
        Ok(Anchor { chunk, local })
    }

    #[inline]
    pub fn try_resolve_anchor(&self, anchor: Anchor<M::Anchor>) -> Result<Position, EditError> {
        if anchor.chunk == 0 {
            return match anchor.local {
                local if local == M::Anchor::START_SENTINEL => Ok(Position::new(0)),
                local if local == M::Anchor::END_SENTINEL => Ok(Position::new(self.size)),
                _ => Err(EditError::InvalidHandle),
            };
        }
        let local = self
            .local_position(&anchor)
            .ok_or(EditError::InvalidHandle)?;
        Ok(Position::new(self.offsets.prefix(anchor.chunk - 1) + local))
    }

    #[inline]
    fn local_position(&self, anchor: &Anchor<M::Anchor>) -> Option<u32> {
        self.chunks
            .get(anchor.chunk.checked_sub(1)?)?
            .resolve(anchor.local.clone())
    }

    pub fn try_destroy_anchor(&mut self, anchor: Anchor<M::Anchor>) -> Result<(), EditError> {
        if self.local_position(&anchor).is_none() {
            return Err(EditError::InvalidHandle);
        }
        if self.owners.contains_key(&anchor) {
            return Err(EditError::PairOwnedAnchor);
        }
        self.chunks[anchor.chunk - 1].destroy(anchor.local);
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
        self.owners.reserve(2);
        let (a, b) = affinity.anchors();
        let start = self.try_create_anchor(bounds.start, a)?;
        let end = self.try_create_anchor(bounds.end, b)?;
        let bounds = BoundsSpan::new(start, end);
        let slot = self.pairs.acquire(bounds.clone());
        let Some(id) = u32::try_from(slot).ok().and_then(NonZeroU32::new) else {
            self.pairs.release_strict(slot);
            self.chunks[bounds.start.chunk - 1].destroy(bounds.start.local);
            self.chunks[bounds.end.chunk - 1].destroy(bounds.end.local);
            panic!("pair ID exceeds the supported range");
        };
        let pair = Pair(id);
        self.owners.insert(bounds.start, pair);
        self.owners.insert(bounds.end, pair);
        Ok(pair)
    }

    pub fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), EditError> {
        let endpoints = self
            .pairs
            .take(pair.0.get() as usize)
            .ok_or(EditError::InvalidHandle)?;
        self.remove_endpoints(endpoints);
        Ok(())
    }

    fn remove_endpoints(&mut self, endpoints: BoundsSpan<Anchor<M::Anchor>>) {
        for anchor in [endpoints.start, endpoints.end] {
            self.owners.remove(&anchor);
            let child = &mut self.chunks[anchor.chunk - 1];
            if child.resolve(anchor.local.clone()).is_some() {
                child.destroy(anchor.local);
            }
        }
    }

    pub fn insert<P: TextPosition>(&mut self, at: P, inserted: Size)
    where
        Self: PositionResolution<P, ByteUnit>,
    {
        let at = self.resolve_position(at);
        self.try_replace(BoundsSpan::new(at, at), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub fn delete<S: TextSpan>(&mut self, span: S)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        self.replace(span, Size::new(0));
    }

    pub fn replace<S: TextSpan>(&mut self, span: S, inserted: Size)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        self.try_replace(self.resolve_span(span), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Replace the normalized range. Invalid input leaves the model unchanged.
    pub fn try_replace(&mut self, bounds: Bounds, inserted: Size) -> Result<(), EditError> {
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
        let first_end = first_base + self.chunks[first - 1].size();
        let (last, mut chunk_end) = if deleting && end >= first_end {
            let (last, base) = self.offsets.locate(end, true);
            (last, base + self.chunks[last - 1].size())
        } else {
            (first, first_end)
        };
        // Work right to left so all tail reductions precede growth in the
        // first chunk, including when the document is near u32::MAX.
        for index in (first..=last).rev() {
            let child = &mut self.chunks[index - 1];
            let old_size = child.size();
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
            let owners = &self.owners;
            let pairs = &mut self.removed_pairs;
            child.apply(edit, |local| {
                if let Some(&pair) = owners.get(&Anchor {
                    chunk: index,
                    local,
                }) {
                    pairs.push(pair);
                }
            });
            self.offsets.update(
                index,
                old_size,
                old_size - (local_end - local_start) + edit.inserted,
            );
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
    let a = bounds.start.raw;
    let b = bounds.end.raw;
    (a.min(b), a.max(b))
}

fn offset_span(start: Position, offset: TextOffset<ByteUnit>) -> Bounds {
    let end = start
        .raw
        .checked_add_signed(offset.raw)
        .expect("selection is out of bounds");
    BoundsSpan::new(start, Position::new(end))
}

impl<M: ChunkModel> AnchorModel for Chunked<M> {
    type Anchor = Anchor<M::Anchor>;
    type Pair = Pair;
    type CoincidentAnchors = CoincidentAnchors;
}

impl<M: ChunkModel> PositionResolution<Anchor<M::Anchor>, ByteUnit> for Chunked<M> {
    #[inline]
    fn resolve_position(&self, anchor: Anchor<M::Anchor>) -> Position {
        self.try_resolve_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<M: ChunkModel> PositionResolution<Position, ByteUnit> for Chunked<M> {
    fn resolve_position(&self, position: Position) -> Position {
        assert!(position.raw <= self.size, "position is out of bounds");
        position
    }
}

impl<M: ChunkModel, P: TextPosition> PositionResolution<Extent<P, ByteUnit>, ByteUnit>
    for Chunked<M>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn resolve_position(&self, position: Extent<P, ByteUnit>) -> Position {
        let base = self.resolve_position(position.base).raw;
        let at = base
            .checked_add_signed(position.offset.raw)
            .expect("position is out of bounds");
        assert!(at <= self.size, "position is out of bounds");
        Position::new(at)
    }
}

impl<M: ChunkModel, P: TextPosition> PositionOperations<P> for Chunked<M>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn compare_pos(&mut self, a: P, b: P) -> cmp::Ordering {
        self.resolve_position(a)
            .raw
            .cmp(&self.resolve_position(b).raw)
    }
}

impl<M: ChunkModel, P: TextPosition> CreateAnchor<P> for Chunked<M>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn create_anchor(&mut self, position: P, affinity: AnchorAffinity) -> Anchor<M::Anchor> {
        self.try_create_anchor(self.resolve_position(position), affinity)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<M: ChunkModel, B: TextPositionBatch> BatchCreateAnchors<B> for Chunked<M> where
    Self: CreateAnchor<B::Member>
{
}

impl<M: ChunkModel> DestroyAnchor for Chunked<M> {
    fn destroy_anchor(&mut self, anchor: Anchor<M::Anchor>) {
        self.try_destroy_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl<M: ChunkModel, P: TextPosition> SpanResolution<BoundsSpan<P>, ByteUnit> for Chunked<M>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn resolve_span(&self, span: BoundsSpan<P>) -> Bounds {
        self.resolve_position_pair(span.start, span.end)
    }
}

impl<M: ChunkModel> SpanResolution<Pair, ByteUnit> for Chunked<M> {
    fn resolve_span(&self, pair: Pair) -> Bounds {
        self.resolve_span(self.pair_anchors(pair))
    }
}

impl<M: ChunkModel, S: TextSpan> CreatePair<S> for Chunked<M>
where
    Self: SpanResolution<S, ByteUnit> + AnchorModel<Pair = Pair>,
{
    fn create_pair(&mut self, span: S, affinity: PairAffinity) -> Pair {
        self.try_create_pair(self.resolve_span(span), affinity)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<M: ChunkModel, B: TextSpanBatch> BatchCreatePairs<B> for Chunked<M> where
    Self: CreatePair<B::Member>
{
}

impl<M: ChunkModel> PairAnchors for Chunked<M> {
    fn pair_anchors(&self, pair: Pair) -> BoundsSpan<Anchor<M::Anchor>> {
        self.pairs[pair.0.get() as usize].clone()
    }
}

impl<M: ChunkModel> DestroyPair for Chunked<M> {
    fn destroy_pair(&mut self, pair: Pair) {
        self.try_destroy_pair(pair)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl<M: ChunkModel> CoincidentAnchorAccess for Chunked<M> {
    fn coincident_anchors_of(&self, anchor: Anchor<M::Anchor>) -> CoincidentAnchors {
        assert!(anchor.chunk != 0, "expected a stored anchor");
        CoincidentAnchors(self.resolve_position(anchor).raw)
    }

    fn coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> impl ExactSizeIterator<Item = Anchor<M::Anchor>> + '_ {
        let mut anchors = Vec::new();
        let at = group.0;
        if at <= self.size {
            let (first, mut base) = self.offsets.locate(at, false);
            let (last, _) = self.offsets.locate(at, true);
            for chunk in first..=last {
                let child = &self.chunks[chunk - 1];
                child.anchors_at(at - base, |local| anchors.push(Anchor { chunk, local }));
                base += child.size();
            }
        }
        anchors.into_iter()
    }

    fn anchor_pair(&self, anchor: Anchor<M::Anchor>) -> Option<Pair> {
        assert!(
            self.local_position(&anchor).is_some(),
            "expected a live stored anchor"
        );
        self.owners.get(&anchor).copied()
    }
}

impl<M: ChunkModel, P: TextPosition> StructuralEdit<P, ByteUnit> for Chunked<M>
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn apply_edit(&mut self, pos: P, offset: TextOffset<ByteUnit>, inserted: Size) {
        self.try_replace(offset_span(self.resolve_position(pos), offset), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    fn batch_apply_edit(
        &mut self,
        positions: &P::Batch,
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
