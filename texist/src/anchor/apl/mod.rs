//! Packed absolute positions with stable anchor handles.

use std::{cmp, num::NonZeroU32};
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

type Position = AbsolutePosition<ByteUnit>;
type Size = TextSize<ByteUnit>;
type Bounds = BoundsSpan<Position>;

/// A length-only Absolute Position List. Edits update absolute coordinates in
/// a dense array. Each live handle resolves through one slot lookup.
///
/// Handles belong to the model that created them. Vacant handles are rejected,
/// and storage may reuse an identity after the original owner is destroyed.
pub struct Apl {
    size: u32,
    entries: Vec<Entry>,
    slots: SlabPool<usize>,
    pairs: SlabPool<BoundsSpan<Anchor>>,
}

#[derive(Clone, Copy)]
struct Entry {
    position: u32,
    anchor: Anchor,
    pair: Option<Pair>,
    affinity: AnchorAffinity,
}

/// An identity for one retained absolute position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Anchor(NonZeroU32);

impl TextPosition for Anchor {
    type Batch = PositionArrayBatch<Self>;
}

impl AnchorHandle for Anchor {
    const START_SENTINEL: Self = Self(NonZeroU32::new(u32::MAX - 1).unwrap());
    const END_SENTINEL: Self = Self(NonZeroU32::MAX);
}

impl Anchor {
    fn slot(self) -> usize {
        self.0.get() as usize
    }
}

/// An identity for two owned endpoint anchors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pair(NonZeroU32);

impl PairHandle for Pair {}

impl TextSpan for Pair {
    type Batch = SpanArrayBatch<Self>;
}

impl Pair {
    fn slot(self) -> usize {
        self.0.get() as usize
    }
}

/// A handle to the current group at a coordinate. Reacquire after mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CoincidentAnchors(u32);

impl CoincidentAnchorsHandle for CoincidentAnchors {}

/// The input to a checked APL operation could not be applied.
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

impl crate::model::TextLength<ByteUnit> for Apl {
    fn size_in(&self) -> u32 {
        self.size()
    }
}

impl StructuralSpanEdit<ByteUnit> for Apl {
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

#[derive(Clone, Copy)]
struct Edit {
    start: u32,
    end: u32,
    shift_after: i64,
}

impl Edit {
    fn from_bounds(bounds: Bounds) -> Self {
        Self {
            start: bounds.start.raw.min(bounds.end.raw),
            end: bounds.start.raw.max(bounds.end.raw),
            shift_after: 0,
        }
    }

    fn removed(self) -> u32 {
        self.end - self.start
    }

    /// The edit starts before this anchor in position and affinity order.
    fn starts_before(self, entry: &Entry) -> bool {
        self.start < entry.position
            || (self.start == entry.position && entry.affinity == AnchorAffinity::After)
    }

    fn covers(self, entry: &Entry) -> bool {
        entry.position < self.end
            || (entry.position == self.end && entry.affinity == AnchorAffinity::Before)
    }

    fn transform(self, entry: &mut Entry) -> Option<Anchor> {
        if self.covers(entry) {
            Some(entry.anchor)
        } else {
            entry.position = (i64::from(entry.position) + self.shift_after) as u32;
            None
        }
    }
}

impl Default for Apl {
    fn default() -> Self {
        Self::with_size(0)
    }
}

impl Apl {
    /// Create an empty anchor registry over `size` bytes.
    pub fn with_size(size: u32) -> Self {
        Self {
            size,
            entries: Vec::new(),
            slots: SlabPool::new(),
            pairs: SlabPool::new(),
        }
    }

    /// Document size in bytes.
    #[inline]
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Number of live stored anchors, including pair endpoints.
    pub fn anchor_count(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    fn entry(&self, anchor: Anchor) -> Result<&Entry, EditError> {
        let &index = self
            .slots
            .get(anchor.slot())
            .ok_or(EditError::InvalidHandle)?;
        // SAFETY: Each occupied slot points to its dense entry. Removal repairs
        // the mapping of the entry swapped into the gap before returning.
        Ok(unsafe { self.entries.get_unchecked(index) })
    }

    fn allocate(&mut self, position: u32, affinity: AnchorAffinity) -> Anchor {
        // Reserve before publishing the slot-to-entry mapping.
        self.entries.reserve(1);
        let slot = self.slots.acquire(self.entries.len());
        let id = u32::try_from(slot)
            .ok()
            .and_then(NonZeroU32::new)
            .filter(|id| id.get() < Anchor::START_SENTINEL.0.get());
        let Some(id) = id else {
            self.slots.release_strict(slot);
            panic!("anchor ID exceeds the supported range");
        };
        let anchor = Anchor(id);
        self.entries.push(Entry {
            position,
            anchor,
            pair: None,
            affinity,
        });
        anchor
    }

    fn remove(&mut self, anchor: Anchor) {
        let index = self.slots.take_strict(anchor.slot());
        self.entries.swap_remove(index);
        if let Some(moved) = self.entries.get(index) {
            // SAFETY: A dense entry owns its occupied handle.
            *unsafe { self.slots.get_unchecked_mut(moved.anchor.slot()) } = index;
        }
    }

    /// Create an independently owned anchor at a checked byte coordinate.
    pub fn try_create_anchor(
        &mut self,
        position: Position,
        affinity: AnchorAffinity,
    ) -> Result<Anchor, EditError> {
        if position.raw > self.size {
            return Err(EditError::OutOfBounds);
        }
        Ok(self.allocate(position.raw, affinity))
    }

    /// Resolve a stored handle or document-edge sentinel.
    pub fn try_resolve_anchor(&self, anchor: Anchor) -> Result<Position, EditError> {
        let position = match anchor {
            Anchor::START_SENTINEL => 0,
            Anchor::END_SENTINEL => self.size,
            _ => self.entry(anchor)?.position,
        };
        Ok(Position::new(position))
    }

    /// Remove an independently owned anchor.
    pub fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), EditError> {
        if self.entry(anchor)?.pair.is_some() {
            return Err(EditError::PairOwnedAnchor);
        }
        self.remove(anchor);
        Ok(())
    }

    /// Create an owned pair after validating both positions.
    pub fn try_create_pair(
        &mut self,
        bounds: Bounds,
        affinity: PairAffinity,
    ) -> Result<Pair, EditError> {
        if bounds.start.raw.max(bounds.end.raw) > self.size {
            return Err(EditError::OutOfBounds);
        }
        let (a, b) = affinity.anchors();
        let start = self.allocate(bounds.start.raw, a);
        let end = self.allocate(bounds.end.raw, b);
        let id = self.pairs.acquire(BoundsSpan::new(start, end));
        let id = u32::try_from(id).expect("pair ID overflow");
        let pair = Pair(NonZeroU32::new(id).expect("pool ID is zero"));
        for anchor in [start, end] {
            let entry = self.slots[anchor.slot()];
            self.entries[entry].pair = Some(pair);
        }
        Ok(pair)
    }

    /// Remove a pair and both of its endpoint anchors.
    pub fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), EditError> {
        let bounds = self
            .pairs
            .take(pair.slot())
            .ok_or(EditError::InvalidHandle)?;
        self.remove(bounds.start);
        self.remove(bounds.end);
        Ok(())
    }

    /// Insert length at a byte coordinate.
    pub fn insert<P: TextPosition>(&mut self, at: P, inserted: Size)
    where
        Self: PositionResolution<P, ByteUnit>,
    {
        let at = self.resolve_position(at);
        self.try_replace(BoundsSpan::new(at, at), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Delete the normalized bounds, destroying covered anchors and their pairs.
    pub fn delete<S: TextSpan>(&mut self, bounds: S)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        self.replace(bounds, Size::new(0));
    }

    /// Replace the normalized bounds with the given length.
    pub fn replace<S: TextSpan>(&mut self, bounds: S, inserted: Size)
    where
        Self: SpanResolution<S, ByteUnit>,
    {
        let bounds = self.resolve_span(bounds);
        self.try_replace(bounds, inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Replace absolute bounds. Both endpoints are checked before editing.
    pub fn try_replace(&mut self, bounds: Bounds, inserted: Size) -> Result<(), EditError> {
        let mut edit = Edit::from_bounds(bounds);
        if edit.end > self.size {
            return Err(EditError::OutOfBounds);
        }
        let size = (self.size - edit.removed())
            .checked_add(inserted.raw)
            .ok_or(EditError::SizeOverflow)?;
        edit.shift_after = i64::from(inserted.raw) - i64::from(edit.removed());
        if edit.start == edit.end {
            if inserted.raw != 0 {
                for entry in &mut self.entries {
                    if edit.starts_before(entry) {
                        entry.position += inserted.raw;
                    }
                }
            }
        } else {
            self.transform_entries(|entry| {
                if edit.starts_before(entry) {
                    edit.transform(entry)
                } else {
                    None
                }
            });
        }
        self.size = size;
        Ok(())
    }

    /// Replace every absolute span in the original document. Touching spans
    /// and duplicate insertions are allowed. Errors leave the model unchanged.
    pub fn try_batch_replace<B: TextSpanBatch<Member = Bounds>>(
        &mut self,
        bounds: &B,
        inserted: Size,
    ) -> Result<(), EditError> {
        self.replace_edits(
            (0..bounds.len())
                .map(|i| Edit::from_bounds(bounds.get(i)))
                .collect(),
            inserted,
        )
    }

    fn replace_edits(&mut self, mut edits: Vec<Edit>, inserted: Size) -> Result<(), EditError> {
        if edits.is_empty() {
            return Ok(());
        }
        if !edits.is_sorted_by_key(|edit| (edit.start, edit.end)) {
            edits.sort_unstable_by_key(|edit| (edit.start, edit.end));
        }
        let mut size = self.size;
        let mut right = size;
        for edit in edits.iter().rev() {
            if edit.end > self.size {
                return Err(EditError::OutOfBounds);
            }
            if edit.end > right {
                return Err(EditError::OverlappingEdits);
            }
            size = (size - edit.removed())
                .checked_add(inserted.raw)
                .ok_or(EditError::SizeOverflow)?;
            right = edit.start;
        }
        let mut shift = 0;
        for edit in &mut edits {
            shift += i64::from(inserted.raw) - i64::from(edit.removed());
            edit.shift_after = shift;
        }

        self.transform_entries(|entry| {
            // Since the original ranges do not overlap, only the last edit
            // at or before the anchor can cover it. Its recorded shift includes
            // the effects of every earlier edit.
            let count = edits.partition_point(|edit| edit.starts_before(entry));
            count.checked_sub(1).and_then(|i| edits[i].transform(entry))
        });
        self.size = size;
        Ok(())
    }

    fn transform_entries(&mut self, mut transform: impl FnMut(&mut Entry) -> Option<Anchor>) {
        let mut removed = Vec::new();
        for entry in &mut self.entries {
            if let Some(anchor) = transform(entry) {
                removed.push(anchor);
            }
        }
        // Pair endpoints can be far apart. Defer swap removal so every dense
        // entry is transformed once, regardless of which owners are selected.
        for anchor in removed {
            if let Ok(entry) = self.entry(anchor) {
                if let Some(pair) = entry.pair {
                    self.try_destroy_pair(pair)
                        .expect("live pair endpoint lost its owner");
                } else {
                    self.remove(anchor);
                }
            }
        }
    }
}

impl AnchorModel for Apl {
    type Anchor = Anchor;
    type Pair = Pair;
    type CoincidentAnchors = CoincidentAnchors;
}

impl PositionResolution<Anchor, ByteUnit> for Apl {
    fn resolve_position(&self, anchor: Anchor) -> Position {
        self.try_resolve_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl PositionResolution<Position, ByteUnit> for Apl {
    fn resolve_position(&self, position: Position) -> Position {
        assert!(position.raw <= self.size, "position is out of bounds");
        position
    }
}

impl<P: TextPosition> PositionResolution<Extent<P, ByteUnit>, ByteUnit> for Apl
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

impl<P: TextPosition> PositionOperations<P> for Apl
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn compare_pos(&mut self, p1: P, p2: P) -> cmp::Ordering {
        self.resolve_position(p1)
            .raw
            .cmp(&self.resolve_position(p2).raw)
    }
}

impl<P: TextPosition> CreateAnchor<P> for Apl
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn create_anchor(&mut self, position: P, affinity: AnchorAffinity) -> Anchor {
        let position = self.resolve_position(position);
        self.try_create_anchor(position, affinity)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<B: TextPositionBatch> BatchCreateAnchors<B> for Apl
where
    Self: CreateAnchor<B::Member>,
{
    fn batch_create_anchors(&mut self, batch: &B, out: &mut [Anchor], affinity: AnchorAffinity) {
        let output = &mut out[..batch.len() as usize];
        self.entries.reserve(output.len());
        for (index, anchor) in output.iter_mut().enumerate() {
            *anchor = self.create_anchor(batch.get(index as u32), affinity);
        }
    }
}

impl DestroyAnchor for Apl {
    fn destroy_anchor(&mut self, anchor: Anchor) {
        self.try_destroy_anchor(anchor)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl<P: TextPosition> SpanResolution<BoundsSpan<P>, ByteUnit> for Apl
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn resolve_span(&self, span: BoundsSpan<P>) -> Bounds {
        self.resolve_position_pair(span.start, span.end)
    }
}

impl SpanResolution<Pair, ByteUnit> for Apl {
    fn resolve_span(&self, pair: Pair) -> Bounds {
        self.resolve_span(self.pair_anchors(pair))
    }
}

impl<S: TextSpan> CreatePair<S> for Apl
where
    Self: SpanResolution<S, ByteUnit>,
{
    fn create_pair(&mut self, span: S, affinity: PairAffinity) -> Pair {
        let bounds = self.resolve_span(span);
        self.try_create_pair(bounds, affinity)
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl<B: TextSpanBatch> BatchCreatePairs<B> for Apl where Self: CreatePair<B::Member> {}

impl PairAnchors for Apl {
    fn pair_anchors(&self, pair: Pair) -> BoundsSpan<Anchor> {
        self.pairs[pair.slot()].clone()
    }
}

impl DestroyPair for Apl {
    fn destroy_pair(&mut self, pair: Pair) {
        self.try_destroy_pair(pair)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl CoincidentAnchorAccess for Apl {
    fn coincident_anchors_of(&self, anchor: Anchor) -> CoincidentAnchors {
        CoincidentAnchors(self.entry(anchor).expect("invalid stored anchor").position)
    }

    fn coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> impl ExactSizeIterator<Item = Anchor> + '_ {
        self.entries
            .iter()
            .filter(|entry| entry.position == group.0)
            .map(|entry| entry.anchor)
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn anchor_pair(&self, anchor: Anchor) -> Option<Pair> {
        self.entry(anchor).expect("invalid stored anchor").pair
    }
}

impl<P: TextPosition> StructuralEdit<P, ByteUnit> for Apl
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn apply_edit(&mut self, pos: P, offset: TextOffset<ByteUnit>, inserted: Size) {
        let start = self.resolve_position(pos);
        let end = start
            .raw
            .checked_add_signed(offset.raw)
            .expect("selection is out of bounds");
        self.try_replace(BoundsSpan::new(start, Position::new(end)), inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    fn batch_apply_edit(
        &mut self,
        positions: &P::Batch,
        offset: TextOffset<ByteUnit>,
        inserted: Size,
    ) {
        let mut edits = Vec::with_capacity(positions.len() as usize);
        for i in 0..positions.len() {
            let start = self.resolve_position(positions.get(i));
            let end = start
                .raw
                .checked_add_signed(offset.raw)
                .expect("selection is out of bounds");
            edits.push(Edit::from_bounds(BoundsSpan::new(
                start,
                Position::new(end),
            )));
        }
        self.replace_edits(edits, inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

impl super::chunked::ChunkModel for Apl {
    type Anchor = Anchor;

    fn with_size(size: u32) -> Self {
        Self::with_size(size)
    }

    #[inline]
    fn size(&self) -> u32 {
        self.size
    }

    fn create(&mut self, position: u32, affinity: AnchorAffinity) -> Anchor {
        self.try_create_anchor(Position::new(position), affinity)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    #[inline]
    fn resolve(&self, anchor: Anchor) -> Option<u32> {
        self.entry(anchor).ok().map(|entry| entry.position)
    }

    fn destroy(&mut self, anchor: Anchor) {
        self.destroy_anchor(anchor);
    }

    fn anchors_at(&self, position: u32, mut visit: impl FnMut(Anchor)) {
        for entry in &self.entries {
            if entry.position == position {
                visit(entry.anchor);
            }
        }
    }

    fn apply(&mut self, edit: super::chunked::ChunkEdit, mut removed: impl FnMut(Anchor)) {
        assert!(
            self.pairs.is_empty(),
            "chunk edits require standalone local anchors"
        );
        let range = edit.range();
        assert!(range.end <= self.size, "chunk edit is out of bounds");
        let size = (self.size - (range.end - range.start))
            .checked_add(edit.inserted())
            .expect("chunk size overflow");
        let mut i = 0;
        while let Some(entry) = self.entries.get_mut(i) {
            if let Some(position) = edit.relocate(entry.position, entry.affinity) {
                entry.position = position;
                i += 1;
            } else {
                let anchor = entry.anchor;
                self.remove(anchor);
                removed(anchor);
            }
        }
        self.size = size;
    }
}
