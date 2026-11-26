//! Anchor and pair ownership on top of an implicit Boundary Subdivision Tree.
//!
//! Each stored anchor owns one boundary reference and one slot in that boundary's
//! reverse membership list. A pair owns both endpoint anchors. Text deletion
//! destroys selected anchors; selecting either pair endpoint destroys the whole
//! pair. Sentinels resolve to document edges without stored anchor entries.
//!
//! Handles are model-local and cease to be usable after destruction. Their derived
//! ordering compares allocation IDs; position ordering is provided by the model.

pub(in crate::backends) mod structural;

use crate::{
    backends::BackendEditError as EditError,
    model::{
        AbsolutePosition, AnchorCreationError, BatchAnchorCreationError, BoundsSpan,
        DestroyAnchorError, Extent, ExtentBatch, InvalidHandle, LineEnd, LineStart, OffsetSpan,
        Point, PositionError, PositionSliceBatch, Row, SortedAbsolutePositionBatch, TextOffset,
        TextPosition, TextPositionBatch, TextSize, TextSpan, TextSpanBatch,
        anchor::{
            AnchorAffinity, AnchorContainsRelation, AnchorDeleteBehaviour, AnchorDistance,
            AnchorHandle, AnchorModel, AtRelation, BatchCreateAnchors, BatchCreatePairs,
            BetweenRelation, CoincidentAnchorAccess, CoincidentAnchorsHandle, ContainsRelation,
            CreateAnchor, CreatePair, DestroyAnchor, DestroyPair, PairAffinity, PairAnchors,
            PairContainsRelation, PairHandle, PositionOperations, PositionQuery,
            PositionQueryResult, PositionResolution, SpanOperations, SpanQuery, SpanQueryResult,
            SpanResolution, SurroundingAnchors,
        },
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{
        Left, LineSummary, NodeIndex, Right, SizeIn, Summary,
        bst::{
            BoundaryHandle, BoundaryQueryResult, Bst, BstBoundaryCursor, BytePosition,
            DeletionSite, InsertionSite, LeafEdit, LineLookup, TextSegment,
        },
    },
};
use std::{cmp, collections::HashSet, mem::MaybeUninit, num::NonZeroU32, ops::Range, slice};
use unyk::{
    collections::{SlabArray, SlabPool, SmallVec},
    mem::OutputBuffer,
};

/// An anchor/pair model whose boundaries are stored in a generic BST.
///
/// Anchor affinity and ownership live here, independently of segment storage.
/// Queries can enumerate coincident groups without allocating one result per
/// anchor. Contained-pair queries can find candidates through those groups.
pub struct AnchorBst<S: TextSegment, const MAX_WEIGHT: u32 = { u32::MAX }> {
    /// Structural storage, kept independent of anchor ownership and stickiness.
    bst: Bst<S, MAX_WEIGHT>,
    /// Pool of live anchor ownership records.
    anchors: SlabPool<AnchorEntry>,
    /// Pool of records owning both endpoints of each live pair.
    pairs: SlabPool<PairEntry>,
    // Boundary IDs index this table; group membership is owned by AnchorBst.
    /// Reverse lists indexed by boundary ID, with the first anchor stored inline.
    coincident_anchors: SlabArray<SmallVec<Anchor, 1>>,
}

/// One live anchor's boundary reference, reverse-list slot, affinity, and owner.
#[derive(Debug, Clone)]
struct AnchorEntry {
    /// One structural boundary reference owned by this anchor.
    boundary: BoundaryHandle,
    /// This anchor's slot in the boundary's reverse list.
    group_slot: usize,
    /// Independent insertion stickiness and deletion-edge inclusion.
    affinity: AnchorAffinity,
    delete_behaviour: AnchorDeleteBehaviour,
    /// Direct ownership or the pair owning this endpoint.
    user: AnchorUser,
}

/// An opaque group of anchors sharing a boundary. Membership can change, and
/// the handle is valid only while at least one member remains in its model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct CoincidentAnchors(BoundaryHandle);

impl CoincidentAnchorsHandle for CoincidentAnchors {}

/// Normalize two intervals and return their nonempty overlap; touching endpoints yield None.
fn intersect_intervals<T: Copy + Ord>(a: (T, T), b: (T, T)) -> Option<(T, T)> {
    let start = a.0.min(a.1).max(b.0.min(b.1));
    let end = a.0.max(a.1).min(b.0.max(b.1));
    (start < end).then_some((start, end))
}

/// Normalize and unite touching or overlapping intervals.
///
/// Ignore an empty operand; two empty operands choose the earlier coordinate.
/// Disjoint nonempty intervals yield None.
fn unite_intervals<T: Copy + Ord>(a: (T, T), b: (T, T)) -> Option<(T, T)> {
    let (a_start, a_end) = (a.0.min(a.1), a.0.max(a.1));
    let (b_start, b_end) = (b.0.min(b.1), b.0.max(b.1));
    if a_start == a_end {
        return Some(if b_start == b_end {
            let position = a_start.min(b_start);
            (position, position)
        } else {
            (b_start, b_end)
        });
    }
    if b_start == b_end {
        return Some((a_start, a_end));
    }
    if a_start.max(b_start) > a_end.min(b_end) {
        return None;
    }
    Some((a_start.min(b_start), a_end.max(b_end)))
}

fn offset_position<U: TextUnit>(base: AbsolutePosition<U>, offset: i32) -> AbsolutePosition<U> {
    AbsolutePosition::new(
        base.raw
            .checked_add_signed(offset)
            .expect("position is out of bounds"),
    )
}

/// Test complete pair containment, including empty pairs only at positions in the nonempty query interval.
fn pair_within_span(start: u32, end: u32, pair_start: u32, pair_end: u32) -> bool {
    // Empty pairs are included only when their position is in [start, end).
    start < end && start <= pair_start && pair_start < end && pair_end <= end
}

/// Test pair enclosure; an empty query uses half-open position containment.
fn pair_encloses_span(start: u32, end: u32, pair_start: u32, pair_end: u32) -> bool {
    pair_start <= start
        && if start == end {
            start < pair_end
        } else {
            end <= pair_end
        }
}

/// Ownership of an anchor: direct caller ownership or one endpoint of a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorUser {
    /// The caller owns this anchor independently of any pair.
    Direct,
    /// This anchor is an endpoint owned by the specified pair.
    Pair(Pair),
}

// Only a start cut whose entire group stays before inserted text can
// participate in a leaf replacement without changing anchor ownership.
fn preserves_start_cut<'a>(
    anchors: &'a SlabPool<AnchorEntry>,
    groups: &'a SlabArray<SmallVec<Anchor, 1>>,
) -> impl Fn(BoundaryHandle) -> bool + Copy + 'a {
    move |boundary| {
        let group = groups.get_strict(boundary.as_usize());
        group
            .iter()
            .all(|anchor| anchors.get_strict(anchor.as_usize()).affinity == AnchorAffinity::Before)
    }
}

/// The two endpoint anchors owned by a pair.
#[derive(Debug, Clone)]
struct PairEntry {
    /// Start-role anchor owned by this pair.
    start: Anchor,
    /// End-role anchor owned by this pair.
    end: Anchor,
}

// Keep an anchor-relative origin when the input supplies one, so relative
// queries can use the BST's finger navigation instead of restarting at root.
/// Private position adapter retaining an anchor-relative navigation origin.
///
/// The optional boundary and signed displacement avoid a root search when possible.
/// A missing boundary makes the displacement an absolute document coordinate.
trait QueryOrigin<S: TextSegment, U: TextUnit, const MAX_WEIGHT: u32>: TextPosition {
    /// Return an optional retained-boundary origin and a signed displacement in U.
    ///
    /// A missing origin denotes an absolute coordinate. Extents retain their base
    /// origin and add their displacement instead of restarting navigation.
    fn query_origin(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (Option<BoundaryHandle>, i64)
    where
        S::Summary: SizeIn<U>;
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition + Into<Anchor>, U: TextUnit>
    QueryOrigin<S, U, MAX_WEIGHT> for P
{
    /// Return an optional retained-boundary origin and a signed displacement in U.
    ///
    /// A missing origin denotes an absolute coordinate. Extents retain their base
    /// origin and add their displacement instead of restarting navigation.
    fn query_origin(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (Option<BoundaryHandle>, i64)
    where
        S::Summary: SizeIn<U>,
    {
        match self.into() {
            Anchor::START_SENTINEL => (None, 0),
            Anchor::END_SENTINEL => (None, i64::from(model.bst.size_in::<U>())),
            anchor => (Some(model.boundary_of(anchor)), 0),
        }
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> QueryOrigin<S, U, MAX_WEIGHT>
    for AbsolutePosition<U>
{
    /// Return an optional retained-boundary origin and a signed displacement in U.
    ///
    /// A missing origin denotes an absolute coordinate. Extents retain their base
    /// origin and add their displacement instead of restarting navigation.
    fn query_origin(self, _: &AnchorBst<S, MAX_WEIGHT>) -> (Option<BoundaryHandle>, i64)
    where
        S::Summary: SizeIn<U>,
    {
        (None, i64::from(self.raw))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: QueryOrigin<S, U, MAX_WEIGHT>, U: TextUnit>
    QueryOrigin<S, U, MAX_WEIGHT> for Extent<P, U>
{
    /// Return an optional retained-boundary origin and a signed displacement in U.
    ///
    /// A missing origin denotes an absolute coordinate. Extents retain their base
    /// origin and add their displacement instead of restarting navigation.
    fn query_origin(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (Option<BoundaryHandle>, i64)
    where
        S::Summary: SizeIn<U>,
    {
        let (boundary, offset) = self.base.query_origin(model);
        (
            boundary,
            offset
                .checked_add(i64::from(self.offset.raw))
                .expect("position is out of bounds"),
        )
    }
}

/// Private adapter resolving a span to two absolute query coordinates.
///
/// OffsetSpan and Extent evaluate their common base once. Normalization and final
/// document-bound checks are performed by the query entry point.
trait QuerySpanBounds<S: TextSegment, U: TextUnit, const MAX_WEIGHT: u32>: TextSpan {
    /// Resolve both span coordinates in U while retaining one shared base where the representation supplies it.
    fn query_bounds(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (u32, u32)
    where
        S::Summary: SizeIn<U>;
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: QueryOrigin<S, U, MAX_WEIGHT>, U: TextUnit>
    QuerySpanBounds<S, U, MAX_WEIGHT> for BoundsSpan<P>
{
    /// Resolve both span coordinates in U while retaining one shared base where the representation supplies it.
    fn query_bounds(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (u32, u32)
    where
        S::Summary: SizeIn<U>,
    {
        let first = self.start.query_origin(model);
        let second = self.end.query_origin(model);
        if first.0 == second.0 {
            let base = first.0.map_or(0, |boundary| {
                i64::from(model.bst.resolve_boundary::<U>(boundary))
            });
            return (
                u32::try_from(base + first.1).expect("position is out of bounds"),
                u32::try_from(base + second.1).expect("position is out of bounds"),
            );
        }
        (
            model.query_origin_position::<U>(first),
            model.query_origin_position::<U>(second),
        )
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: QueryOrigin<S, U, MAX_WEIGHT>, U: TextUnit>
    QuerySpanBounds<S, U, MAX_WEIGHT> for OffsetSpan<P, U>
{
    /// Resolve both span coordinates in U while retaining one shared base where the representation supplies it.
    fn query_bounds(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (u32, u32)
    where
        S::Summary: SizeIn<U>,
    {
        let base = model.query_origin_position::<U>(self.base.query_origin(model));
        (
            base.checked_add_signed(self.start.raw)
                .expect("position is out of bounds"),
            base.checked_add_signed(self.end.raw)
                .expect("position is out of bounds"),
        )
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: QueryOrigin<S, U, MAX_WEIGHT>, U: TextUnit>
    QuerySpanBounds<S, U, MAX_WEIGHT> for Extent<P, U>
{
    /// Resolve both span coordinates in U while retaining one shared base where the representation supplies it.
    fn query_bounds(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (u32, u32)
    where
        S::Summary: SizeIn<U>,
    {
        OffsetSpan::from(self).query_bounds(model)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> QuerySpanBounds<S, U, MAX_WEIGHT>
    for Pair
{
    /// Resolve both span coordinates in U while retaining one shared base where the representation supplies it.
    fn query_bounds(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (u32, u32)
    where
        S::Summary: SizeIn<U>,
    {
        <BoundsSpan<Anchor> as QuerySpanBounds<S, U, MAX_WEIGHT>>::query_bounds(
            model.pair_anchors(self),
            model,
        )
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> AnchorModel for AnchorBst<S, MAX_WEIGHT> {
    /// A model-local anchor identity, with reserved document-edge sentinels.
    ///
    /// Derived Ord compares handle IDs. Use PositionOperations to compare text
    /// positions. Destroyed handles cannot be reused, even if their pool slot is recycled.
    type Anchor = Anchor;
    /// A model-local span identity owning two endpoint anchors.
    ///
    /// Destroy it through DestroyPair; its endpoint handles are borrowed identities,
    /// not independently destroyable anchors. Derived ordering compares handle IDs.
    type Pair = Pair;
    /// The model's identity for anchors sharing a boundary.
    type CoincidentAnchors = CoincidentAnchors;
}

impl<const MAX_WEIGHT: u32, S: TextSegment> CoincidentAnchorAccess for AnchorBst<S, MAX_WEIGHT> {
    /// Return the current reverse-group identity for a live stored anchor.
    fn try_coincident_anchors_of(
        &self,
        anchor: Anchor,
    ) -> Result<CoincidentAnchors, InvalidHandle> {
        Ok(CoincidentAnchors(self.try_boundary_of(anchor)?))
    }

    fn coincident_anchors_of(&self, anchor: Anchor) -> CoincidentAnchors {
        CoincidentAnchors(self.boundary_of(anchor))
    }

    /// Borrow an iterator over current group members; the group must still be live.
    fn try_coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> Result<impl ExactSizeIterator<Item = Anchor> + '_, InvalidHandle> {
        let entries = self
            .coincident_anchors
            .get(group.0.as_usize())
            .filter(|entries| !entries.is_empty())
            .ok_or(InvalidHandle)?;
        Ok(entries.iter().copied())
    }

    fn coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> impl ExactSizeIterator<Item = Anchor> + '_ {
        let anchors = self.coincident_anchors.get_strict(group.0.as_usize());
        assert!(
            !anchors.is_empty(),
            "coincident anchor group has been released"
        );
        anchors.iter().copied()
    }

    /// Return the pair owning this endpoint, or None for an independently owned anchor.
    fn try_anchor_pair(&self, anchor: Anchor) -> Result<Option<Pair>, InvalidHandle> {
        let entry = self.anchors.get(anchor.as_usize()).ok_or(InvalidHandle)?;
        Ok(match entry.user {
            AnchorUser::Direct => None,
            AnchorUser::Pair(pair) => Some(pair),
        })
    }

    fn anchor_pair(&self, anchor: Anchor) -> Option<Pair> {
        match self.get_anchor_entry(anchor).user {
            AnchorUser::Direct => None,
            AnchorUser::Pair(pair) => Some(pair),
        }
    }
}

/// A model-local anchor identity, with reserved document-edge sentinels.
///
/// Derived Ord compares handle IDs. Use PositionOperations to compare text
/// positions. Destroyed handles cannot be reused, even if their pool slot is recycled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Anchor(NonZeroU32);

impl Anchor {
    /// Wrap an allocated nonzero pool ID. The caller must supply a live, nonzero identity.
    #[inline]
    fn new(x: u32) -> Self {
        Self(NonZeroU32::new(x).expect("pool ID is zero"))
    }

    /// Return the raw stored coordinate or identity.
    #[inline]
    fn get(self) -> u32 {
        self.0.get()
    }

    /// Convert the raw handle/index to the corresponding slab lookup index.
    #[inline]
    fn as_usize(self) -> usize {
        self.get() as usize
    }

    /// Test whether this handle is one of the reserved document-edge identities.
    #[inline]
    fn is_sentinel(self) -> bool {
        self == Self::START_SENTINEL || self == Self::END_SENTINEL
    }
}

impl AnchorHandle for Anchor {
    /// Reserved identity resolving to document end without a stored anchor entry.
    const END_SENTINEL: Self = Self(NonZeroU32::MAX);
    /// Reserved identity resolving to document start without a stored anchor entry.
    const START_SENTINEL: Self = Self(NonZeroU32::new(NonZeroU32::MAX.get() - 1).unwrap());
}

impl TextPosition for Anchor {}

/// A model-local span identity owning two endpoint anchors.
///
/// Destroy it through DestroyPair; its endpoint handles are borrowed identities,
/// not independently destroyable anchors. Derived ordering compares handle IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Pair(NonZeroU32);

impl Pair {
    /// Wrap an allocated nonzero pool ID. The caller must supply a live, nonzero identity.
    #[inline]
    fn new(x: u32) -> Self {
        Self(NonZeroU32::new(x).expect("pool ID is zero"))
    }

    /// Return the raw stored coordinate or identity.
    #[inline]
    fn get(self) -> u32 {
        self.0.get()
    }

    /// Convert the raw handle/index to the corresponding slab lookup index.
    #[inline]
    fn as_usize(self) -> usize {
        self.get() as usize
    }
}

impl PairHandle for Pair {}

impl TextSpan for Pair {}

impl<const MAX_WEIGHT: u32, S: TextSegment> AnchorBst<S, MAX_WEIGHT> {
    /// Resolve an origin/displacement pair to a representable u32 coordinate.
    ///
    /// This checks arithmetic representability; the query or edit entry point checks
    /// the resulting coordinate against document length.
    fn query_origin_position<U: TextUnit>(
        &self,
        (boundary, offset): (Option<BoundaryHandle>, i64),
    ) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        let base = boundary.map_or(0, |boundary| {
            i64::from(self.bst.resolve_boundary::<U>(boundary))
        });
        u32::try_from(base + offset).expect("position is out of bounds")
    }

    /// Resolve a span, normalize endpoint order, and reject endpoints past the document end.
    fn normalized_query_bounds<T: QuerySpanBounds<S, U, MAX_WEIGHT>, U: TextUnit>(
        &self,
        span: T,
    ) -> (u32, u32)
    where
        S::Summary: SizeIn<U>,
    {
        let (start, end) = span.query_bounds(self);
        let bounds = (start.min(end), start.max(end));
        assert!(
            bounds.1 <= self.bst.size_in::<U>(),
            "position is out of bounds"
        );
        bounds
    }

    /// Return the represented length in U.
    #[inline]
    pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
    where
        S::Summary: SizeIn<U>,
    {
        TextSize::new(self.bst.size_in::<U>())
    }

    /// Walk to the nearest anchor boundary or document edge during nearby queries.
    ///
    /// The focus must be a retained, nonsentinel anchor. The cursor borrows the
    /// model for a read pass, keeping its cached positions valid.
    pub fn boundary_cursor<U: TextUnit>(
        &self,
        focus: Anchor,
    ) -> BstBoundaryCursor<'_, S, U, MAX_WEIGHT>
    where
        S::Summary: SizeIn<U>,
    {
        self.bst.boundary_cursor(self.boundary_of(focus))
    }

    /// Borrow an anchor record, panicking if the handle has no allocated slot.
    #[inline]
    fn live_anchor_entry(&self, anchor: Anchor) -> &AnchorEntry {
        self.anchors.get_strict(anchor.as_usize())
    }

    /// Mutably borrow an anchor record, panicking if the handle has no allocated slot.
    #[inline]
    fn live_anchor_entry_mut(&mut self, anchor: Anchor) -> &mut AnchorEntry {
        self.anchors.get_mut_strict(anchor.as_usize())
    }

    /// Borrow a pair record, panicking if the handle has no allocated slot.
    #[inline]
    fn live_pair_entry(&self, pair: Pair) -> &PairEntry {
        self.pairs.get_strict(pair.as_usize())
    }

    /// Borrow a boundary's reverse membership list, panicking if its slot is unallocated.
    #[inline]
    fn live_group(&self, boundary: BoundaryHandle) -> &SmallVec<Anchor, 1> {
        self.coincident_anchors.get_strict(boundary.as_usize())
    }

    /// Mutably borrow a boundary's reverse membership list, panicking if its slot is unallocated.
    #[inline]
    fn live_group_mut(&mut self, boundary: BoundaryHandle) -> &mut SmallVec<Anchor, 1> {
        self.coincident_anchors.get_mut_strict(boundary.as_usize())
    }

    /// Release an anchor pool slot after detaching it from its boundary group.
    #[inline]
    fn release_anchor_entry(&mut self, anchor: Anchor) {
        self.anchors.release_strict(anchor.as_usize());
    }

    /// Borrow structural storage for crate-level rope traversal without exposing
    /// mutable tree access or anchor ownership records.
    pub(crate) fn bst(&self) -> &Bst<S, MAX_WEIGHT> {
        &self.bst
    }

    /// Update a bounded leaf without moving or editing its surrounding cuts.
    pub(super) fn update_cursor_leaf(&mut self, index: NodeIndex, update: impl FnOnce(&mut S)) {
        self.bst.update_cursor_leaf(index, update);
    }

    /// Construct a tree with one owned leaf, an empty prefix, and no allocated boundaries.
    #[inline]
    pub fn with_root(segment: S) -> Self {
        Self::from_bst(Bst::with_root(segment))
    }

    fn from_bst(bst: Bst<S, MAX_WEIGHT>) -> Self {
        Self {
            bst,
            anchors: SlabPool::new(),
            pairs: SlabPool::new(),
            coincident_anchors: SlabArray::new(),
        }
    }
}

impl<const MAX_WEIGHT: u32, U: TextUnit, S: TextSegment>
    BatchCreateAnchors<SortedAbsolutePositionBatch<'_, U>> for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
    S: BytePosition<U>,
{
    /// Write one newly owned anchor per input into out, preserving input order.
    ///
    /// The output must have at least as many slots as the batch. Sorted absolute
    /// batches use shared subtree descent and retain duplicate boundaries separately.
    fn try_batch_create_anchors(
        &mut self,
        batch: &SortedAbsolutePositionBatch<'_, U>,
        out: &mut [Self::Anchor],
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<(), BatchAnchorCreationError> {
        AnchorBst::try_batch_create_anchors(self, batch, out, affinity, delete_behaviour).map_err(
            |error| {
                if error == EditError::OutputTooShort {
                    BatchAnchorCreationError::OutputTooShort
                } else {
                    BatchAnchorCreationError::Create {
                        completed: 0,
                        error: error.into(),
                    }
                }
            },
        )
    }

    fn batch_create_anchors(
        &mut self,
        batch: &SortedAbsolutePositionBatch<'_, U>,
        out: &mut [Self::Anchor],
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> () {
        let positions = batch.as_raw_ref();
        assert!(out.len() >= positions.len(), "output buffer is too short");
        assert!(
            positions
                .last()
                .is_none_or(|&at| at <= self.bst.size_in::<U>()),
            "position is out of bounds"
        );
        {
            // Both handle types are transparent NonZeroU32 wrappers. Borrow the
            // storage for boundary output, then end that borrow before replacing
            // the handles with anchors in place.
            let buffer = unsafe {
                slice::from_raw_parts_mut(
                    out.as_mut_ptr().cast::<MaybeUninit<BoundaryHandle>>(),
                    positions.len(),
                )
            };
            self.bst.create_boundary_at_known_sorted_positions::<U>(
                positions,
                OutputBuffer::new(buffer),
            );
        }
        for i in 0..positions.len() {
            // Every requested slot was initialized by the boundary batch above.
            let boundary = unsafe { out.as_ptr().add(i).cast::<BoundaryHandle>().read() };
            out[i] = self.acquire_anchor(boundary, affinity, delete_behaviour);
        }
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> DestroyAnchor for AnchorBst<S, MAX_WEIGHT> {
    /// Release an independently owned anchor; pair endpoints must instead be destroyed through their pair.
    fn try_destroy_anchor(&mut self, anchor: Self::Anchor) -> Result<(), DestroyAnchorError> {
        AnchorBst::try_destroy_anchor(self, anchor).map_err(Into::into)
    }

    fn destroy_anchor(&mut self, anchor: Self::Anchor) -> () {
        assert_eq!(
            self.get_anchor_entry(anchor).user,
            AnchorUser::Direct,
            "owned anchors must be destroyed through their pair"
        );
        self.release_anchor(anchor);
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> DestroyPair for AnchorBst<S, MAX_WEIGHT> {
    /// Remove a live pair and release both owned endpoint anchors.
    #[inline]
    fn try_destroy_pair(&mut self, pair: Self::Pair) -> Result<(), InvalidHandle> {
        AnchorBst::try_destroy_pair(self, pair).map_err(|_| InvalidHandle)
    }

    fn destroy_pair(&mut self, pair: Self::Pair) -> () {
        let entry = self.take_pair_entry(pair);
        self.release_anchor(entry.start);
        self.release_anchor(entry.end);
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> PairAnchors for AnchorBst<S, MAX_WEIGHT> {
    /// Return the endpoint identities owned by a live pair without transferring ownership.
    #[inline]
    fn try_pair_anchors(
        &self,
        pair: Self::Pair,
    ) -> Result<BoundsSpan<Self::Anchor>, InvalidHandle> {
        let pair = self.pairs.get(pair.as_usize()).ok_or(InvalidHandle)?;
        Ok(BoundsSpan::new(pair.start, pair.end))
    }

    fn pair_anchors(&self, pair: Self::Pair) -> BoundsSpan<Self::Anchor> {
        let pair = self.get_pair_entry(pair);
        BoundsSpan::new(pair.start, pair.end)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> AnchorBst<S, MAX_WEIGHT> {
    /// Use boundary-relative navigation when its displacement fits i32, otherwise query an absolute coordinate.
    fn query_from_origin<U: TextUnit>(
        &self,
        (boundary, offset): (Option<BoundaryHandle>, i64),
    ) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        if let Some(boundary) = boundary {
            if let Ok(offset) = i32::try_from(offset) {
                return self.bst.query_boundary_at_offset::<U>(boundary, offset);
            }
        }
        let position = self.query_origin_position::<U>((boundary, offset));
        self.bst.query_position::<U>(position)
    }

    /// Project raw surrounding boundary handles to coincident-group identities without enumerating members.
    fn surrounding_groups<U: TextUnit>(
        query: &BoundaryQueryResult,
    ) -> SurroundingAnchors<CoincidentAnchors, U> {
        SurroundingAnchors {
            left: AnchorDistance::new(
                query.left.boundary.map(CoincidentAnchors),
                TextSize::new(query.left.distance),
            ),
            right: AnchorDistance::new(
                query.right.boundary.map(CoincidentAnchors),
                TextSize::new(query.right.distance),
            ),
        }
    }

    /// Collect live pairs containing the position under half-open containment.
    fn pairs_at_position<U: TextUnit>(&self, position: u32) -> Box<[Pair]>
    where
        S::Summary: SizeIn<U>,
    {
        self.matching_pairs::<U>(|start, end| start <= position && position < end)
    }

    /// Resolve every live pair once and visit its normalized endpoints in U.
    fn visit_pairs<U: TextUnit>(&self, mut visit: impl FnMut(Pair, u32, u32))
    where
        S::Summary: SizeIn<U>,
    {
        for (index, entry) in &self.pairs {
            let pair = Pair::new(u32::try_from(index).expect("pair ID overflow"));
            // SAFETY: Live pair records own both endpoint anchors.
            let (start, end) = unsafe {
                (
                    self.live_anchor_position::<U>(entry.start),
                    self.live_anchor_position::<U>(entry.end),
                )
            };
            visit(pair, start.min(end), start.max(end));
        }
    }

    /// Collect pair identities whose resolved, normalized bounds satisfy the supplied predicate.
    fn matching_pairs<U: TextUnit>(&self, mut matches: impl FnMut(u32, u32) -> bool) -> Box<[Pair]>
    where
        S::Summary: SizeIn<U>,
    {
        let mut pairs = Vec::new();
        self.visit_pairs::<U>(|pair, start, end| {
            if matches(start, end) {
                pairs.push(pair);
            }
        });
        pairs.into_boxed_slice()
    }

    /// A contained pair has an earlier endpoint in the requested window.
    /// Use the existing cut groups as an index, with no upkeep during edits.
    fn contained_pairs<U: TextUnit>(&self, start: u32, end: u32) -> Box<[Pair]>
    where
        S::Summary: SizeIn<U>,
    {
        if self.pairs.is_empty() || start == end {
            return Box::new([]);
        }
        // Small pools and whole-document queries can use native pool iteration.
        if self.pairs.len() <= 16 || (start == 0 && end == self.size_in::<U>().raw) {
            return self.matching_pairs::<U>(|a, b| pair_within_span(start, end, a, b));
        }
        let mut matches = Vec::new();
        self.bst
            .visit_cut_positions::<U>(start, end, |boundary, position| {
                for &anchor in self.coincident_anchors.get_strict(boundary.as_usize()) {
                    // SAFETY: Every reverse-group member has a live anchor entry.
                    let owner = self.live_anchor_entry(anchor).user;
                    let AnchorUser::Pair(pair) = owner else {
                        continue;
                    };
                    // SAFETY: The active member is owned by an occupied pair entry.
                    let entry = self.live_pair_entry(pair);
                    let first_role = entry.start == anchor;
                    let other = if first_role { entry.end } else { entry.start };
                    // SAFETY: The live pair owns this endpoint, which retains its boundary.
                    let other = self.live_anchor_entry(other).boundary;
                    let other = if other == boundary {
                        position
                    } else {
                        let node = unsafe { self.bst.live_boundary_node(other) };
                        self.bst.resolve_boundary_node::<U>(node)
                    };
                    if other <= end && (position < other || (position == other && first_role)) {
                        matches.push(pair);
                    }
                }
            });
        // Match the ascending handle order of pool iteration.
        matches.sort_unstable_by_key(|pair| pair.as_usize());
        matches.into_boxed_slice()
    }

    /// Collect anchors on cuts in [start, end) using subtree pruning and the reverse group index.
    fn anchors_in_span<U: TextUnit>(&self, start: u32, end: u32) -> Box<[Anchor]>
    where
        S::Summary: SizeIn<U>,
    {
        let mut anchors = Vec::new();
        self.bst
            .visit_boundaries_in_span::<U>(start, end, |boundary| {
                if let Some(group) = self.coincident_anchors.get(boundary.as_usize()) {
                    anchors.extend_from_slice(group);
                }
            });
        anchors.into_boxed_slice()
    }

    /// Destroy an independently owned anchor, or report why the handle cannot be released.
    pub fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), EditError> {
        let entry = self
            .anchors
            .get(anchor.as_usize())
            .ok_or(EditError::InvalidHandle)?;
        if entry.user != AnchorUser::Direct {
            return Err(EditError::PairOwnedAnchor);
        }
        self.release_anchor(anchor);
        Ok(())
    }

    /// Destroy a pair and its endpoints, or report a vacant pair handle.
    pub fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), EditError> {
        let entry = self
            .pairs
            .take(pair.as_usize())
            .ok_or(EditError::InvalidHandle)?;
        self.release_anchor(entry.start);
        self.release_anchor(entry.end);
        Ok(())
    }

    /// Create an anchor at a checked absolute coordinate.
    pub fn try_create_anchor<U: TextUnit>(
        &mut self,
        position: AbsolutePosition<U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let boundary = self
            .bst
            .try_create_boundary_at_absolute_position::<U>(position.raw)?;
        Ok(self.acquire_anchor(boundary, affinity, delete_behaviour))
    }

    /// Create anchors at checked sorted coordinates.
    pub fn try_batch_create_anchors<U: TextUnit>(
        &mut self,
        batch: &SortedAbsolutePositionBatch<'_, U>,
        out: &mut [Anchor],
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let positions = batch.as_raw_ref();
        if out.len() < positions.len() {
            return Err(EditError::OutputTooShort);
        }
        {
            // The two handles have the same transparent NonZeroU32 layout.
            // Prevalidation finishes before the tree writes any output.
            let buffer = unsafe {
                slice::from_raw_parts_mut(
                    out.as_mut_ptr().cast::<MaybeUninit<BoundaryHandle>>(),
                    positions.len(),
                )
            };
            self.bst
                .try_create_boundary_at_known_sorted_positions::<U>(
                    positions,
                    OutputBuffer::new(buffer),
                )?;
        }
        for slot in &mut out[..positions.len()] {
            // SAFETY: A successful batch wrote one boundary into each slot.
            let boundary = unsafe { (slot as *mut Anchor).cast::<BoundaryHandle>().read() };
            *slot = self.acquire_anchor(boundary, affinity, delete_behaviour);
        }
        Ok(())
    }

    /// Create a pair after checking both absolute endpoints and their shared reference use.
    pub fn try_create_pair<U: TextUnit>(
        &mut self,
        bounds: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Pair, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.try_create_pair_impl::<U, false>(bounds, affinity, delete_behaviour)
    }

    fn try_create_pair_in_bounds<U: TextUnit>(
        &mut self,
        bounds: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Pair, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.try_create_pair_impl::<U, true>(bounds, affinity, delete_behaviour)
    }

    fn try_create_pair_impl<U: TextUnit, const BOUNDS_CHECKED: bool>(
        &mut self,
        bounds: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Pair, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let reversed = bounds.start.raw > bounds.end.raw;
        let positions = [
            bounds.start.raw.min(bounds.end.raw),
            bounds.start.raw.max(bounds.end.raw),
        ];
        let mut slots = [MaybeUninit::uninit(); 2];
        if BOUNDS_CHECKED {
            self.bst
                .try_create_boundary_at_known_sorted_positions_in_bounds::<U>(
                    &positions,
                    OutputBuffer::new(&mut slots),
                )?;
        } else {
            self.bst.try_create_boundary_at_sorted_positions::<U>(
                &positions,
                OutputBuffer::new(&mut slots),
            )?;
        }
        // The successful raw batch initialized both output slots.
        let [mut start, mut end] = slots.map(|slot| unsafe { slot.assume_init() });
        if reversed {
            std::mem::swap(&mut start, &mut end);
        }
        let (start_affinity, end_affinity) = affinity.anchors();
        let start = self.acquire_anchor(start, start_affinity, delete_behaviour);
        let end = self.acquire_anchor(end, end_affinity, delete_behaviour);
        Ok(self.own_pair(start, end))
    }

    fn create_pair_in_bounds<U: TextUnit>(
        &mut self,
        bounds: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Pair
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let (start_affinity, end_affinity) = affinity.anchors();
        let start = self.bst.create_boundary_at_in_bounds::<U>(bounds.start.raw);
        let end = self.bst.create_boundary_at_in_bounds::<U>(bounds.end.raw);
        let start = self.acquire_anchor(start, start_affinity, delete_behaviour);
        let end = self.acquire_anchor(end, end_affinity, delete_behaviour);
        self.own_pair(start, end)
    }

    fn own_pair(&mut self, start: Anchor, end: Anchor) -> Pair {
        let id = self.pairs.acquire(PairEntry { start, end });
        let pair = Pair::new(u32::try_from(id).expect("pair ID overflow"));
        // The two live endpoints are independently owned until this transfer.
        self.live_anchor_entry_mut(start).user = AnchorUser::Pair(pair);
        self.live_anchor_entry_mut(end).user = AnchorUser::Pair(pair);
        pair
    }

    // Each caller supplies one boundary reference for the new anchor to own.
    /// Allocate an anchor and register it in its boundary's reverse membership list.
    ///
    /// The caller transfers one retained boundary reference to the new anchor; this
    /// helper does not acquire an additional reference.
    fn acquire_anchor(
        &mut self,
        boundary: BoundaryHandle,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        let index = boundary.as_usize();
        while self.coincident_anchors.len() < index {
            self.coincident_anchors.grow_with_default();
        }
        let group = self.coincident_anchors.get_mut_strict(index);
        let group_slot = group.len();
        let id = self.anchors.acquire(AnchorEntry {
            boundary,
            group_slot,
            affinity,
            delete_behaviour,
            user: AnchorUser::Direct,
        });
        let id = u32::try_from(id).expect("anchor ID overflow");
        assert!(
            id < Anchor::START_SENTINEL.get(),
            "anchor ID overlaps reserved sentinels"
        );
        let anchor = Anchor::new(id);
        group.push(anchor);
        anchor
    }

    // The key orders endpoints without resolving summaries. None identifies a
    // sentinel, which resolves separately to zero or the document's size.
    /// Return an in-order key and optional node location without resolving summaries.
    ///
    /// Sentinels have no node and use the reserved minimum/maximum keys.
    fn anchor_position(&self, anchor: Anchor) -> (u64, Option<NodeIndex>) {
        match anchor {
            Anchor::START_SENTINEL => (0, None),
            Anchor::END_SENTINEL => (u64::MAX, None),
            _ => {
                let boundary = self.boundary_of(anchor);
                // SAFETY: The checked live anchor retains the cut.
                let node = unsafe { self.bst.live_boundary_node(boundary) };
                (node.order_key(), Some(node))
            }
        }
    }

    /// Normalize anchor bounds using topology keys without reading their numeric offsets.
    fn ordered_span_positions(
        &self,
        span: BoundsSpan<Anchor>,
    ) -> ((u64, Option<NodeIndex>), (u64, Option<NodeIndex>)) {
        let start = self.anchor_position(span.start);
        let end = self.anchor_position(span.end);
        if start <= end {
            (start, end)
        } else {
            (end, start)
        }
    }

    /// Resolve only selected topology endpoints, reusing the result for identical endpoints.
    fn resolve_anchor_positions<U: TextUnit>(
        &self,
        start: (u64, Option<NodeIndex>),
        end: (u64, Option<NodeIndex>),
    ) -> BoundsSpan<AbsolutePosition<U>>
    where
        S::Summary: SizeIn<U>,
    {
        let resolve = |(key, node)| {
            AbsolutePosition::new(match node {
                Some(node) => self.bst.resolve_boundary_node::<U>(node),
                None if key == 0 => 0,
                None => self.bst.size_in::<U>(),
            })
        };
        let start_pos = resolve(start);
        let end_pos = if start == end {
            start_pos
        } else {
            resolve(end)
        };
        BoundsSpan::new(start_pos, end_pos)
    }

    /// Resolve an endpoint already known to be owned by a live pair.
    ///
    /// # Safety
    /// The tree must be usable and the anchor slot must be occupied.
    unsafe fn live_anchor_position<U: TextUnit>(&self, anchor: Anchor) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        let entry = self.live_anchor_entry(anchor);
        let node = unsafe { self.bst.live_boundary_node(entry.boundary) };
        self.bst.resolve_boundary_node::<U>(node)
    }

    /// Borrow a live stored anchor entry; sentinel anchors are rejected because they have no pool entry.
    #[inline]
    fn get_anchor_entry(&self, anchor: Anchor) -> &AnchorEntry {
        assert!(
            !anchor.is_sentinel(),
            "sentinel anchors do not have stored anchor entries"
        );
        &self.anchors[anchor.as_usize()]
    }

    fn try_boundary_of(&self, anchor: Anchor) -> Result<BoundaryHandle, InvalidHandle> {
        self.anchors
            .get(anchor.as_usize())
            .map(|entry| entry.boundary)
            .ok_or(InvalidHandle)
    }

    fn shift_checked<U: TextUnit>(
        &self,
        at: AbsolutePosition<U>,
        offset: TextOffset<U>,
    ) -> Result<AbsolutePosition<U>, PositionError>
    where
        S::Summary: SizeIn<U>,
    {
        at.checked_shift(offset)
            .filter(|at| at.raw <= self.bst.size_in::<U>())
            .ok_or(PositionError::OutOfBounds)
    }

    fn check_row(&self, row: Row) -> Result<(), PositionError>
    where
        S::Summary: LineSummary,
    {
        if row.get() > self.bst.line_breaks() {
            return Err(PositionError::OutOfBounds);
        }
        Ok(())
    }

    /// Return the structural boundary owned by a live, nonsentinel anchor.
    #[inline]
    fn boundary_of(&self, anchor: <Self as AnchorModel>::Anchor) -> BoundaryHandle {
        self.get_anchor_entry(anchor).boundary
    }

    /// Remove an anchor from its reverse list and repair a swapped member's slot.
    ///
    /// Return the old boundary without releasing its reference or freeing the anchor.
    fn detach_anchor_group(&mut self, anchor: Anchor) -> BoundaryHandle {
        let entry = self.get_anchor_entry(anchor);
        let (boundary, slot) = (entry.boundary, entry.group_slot);
        // SAFETY: A checked live anchor has a reverse-group slot.
        let moved = {
            let group = self.live_group_mut(boundary);
            debug_assert_eq!(group[slot], anchor);
            group.swap_remove(slot);
            let moved = group.get(slot).copied();
            if group.is_empty() && group.is_spilled() {
                // Drop the allocation before the boundary ID can be reused.
                *group = SmallVec::new();
            }
            moved
        };
        if let Some(moved) = moved {
            // SAFETY: The swapped value is another live member of this group.
            self.live_anchor_entry_mut(moved).group_slot = slot;
        }
        boundary
    }

    /// Move an anchor to another reverse group, retaining the destination.
    ///
    /// Return its still-retained old boundary for immediate or deferred release;
    /// return None when it already belongs to the destination.
    fn rebind_anchor_group(
        &mut self,
        anchor: Anchor,
        boundary: BoundaryHandle,
    ) -> Option<BoundaryHandle> {
        if self.boundary_of(anchor) == boundary {
            return None;
        }
        while self.coincident_anchors.len() < boundary.as_usize() {
            self.coincident_anchors.grow_with_default();
        }
        self.bst.retain_boundary(boundary);
        let old_boundary = self.detach_anchor_group(anchor);
        // SAFETY: The destination index was reserved before retaining the cut.
        let slot = self.live_group(boundary).len();
        // SAFETY: Detaching checked the anchor without freeing its entry.
        let entry = self.live_anchor_entry_mut(anchor);
        entry.boundary = boundary;
        entry.group_slot = slot;
        self.live_group_mut(boundary).push(anchor);
        Some(old_boundary)
    }

    /// Move an anchor to a new boundary and immediately release its old boundary reference.
    fn rebind_anchor_boundary(&mut self, anchor: Anchor, boundary: BoundaryHandle) {
        if let Some(old_boundary) = self.rebind_anchor_group(anchor, boundary) {
            // SAFETY: Rebinding returned the still-retained old boundary.
            unsafe { self.bst.release_live_boundary(old_boundary) };
        }
    }

    /// Remove an anchor and return its cut if its final reference was released.
    fn release_anchor_deferred(&mut self, anchor: Anchor) -> Option<BoundaryHandle> {
        let boundary = self.detach_anchor_group(anchor);
        // SAFETY: Detaching checked the anchor without freeing its entry.
        self.release_anchor_entry(anchor);
        self.bst
            .release_boundary_deferred(boundary)
            .then_some(boundary)
    }

    /// Detach and free an anchor, immediately releasing its boundary reference.
    #[inline]
    fn release_anchor(&mut self, anchor: Anchor) -> () {
        let boundary = self.detach_anchor_group(anchor);
        // SAFETY: Detaching checked the anchor without freeing its entry.
        self.release_anchor_entry(anchor);
        // SAFETY: The removed anchor owned this reference until release.
        unsafe { self.bst.release_live_boundary(boundary) };
    }

    /// Borrow the ownership record of a live pair in this model.
    #[inline]
    fn get_pair_entry(&self, pair: Pair) -> &PairEntry {
        &self.pairs[pair.as_usize()]
    }

    /// Remove a pair's record. The caller releases its endpoint anchors.
    fn take_pair_entry(&mut self, pair: Pair) -> PairEntry {
        self.pairs.take_strict(pair.as_usize())
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: QueryOrigin<S, U, MAX_WEIGHT>, U: TextUnit>
    PositionQuery<P, U> for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Return exact and surrounding relations for a position in the selected query unit.
    fn query_position(&mut self, pos: P) -> PositionQueryResult<Self, U> {
        let query = self.query_from_origin::<U>(pos.query_origin(self));
        PositionQueryResult {
            at: query.at.map(|boundary| AtRelation {
                anchors: CoincidentAnchors(boundary),
            }),
            between: BetweenRelation {
                surrounding_anchors: Self::surrounding_groups::<U>(&query),
                pairs: self.pairs_at_position::<U>(query.position),
            },
        }
    }

    /// Return strict neighboring groups with distances in U, without requiring pair results.
    fn query_position_surrounding(&mut self, pos: P) -> SurroundingAnchors<CoincidentAnchors, U> {
        let query = self.query_from_origin::<U>(pos.query_origin(self));
        Self::surrounding_groups::<U>(&query)
    }

    /// Return the exact coincident group, if any, without retaining it.
    fn query_position_at(&mut self, pos: P) -> Option<AtRelation<Self>> {
        let origin = pos.query_origin(self);
        let boundary = match origin {
            (Some(boundary), 0) => Some(boundary),
            (None, offset) => self.bst.boundary_at_position::<U>(
                u32::try_from(offset).expect("position is out of bounds"),
            ),
            _ => self.query_from_origin::<U>(origin).at,
        };
        boundary.map(|boundary| AtRelation {
            anchors: CoincidentAnchors(boundary),
        })
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, T: QuerySpanBounds<S, U, MAX_WEIGHT>, U: TextUnit>
    SpanQuery<T, U> for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Query normalized span bounds, endpoint relations, and contained/enclosing identities.
    fn query_span(&mut self, span: T) -> SpanQueryResult<Self, U> {
        let (start, end) = self.normalized_query_bounds::<T, U>(span);
        let (left, right) = self.bst.query_span::<U>(start, end);
        let left_surrounding = Self::surrounding_groups::<U>(&left);
        let right_surrounding = Self::surrounding_groups::<U>(&right);
        let surrounding = SurroundingAnchors {
            left: left_surrounding.left,
            right: right_surrounding.right,
        };

        // Resolve each live pair once for all four relations, rather than
        // invoking the two full position queries and scanning pairs repeatedly.
        let mut contained = Vec::new();
        let mut enclosing = Vec::new();
        let mut at_left = Vec::new();
        let mut at_right = Vec::new();
        self.visit_pairs::<U>(|pair, pair_start, pair_end| {
            if pair_within_span(start, end, pair_start, pair_end) {
                contained.push(pair);
            }
            if pair_encloses_span(start, end, pair_start, pair_end) {
                enclosing.push(pair);
            }
            if pair_start <= start && start < pair_end {
                at_left.push(pair);
            }
            if pair_start <= end && end < pair_end {
                at_right.push(pair);
            }
        });

        SpanQueryResult {
            contains: ContainsRelation {
                anchors: AnchorContainsRelation(self.anchors_in_span::<U>(start, end)),
                pairs: PairContainsRelation(contained.into_boxed_slice()),
            },
            left: PositionQueryResult {
                at: left.at.map(|boundary| AtRelation {
                    anchors: CoincidentAnchors(boundary),
                }),
                between: BetweenRelation {
                    surrounding_anchors: left_surrounding,
                    pairs: at_left.into_boxed_slice(),
                },
            },
            right: PositionQueryResult {
                at: right.at.map(|boundary| AtRelation {
                    anchors: CoincidentAnchors(boundary),
                }),
                between: BetweenRelation {
                    surrounding_anchors: right_surrounding,
                    pairs: at_right.into_boxed_slice(),
                },
            },
            between: BetweenRelation {
                surrounding_anchors: surrounding,
                pairs: enclosing.into_boxed_slice(),
            },
        }
    }

    /// Collect anchors and pairs contained by the normalized span.
    fn query_span_contains(&mut self, span: T) -> ContainsRelation<Self> {
        let (start, end) = self.normalized_query_bounds::<T, U>(span);
        let pairs = self.contained_pairs::<U>(start, end);
        ContainsRelation {
            anchors: AnchorContainsRelation(self.anchors_in_span::<U>(start, end)),
            pairs: PairContainsRelation(pairs),
        }
    }

    /// Collect anchors in the normalized half-open span without requiring pair results.
    fn query_span_contains_anchors(&mut self, span: T) -> AnchorContainsRelation<Anchor> {
        let (start, end) = self.normalized_query_bounds::<T, U>(span);
        AnchorContainsRelation(self.anchors_in_span::<U>(start, end))
    }

    /// Collect wholly contained pairs; empty query spans contain no pairs.
    fn query_span_contains_pairs(&mut self, span: T) -> PairContainsRelation<Pair> {
        let (start, end) = self.normalized_query_bounds::<T, U>(span);
        PairContainsRelation(self.contained_pairs::<U>(start, end))
    }

    /// Return the outer strict neighbors and pairs enclosing the complete span.
    fn query_span_between(&mut self, span: T) -> BetweenRelation<Self, U> {
        let (start, end) = self.normalized_query_bounds::<T, U>(span);
        let (left, right) = self.bst.query_span::<U>(start, end);
        BetweenRelation {
            surrounding_anchors: SurroundingAnchors {
                left: AnchorDistance::new(
                    left.left.boundary.map(CoincidentAnchors),
                    TextSize::new(left.left.distance),
                ),
                right: AnchorDistance::new(
                    right.right.boundary.map(CoincidentAnchors),
                    TextSize::new(right.right.distance),
                ),
            },
            pairs: self.matching_pairs::<U>(|pair_start, pair_end| {
                pair_encloses_span(start, end, pair_start, pair_end)
            }),
        }
    }

    /// Return strict neighbors outside normalized span bounds without scanning pair ownership.
    fn query_span_surrounding(&mut self, span: T) -> SurroundingAnchors<CoincidentAnchors, U> {
        let (start, end) = self.normalized_query_bounds::<T, U>(span);
        let (left, right) = self.bst.query_span::<U>(start, end);
        SurroundingAnchors {
            left: AnchorDistance::new(
                left.left.boundary.map(CoincidentAnchors),
                TextSize::new(left.left.distance),
            ),
            right: AnchorDistance::new(
                right.right.boundary.map(CoincidentAnchors),
                TextSize::new(right.right.distance),
            ),
        }
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, T: TextPosition + Into<Anchor>, U: TextUnit>
    PositionResolution<T, U> for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(&self, pos: T) -> Result<AbsolutePosition<U>, PositionError> {
        let raw = match pos.into() {
            Anchor::START_SENTINEL => 0,
            Anchor::END_SENTINEL => self.bst.size_in::<U>(),
            anchor => {
                let boundary = self.try_boundary_of(anchor)?;
                // SAFETY: This live anchor owns a reference to the cut.
                let node = unsafe { self.bst.live_boundary_node(boundary) };
                self.bst.resolve_boundary_node::<U>(node)
            }
        };
        Ok(AbsolutePosition::new(raw))
    }

    fn resolve_position(&self, pos: T) -> AbsolutePosition<U> {
        let anchor = pos.into();
        let raw = match anchor {
            Anchor::START_SENTINEL => 0,
            Anchor::END_SENTINEL => self.bst.size_in::<U>(),
            _ => {
                let boundary = self.boundary_of(anchor);
                // SAFETY: The checked live anchor retains the cut.
                let node = unsafe { self.bst.live_boundary_node(boundary) };
                self.bst.resolve_boundary_node::<U>(node)
            }
        };
        AbsolutePosition::new(raw)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> PositionResolution<AbsolutePosition<U>, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(
        &self,
        pos: AbsolutePosition<U>,
    ) -> Result<AbsolutePosition<U>, PositionError> {
        (pos.raw <= self.bst.size_in::<U>())
            .then_some(pos)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, pos: AbsolutePosition<U>) -> AbsolutePosition<U> {
        assert!(
            pos.raw <= self.bst.size_in::<U>(),
            "position is out of bounds"
        );
        pos
    }
}

impl<const MAX_WEIGHT: u32, S: LineLookup<U>, U: TextUnit> PositionResolution<LineStart, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U> + LineSummary,
{
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(&self, pos: LineStart) -> Result<AbsolutePosition<U>, PositionError> {
        self.bst
            .try_resolve_line_start::<U>(pos.row().get())
            .map(AbsolutePosition::new)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, pos: LineStart) -> AbsolutePosition<U> {
        AbsolutePosition::new(self.bst.resolve_line_start::<U>(pos.row().get()))
    }
}

impl<const MAX_WEIGHT: u32, S: LineLookup<U>, U: TextUnit> PositionResolution<LineEnd, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U> + LineSummary,
{
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(&self, pos: LineEnd) -> Result<AbsolutePosition<U>, PositionError> {
        self.bst
            .try_resolve_line_end::<U>(pos.row().get())
            .map(AbsolutePosition::new)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, pos: LineEnd) -> AbsolutePosition<U> {
        AbsolutePosition::new(self.bst.resolve_line_end::<U>(pos.row().get()))
    }
}

impl<S: TextSegment, U: TextUnit, const MAX_WEIGHT: u32> crate::model::TextLength<U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    fn size_in(&self) -> TextSize<U> {
        AnchorBst::size_in::<U>(self)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> AnchorBst<S, MAX_WEIGHT> {
    /// Visit a half-open range of row starts in order, including the trailing empty
    /// row when requested. Adjacent rows share descent and leaf-local scanning.
    pub fn visit_row_starts<U: TextUnit>(
        &self,
        rows: Range<u32>,
        mut visit: impl FnMut(AbsolutePosition<U>),
    ) where
        S: LineLookup<U>,
        S::Summary: SizeIn<U> + LineSummary,
    {
        self.bst
            .visit_line_starts::<U>(rows, |start| visit(AbsolutePosition::new(start)));
    }

    fn checked_row_start<U: TextUnit>(&self, row: Row, max_column: u32) -> u32
    where
        S: LineLookup<U>,
        S::Summary: SizeIn<U> + LineSummary,
    {
        let (start, end) = self.bst.resolve_line_bounds::<U>(row.get());
        assert!(max_column <= end - start, "column is out of bounds");
        start
    }
}

impl<const MAX_WEIGHT: u32, S: LineLookup<U>, U: TextUnit> PositionResolution<Point<U>, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U> + LineSummary,
{
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(&self, pos: Point<U>) -> Result<AbsolutePosition<U>, PositionError> {
        Ok(self.try_resolve_span(pos)?.end)
    }

    fn resolve_position(&self, pos: Point<U>) -> AbsolutePosition<U> {
        self.resolve_span(pos).end
    }

    fn try_resolve_position_pair(
        &self,
        first: Point<U>,
        second: Point<U>,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        if first.row == second.row {
            let row = self.try_resolve_span(first.row)?;
            if first.col.max(second.col).raw > row.end.raw - row.start.raw {
                return Err(PositionError::OutOfBounds);
            }
            return Ok(BoundsSpan::new(
                AbsolutePosition::new(row.start.raw + first.col.raw),
                AbsolutePosition::new(row.start.raw + second.col.raw),
            ));
        }
        Ok(BoundsSpan::new(
            self.try_resolve_position(first)?,
            self.try_resolve_position(second)?,
        ))
    }

    fn resolve_position_pair(
        &self,
        first: Point<U>,
        second: Point<U>,
    ) -> BoundsSpan<AbsolutePosition<U>> {
        if first.row == second.row {
            let start = self.checked_row_start::<U>(first.row, first.col.max(second.col).raw);
            return BoundsSpan::new(
                AbsolutePosition::new(start + first.col.raw),
                AbsolutePosition::new(start + second.col.raw),
            );
        }
        BoundsSpan::new(self.resolve_position(first), self.resolve_position(second))
    }
}

impl<const MAX_WEIGHT: u32, S: LineLookup<U>, U: TextUnit> SpanResolution<Row, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U> + LineSummary,
{
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(&self, row: Row) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let (start, end) = self
            .bst
            .try_resolve_line_bounds::<U>(row.get())
            .ok_or(PositionError::OutOfBounds)?;
        Ok(BoundsSpan::new(
            AbsolutePosition::new(start),
            AbsolutePosition::new(end),
        ))
    }

    fn resolve_span(&self, row: Row) -> BoundsSpan<AbsolutePosition<U>> {
        let (start, end) = self.bst.resolve_line_bounds::<U>(row.get());
        BoundsSpan::new(AbsolutePosition::new(start), AbsolutePosition::new(end))
    }
}

impl<const MAX_WEIGHT: u32, S: LineLookup<U>, U: TextUnit> SpanResolution<Point<U>, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U> + LineSummary,
{
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(
        &self,
        point: Point<U>,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let row = self.try_resolve_span(point.row)?;
        if point.col.raw > row.end.raw - row.start.raw {
            return Err(PositionError::OutOfBounds);
        }
        Ok(BoundsSpan::new(
            row.start,
            AbsolutePosition::new(row.start.raw + point.col.raw),
        ))
    }

    fn resolve_span(&self, point: Point<U>) -> BoundsSpan<AbsolutePosition<U>> {
        let start = self.checked_row_start::<U>(point.row, point.col.raw);
        BoundsSpan::new(
            AbsolutePosition::new(start),
            AbsolutePosition::new(start + point.col.raw),
        )
    }

    /// Return the unsigned span length in U. Offset-based forms can compute it without resolving their base.
    fn resolve_span_size(&self, point: Point<U>) -> TextSize<U> {
        point.col
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    PositionResolution<Extent<P, U>, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: PositionResolution<P, U>,
    S::Summary: SizeIn<U>,
{
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(
        &self,
        pos: Extent<P, U>,
    ) -> Result<AbsolutePosition<U>, PositionError> {
        self.shift_checked(self.try_resolve_position(pos.base)?, pos.offset)
    }

    fn resolve_position(&self, pos: Extent<P, U>) -> AbsolutePosition<U> {
        offset_position(self.resolve_position(pos.base), pos.offset.raw)
    }

    fn try_resolve_position_pair(
        &self,
        first: Extent<P, U>,
        second: Extent<P, U>,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        if first.base == second.base {
            let base = self.try_resolve_position(first.base)?;
            let size = self.bst.size_in::<U>();
            let shift = |offset| {
                base.checked_shift(offset)
                    .filter(|at| at.raw <= size)
                    .ok_or(PositionError::OutOfBounds)
            };
            let start = shift(first.offset)?;
            let end = if first.offset == second.offset {
                start
            } else {
                shift(second.offset)?
            };
            return Ok(BoundsSpan::new(start, end));
        }
        let resolve = <Self as PositionResolution<Extent<P, U>, U>>::try_resolve_position;
        Ok(BoundsSpan::new(
            resolve(self, first)?,
            resolve(self, second)?,
        ))
    }

    fn resolve_position_pair(
        &self,
        first: Extent<P, U>,
        second: Extent<P, U>,
    ) -> BoundsSpan<AbsolutePosition<U>> {
        if first.base == second.base {
            let origin = self.resolve_position(first.base);
            return BoundsSpan::new(
                offset_position(origin, first.offset.raw),
                offset_position(origin, second.offset.raw),
            );
        }
        let resolve = <Self as PositionResolution<Extent<P, U>, U>>::resolve_position;
        BoundsSpan::new(resolve(self, first), resolve(self, second))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    SpanResolution<BoundsSpan<P>, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: PositionResolution<P, U>,
{
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(
        &self,
        span: BoundsSpan<P>,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        self.try_resolve_position_pair(span.start, span.end)
    }

    fn resolve_span(&self, span: BoundsSpan<P>) -> BoundsSpan<AbsolutePosition<U>> {
        self.resolve_position_pair(span.start, span.end)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> SpanResolution<Pair, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(
        &self,
        span: Pair,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let span = self.try_pair_anchors(span)?;
        self.try_resolve_position_pair(span.start, span.end)
    }

    fn resolve_span(&self, span: Pair) -> BoundsSpan<AbsolutePosition<U>> {
        self.resolve_span(self.pair_anchors(span))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    SpanResolution<Extent<P, U>, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: PositionResolution<P, U>,
    S::Summary: SizeIn<U>,
{
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(
        &self,
        span: Extent<P, U>,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let start = self.try_resolve_position(span.base)?;
        Ok(BoundsSpan::new(
            start,
            self.shift_checked(start, span.offset)?,
        ))
    }

    fn resolve_span(&self, span: Extent<P, U>) -> BoundsSpan<AbsolutePosition<U>> {
        let start = self.resolve_position(span.base);
        let end = start
            .checked_shift(span.offset)
            .expect("position is out of bounds");
        BoundsSpan::new(start, end)
    }

    /// Return the unsigned span length in U. Offset-based forms can compute it without resolving their base.
    fn resolve_span_size(&self, span: Extent<P, U>) -> TextSize<U> {
        span.size()
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    SpanResolution<OffsetSpan<P, U>, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: PositionResolution<P, U>,
    S::Summary: SizeIn<U>,
{
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(
        &self,
        span: OffsetSpan<P, U>,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let base = self.try_resolve_position(span.base)?;
        Ok(BoundsSpan::new(
            self.shift_checked(base, span.start)?,
            self.shift_checked(base, span.end)?,
        ))
    }

    fn resolve_span(&self, span: OffsetSpan<P, U>) -> BoundsSpan<AbsolutePosition<U>> {
        let base = self.resolve_position(span.base);
        BoundsSpan::new(
            base.checked_shift(span.start)
                .expect("position is out of bounds"),
            base.checked_shift(span.end)
                .expect("position is out of bounds"),
        )
    }

    /// Return the unsigned span length in U. Offset-based forms can compute it without resolving their base.
    fn resolve_span_size(&self, span: OffsetSpan<P, U>) -> TextSize<U> {
        span.size()
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> PositionOperations<Anchor>
    for AnchorBst<S, MAX_WEIGHT>
{
    /// Compare document coordinates; handle identities must not be used as positional ordering.
    fn try_compare_pos(&mut self, p1: Anchor, p2: Anchor) -> Result<cmp::Ordering, PositionError> {
        let first = (!p1.is_sentinel())
            .then(|| self.try_boundary_of(p1))
            .transpose()?;
        let second = (!p2.is_sentinel())
            .then(|| self.try_boundary_of(p2))
            .transpose()?;
        if let (Some(first), Some(second)) = (first, second) {
            // SAFETY: Both cuts are retained by the checked anchors.
            return Ok(unsafe {
                self.bst
                    .live_boundary_node(first)
                    .cmp(&self.bst.live_boundary_node(second))
            });
        }
        Ok(self.compare_pos(p1, p2))
    }

    fn compare_pos(&mut self, p1: Anchor, p2: Anchor) -> cmp::Ordering {
        if p1 == p2 {
            return cmp::Ordering::Equal;
        }
        match (p1, p2) {
            (Anchor::START_SENTINEL, _) | (_, Anchor::END_SENTINEL) => cmp::Ordering::Less,
            (Anchor::END_SENTINEL, _) | (_, Anchor::START_SENTINEL) => cmp::Ordering::Greater,
            _ => {
                let first = self.boundary_of(p1);
                let second = self.boundary_of(p2);
                // SAFETY: Both cuts are retained by the checked anchors.
                unsafe {
                    self.bst
                        .live_boundary_node(first)
                        .cmp(&self.bst.live_boundary_node(second))
                }
            }
        }
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> PositionOperations<AbsolutePosition<U>>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Compare document coordinates; handle identities must not be used as positional ordering.
    fn try_compare_pos(
        &mut self,
        p1: AbsolutePosition<U>,
        p2: AbsolutePosition<U>,
    ) -> Result<cmp::Ordering, PositionError> {
        Ok(self
            .try_resolve_position(p1)?
            .raw
            .cmp(&self.try_resolve_position(p2)?.raw))
    }

    fn compare_pos(&mut self, p1: AbsolutePosition<U>, p2: AbsolutePosition<U>) -> cmp::Ordering {
        p1.raw.cmp(&p2.raw)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    PositionOperations<Extent<P, U>> for AnchorBst<S, MAX_WEIGHT>
where
    Self: PositionResolution<P, U>,
    S::Summary: SizeIn<U>,
{
    /// Compare document coordinates; handle identities must not be used as positional ordering.
    fn try_compare_pos(
        &mut self,
        p1: Extent<P, U>,
        p2: Extent<P, U>,
    ) -> Result<cmp::Ordering, PositionError> {
        let positions =
            <Self as PositionResolution<Extent<P, U>, U>>::try_resolve_position_pair(self, p1, p2)?;
        Ok(positions.start.raw.cmp(&positions.end.raw))
    }

    fn compare_pos(&mut self, p1: Extent<P, U>, p2: Extent<P, U>) -> cmp::Ordering {
        if p1.base == p2.base {
            return p1.offset.raw.cmp(&p2.offset.raw);
        }
        let first = <Self as PositionResolution<Extent<P, U>, U>>::resolve_position(self, p1);
        let second = <Self as PositionResolution<Extent<P, U>, U>>::resolve_position(self, p2);
        first.raw.cmp(&second.raw)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> SpanOperations<BoundsSpan<Anchor>, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
    fn resolve_intersection(
        &mut self,
        s1: BoundsSpan<Anchor>,
        s2: BoundsSpan<Anchor>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        let (a_start, a_end) = self.ordered_span_positions(s1);
        let (b_start, b_end) = self.ordered_span_positions(s2);
        let start = a_start.max(b_start);
        let end = a_end.min(b_end);
        if start >= end {
            return None;
        }
        Some(self.resolve_anchor_positions::<U>(start, end))
    }

    /// Return a contiguous normalized union, or None for disjoint nonempty spans.
    ///
    /// Touching spans join; empty operands are ignored, with two empties choosing
    /// the earlier coordinate.
    fn resolve_union(
        &mut self,
        s1: BoundsSpan<Anchor>,
        s2: BoundsSpan<Anchor>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        let (a_start, a_end) = self.ordered_span_positions(s1);
        let (b_start, b_end) = self.ordered_span_positions(s2);
        if a_start == a_end {
            if b_start == b_end {
                let position = a_start.min(b_start);
                return Some(self.resolve_anchor_positions::<U>(position, position));
            }
            return Some(self.resolve_anchor_positions::<U>(b_start, b_end));
        }
        if b_start == b_end {
            return Some(self.resolve_anchor_positions::<U>(a_start, a_end));
        }
        if a_start.max(b_start) > a_end.min(b_end) {
            return None;
        }
        Some(self.resolve_anchor_positions::<U>(a_start.min(b_start), a_end.max(b_end)))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit>
    SpanOperations<<Self as AnchorModel>::Pair, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: SpanOperations<BoundsSpan<Self::Anchor>, U> + PairAnchors,
{
    /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
    fn resolve_intersection(
        &mut self,
        s1: <Self as AnchorModel>::Pair,
        s2: <Self as AnchorModel>::Pair,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.resolve_intersection(self.pair_anchors(s1), self.pair_anchors(s2))
    }

    /// Return the intersection length, using zero for empty or disjoint spans.
    fn intersection_size(
        &mut self,
        s1: <Self as AnchorModel>::Pair,
        s2: <Self as AnchorModel>::Pair,
    ) -> TextSize<U> {
        self.intersection_size(self.pair_anchors(s1), self.pair_anchors(s2))
    }

    /// Return a contiguous normalized union, or None for disjoint nonempty spans.
    ///
    /// Touching spans join; empty operands are ignored, with two empties choosing
    /// the earlier coordinate.
    fn resolve_union(
        &mut self,
        s1: <Self as AnchorModel>::Pair,
        s2: <Self as AnchorModel>::Pair,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.resolve_union(self.pair_anchors(s1), self.pair_anchors(s2))
    }

    /// Return the contiguous union length, or zero when no contiguous union exists.
    fn union_size(
        &mut self,
        s1: <Self as AnchorModel>::Pair,
        s2: <Self as AnchorModel>::Pair,
    ) -> TextSize<U> {
        self.union_size(self.pair_anchors(s1), self.pair_anchors(s2))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit>
    SpanOperations<BoundsSpan<AbsolutePosition<U>>, U> for AnchorBst<S, MAX_WEIGHT>
{
    /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
    fn resolve_intersection(
        &mut self,
        s1: BoundsSpan<AbsolutePosition<U>>,
        s2: BoundsSpan<AbsolutePosition<U>>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        let (start, end) =
            intersect_intervals((s1.start.raw, s1.end.raw), (s2.start.raw, s2.end.raw))?;
        Some(BoundsSpan::new(
            AbsolutePosition::new(start),
            AbsolutePosition::new(end),
        ))
    }

    /// Return a contiguous normalized union, or None for disjoint nonempty spans.
    ///
    /// Touching spans join; empty operands are ignored, with two empties choosing
    /// the earlier coordinate.
    fn resolve_union(
        &mut self,
        s1: BoundsSpan<AbsolutePosition<U>>,
        s2: BoundsSpan<AbsolutePosition<U>>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        let (start, end) = unite_intervals((s1.start.raw, s1.end.raw), (s2.start.raw, s2.end.raw))?;
        Some(BoundsSpan::new(
            AbsolutePosition::new(start),
            AbsolutePosition::new(end),
        ))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    SpanOperations<OffsetSpan<P, U>, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: PositionResolution<P, U>,
    S::Summary: SizeIn<U>,
{
    /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
    fn resolve_intersection(
        &mut self,
        s1: OffsetSpan<P, U>,
        s2: OffsetSpan<P, U>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        if s1.base == s2.base {
            let (start, end) =
                intersect_intervals((s1.start.raw, s1.end.raw), (s2.start.raw, s2.end.raw))?;
            let base = self.resolve_position(s1.base);
            return Some(BoundsSpan::new(
                AbsolutePosition::new(
                    base.raw
                        .checked_add_signed(start)
                        .expect("position is out of bounds"),
                ),
                AbsolutePosition::new(
                    base.raw
                        .checked_add_signed(end)
                        .expect("position is out of bounds"),
                ),
            ));
        }
        let first = self.resolve_span(s1);
        let second = self.resolve_span(s2);
        self.resolve_intersection(first, second)
    }

    /// Return the intersection length, using zero for empty or disjoint spans.
    fn intersection_size(&mut self, s1: OffsetSpan<P, U>, s2: OffsetSpan<P, U>) -> TextSize<U> {
        if s1.base == s2.base {
            return intersect_intervals((s1.start.raw, s1.end.raw), (s2.start.raw, s2.end.raw))
                .map_or(TextSize::zero(), |(start, end)| {
                    TextSize::new(start.abs_diff(end))
                });
        }
        let first = self.resolve_span(s1);
        let second = self.resolve_span(s2);
        self.intersection_size(first, second)
    }

    /// Return a contiguous normalized union, or None for disjoint nonempty spans.
    ///
    /// Touching spans join; empty operands are ignored, with two empties choosing
    /// the earlier coordinate.
    fn resolve_union(
        &mut self,
        s1: OffsetSpan<P, U>,
        s2: OffsetSpan<P, U>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        if s1.base == s2.base {
            let (start, end) =
                unite_intervals((s1.start.raw, s1.end.raw), (s2.start.raw, s2.end.raw))?;
            let base = self.resolve_position(s1.base);
            return Some(BoundsSpan::new(
                AbsolutePosition::new(
                    base.raw
                        .checked_add_signed(start)
                        .expect("position is out of bounds"),
                ),
                AbsolutePosition::new(
                    base.raw
                        .checked_add_signed(end)
                        .expect("position is out of bounds"),
                ),
            ));
        }
        let first = self.resolve_span(s1);
        let second = self.resolve_span(s2);
        self.resolve_union(first, second)
    }

    /// Return the contiguous union length, or zero when no contiguous union exists.
    fn union_size(&mut self, s1: OffsetSpan<P, U>, s2: OffsetSpan<P, U>) -> TextSize<U> {
        if s1.base == s2.base {
            return unite_intervals((s1.start.raw, s1.end.raw), (s2.start.raw, s2.end.raw))
                .map_or(TextSize::zero(), |(start, end)| {
                    TextSize::new(start.abs_diff(end))
                });
        }
        let first = self.resolve_span(s1);
        let second = self.resolve_span(s2);
        self.union_size(first, second)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    SpanOperations<Extent<P, U>, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: PositionResolution<P, U>,
    S::Summary: SizeIn<U>,
{
    /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
    fn resolve_intersection(
        &mut self,
        s1: Extent<P, U>,
        s2: Extent<P, U>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.resolve_intersection(OffsetSpan::from(s1), OffsetSpan::from(s2))
    }

    /// Return the intersection length, using zero for empty or disjoint spans.
    fn intersection_size(&mut self, s1: Extent<P, U>, s2: Extent<P, U>) -> TextSize<U> {
        self.intersection_size(OffsetSpan::from(s1), OffsetSpan::from(s2))
    }

    /// Return a contiguous normalized union, or None for disjoint nonempty spans.
    ///
    /// Touching spans join; empty operands are ignored, with two empties choosing
    /// the earlier coordinate.
    fn resolve_union(
        &mut self,
        s1: Extent<P, U>,
        s2: Extent<P, U>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.resolve_union(OffsetSpan::from(s1), OffsetSpan::from(s2))
    }

    /// Return the contiguous union length, or zero when no contiguous union exists.
    fn union_size(&mut self, s1: Extent<P, U>, s2: Extent<P, U>) -> TextSize<U> {
        self.union_size(OffsetSpan::from(s1), OffsetSpan::from(s2))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> AnchorBst<S, MAX_WEIGHT> {
    /// Create or retain a cut directly from the origin when the relative offset fits in i32.
    fn create_boundary_from_origin<U: TextUnit>(
        &mut self,
        origin: (Option<BoundaryHandle>, i64),
    ) -> BoundaryHandle
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        if let (Some(boundary), Ok(offset)) = (origin.0, i32::try_from(origin.1)) {
            return self.bst.create_boundary_at_offset::<U>(boundary, offset);
        }
        let position = self.query_origin_position::<U>(origin);
        let size = self.bst.size_in::<U>();
        assert!(position <= size, "position is out of bounds");
        // Absolute inputs and offsets beyond i32 use the root search.
        self.bst.create_boundary_at_in_bounds::<U>(position)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> CreateAnchor<Anchor> for AnchorBst<S, MAX_WEIGHT> {
    /// Create an independently owned anchor sharing the supplied anchor's boundary.
    ///
    /// A sentinel materializes a document-edge boundary instead. Neither case requires
    /// unit-specific size or conversion traits; the supplied affinity belongs to the
    /// new anchor independently of the original.
    fn try_create_anchor(
        &mut self,
        pos: Anchor,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, AnchorCreationError> {
        let boundary = match pos {
            Anchor::START_SENTINEL => self.bst.try_create_endpoint_boundary::<Left>()?,
            Anchor::END_SENTINEL => self.bst.try_create_endpoint_boundary::<Right>()?,
            _ => {
                let boundary = self.try_boundary_of(pos)?;
                self.bst.try_retain_boundary(boundary)?;
                boundary
            }
        };
        Ok(self.acquire_anchor(boundary, affinity, delete_behaviour))
    }

    fn create_anchor(
        &mut self,
        pos: Anchor,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        let boundary = match pos {
            Anchor::START_SENTINEL => self.bst.create_endpoint_boundary::<Left>(),
            Anchor::END_SENTINEL => self.bst.create_endpoint_boundary::<Right>(),
            _ => {
                let boundary = self.boundary_of(pos);
                // SAFETY: The checked live anchor owns this cut.
                unsafe { self.bst.retain_live_boundary(boundary) };
                boundary
            }
        };
        self.acquire_anchor(boundary, affinity, delete_behaviour)
    }
}

impl<const MAX_WEIGHT: u32, S: BytePosition<U>, U: TextUnit> CreateAnchor<AbsolutePosition<U>>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
{
    /// Create an independently owned anchor at an absolute coordinate in U.
    ///
    /// The coordinate must be within the document and convert to a valid byte split
    /// position. An existing cut is retained instead of creating a duplicate cut.
    fn try_create_anchor(
        &mut self,
        pos: AbsolutePosition<U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, AnchorCreationError> {
        AnchorBst::try_create_anchor(self, pos, affinity, delete_behaviour).map_err(Into::into)
    }

    fn create_anchor(
        &mut self,
        pos: AbsolutePosition<U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        let boundary = self.create_boundary_from_origin::<U>((None, i64::from(pos.raw)));
        self.acquire_anchor(boundary, affinity, delete_behaviour)
    }
}

impl<const MAX_WEIGHT: u32, S: BytePosition<U>, P: QueryOrigin<S, U, MAX_WEIGHT>, U: TextUnit>
    CreateAnchor<Extent<P, U>> for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: SizeIn<U>,
    Self: PositionResolution<P, U>,
{
    /// Create an anchor at the displaced position in U.
    ///
    /// Anchor-relative bases retain finger navigation through a boundary session.
    /// A zero displacement retains the base cut; unanchored document endpoints are
    /// created through the absolute path.
    fn try_create_anchor(
        &mut self,
        pos: Extent<P, U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, AnchorCreationError> {
        let at = <Self as PositionResolution<Extent<P, U>, U>>::try_resolve_position(self, pos)?;
        let boundary = self.bst.try_create_boundary_in_bounds::<U>(at.raw)?;
        Ok(self.acquire_anchor(boundary, affinity, delete_behaviour))
    }

    fn create_anchor(
        &mut self,
        pos: Extent<P, U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        let origin = pos.query_origin(self);
        let boundary = self.create_boundary_from_origin::<U>(origin);
        self.acquire_anchor(boundary, affinity, delete_behaviour)
    }
}

/// Create anchors from resolved positions, using typed units only where coordinates require them.
macro_rules! resolved_anchor_creation {
    ($position:ty, $unit:ty $(, $generic:ident : $bound:path)*) => {
        impl<const MAX_WEIGHT: u32, S: BytePosition<$unit>, $($generic: $bound),*> CreateAnchor<$position> for AnchorBst<S, MAX_WEIGHT>
        where
            Self: PositionResolution<$position, $unit> + AnchorModel<Anchor = Anchor>,
            S::Summary: SizeIn<$unit>,
        {
            /// Resolve the line or point input once, then create its anchor at that absolute coordinate.
            fn try_create_anchor(&mut self, pos: $position, affinity: AnchorAffinity, delete_behaviour: AnchorDeleteBehaviour) -> Result<Anchor, AnchorCreationError> {
                let at = self.try_resolve_position(pos)?;
                let boundary = self.bst.try_create_boundary_in_bounds::<$unit>(at.raw)?;
                Ok(self.acquire_anchor(boundary, affinity, delete_behaviour))
            }

            fn create_anchor(&mut self, pos: $position, affinity: AnchorAffinity, delete_behaviour: AnchorDeleteBehaviour) -> Anchor {
                let position = self.resolve_position(pos);
                let boundary = self.bst.create_boundary_at_in_bounds::<$unit>(position.raw);
                self.acquire_anchor(boundary, affinity, delete_behaviour)
            }
        }
    };
}

resolved_anchor_creation!(LineStart, ByteUnit);
resolved_anchor_creation!(LineEnd, ByteUnit);
resolved_anchor_creation!(Point<U>, U, U: TextUnit);

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition>
    BatchCreateAnchors<PositionSliceBatch<'_, P>> for AnchorBst<S, MAX_WEIGHT>
where
    Self: CreateAnchor<P>,
{
}

impl<const MAX_WEIGHT: u32, S: TextSegment, B: TextPositionBatch, U: TextUnit>
    BatchCreateAnchors<ExtentBatch<B, U>> for AnchorBst<S, MAX_WEIGHT>
where
    Self: CreateAnchor<Extent<B::Member, U>>,
{
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition> CreatePair<BoundsSpan<P>>
    for AnchorBst<S, MAX_WEIGHT>
where
    Self: CreateAnchor<P> + AnchorModel<Anchor = Anchor, Pair = Pair>,
{
    /// Create an owned pair using the creation capability of each supplied endpoint.
    ///
    /// Both newly created anchors transfer to pair ownership. In particular, anchor
    /// bounds only retain existing boundaries and require no unit-specific capabilities.
    fn try_create_pair(
        &mut self,
        span: BoundsSpan<P>,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Pair, AnchorCreationError> {
        let (start_affinity, end_affinity) = affinity.anchors();
        let start = CreateAnchor::<P>::try_create_anchor(
            self,
            span.start,
            start_affinity,
            delete_behaviour,
        )?;
        match CreateAnchor::<P>::try_create_anchor(self, span.end, end_affinity, delete_behaviour) {
            Ok(end) => Ok(self.own_pair(start, end)),
            Err(error) => {
                self.release_anchor(start);
                Err(error)
            }
        }
    }

    fn create_pair(
        &mut self,
        span: BoundsSpan<P>,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Pair {
        let (start_affinity, end_affinity) = affinity.anchors();
        let start = self.create_anchor(span.start, start_affinity, delete_behaviour);
        let end = self.create_anchor(span.end, end_affinity, delete_behaviour);
        // Custom CreateAnchor implementations must supply independent live endpoints.
        assert_ne!(start, end, "pair endpoints must own separate anchors");
        assert_eq!(self.get_anchor_entry(start).user, AnchorUser::Direct);
        assert_eq!(self.get_anchor_entry(end).user, AnchorUser::Direct);
        self.own_pair(start, end)
    }
}

/// Resolve a span once, then create its two owned endpoint anchors.
macro_rules! resolved_pair_creation {
    ($span:ty, $unit:ty $(, $generic:ident : $bound:path)*) => {
        impl<const MAX_WEIGHT: u32, S: BytePosition<$unit>, $($generic: $bound),*> CreatePair<$span> for AnchorBst<S, MAX_WEIGHT>
        where
            Self: SpanResolution<$span, $unit> + AnchorModel<Anchor = Anchor, Pair = Pair>,
            S::Summary: SizeIn<$unit>,
        {
            /// Resolve both coordinates before creation, then create the owned endpoints.
            ///
            /// OffsetSpan and Extent evaluate their base once rather than resolving a base
            /// independently for each offset.
            fn try_create_pair(&mut self, span: $span, affinity: PairAffinity, delete_behaviour: AnchorDeleteBehaviour) -> Result<Pair, AnchorCreationError> {
                let bounds = self.try_resolve_span(span)?;
                self.try_create_pair_in_bounds::<$unit>(bounds, affinity, delete_behaviour).map_err(Into::into)
            }

            fn create_pair(&mut self, span: $span, affinity: PairAffinity, delete_behaviour: AnchorDeleteBehaviour) -> Pair {
                // Resolve OffsetSpan and Extent once before either endpoint is created.
                let bounds = self.resolve_span(span);
                self.create_pair_in_bounds::<$unit>(bounds, affinity, delete_behaviour)
            }
        }
    };
}

resolved_pair_creation!(OffsetSpan<P, U>, U, P: TextPosition, U: TextUnit);
resolved_pair_creation!(Extent<P, U>, U, P: TextPosition, U: TextUnit);
resolved_pair_creation!(Point<U>, U, U: TextUnit);
resolved_pair_creation!(Row, ByteUnit);

impl<const MAX_WEIGHT: u32, S: TextSegment> CreatePair<Pair> for AnchorBst<S, MAX_WEIGHT> {
    /// Create an independent pair sharing the original pair's boundary locations.
    ///
    /// The new pair owns new anchors with the supplied affinity; no unit-specific
    /// resolution or conversion is needed.
    fn try_create_pair(
        &mut self,
        pair: Pair,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Pair, AnchorCreationError> {
        let endpoints = self.try_pair_anchors(pair)?;
        CreatePair::<BoundsSpan<Anchor>>::try_create_pair(
            self,
            endpoints,
            affinity,
            delete_behaviour,
        )
    }

    fn create_pair(
        &mut self,
        pair: Pair,
        affinity: PairAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Pair {
        self.create_pair(self.pair_anchors(pair), affinity, delete_behaviour)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, B: TextSpanBatch> BatchCreatePairs<B>
    for AnchorBst<S, MAX_WEIGHT>
where
    Self: CreatePair<B::Member>,
{
}

// Resolve model inputs before editing; the core operations below use absolute
// coordinates. Model-specific APIs supply replacement and empty segments.
// Anchor ownership, affinity, and batch snapshot handling live only here.
impl<const MAX_WEIGHT: u32, S: TextSegment> AnchorBst<S, MAX_WEIGHT> {
    /// Resolve the complete span before any mutation and replace its normalized bounds with one segment.
    pub(crate) fn replace_span_with_segment<T: TextSpan, U: TextUnit>(
        &mut self,
        span: T,
        replacement: S,
        empty: impl Fn() -> S,
    ) where
        Self: SpanResolution<T, U>,
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let bounds = self.resolve_span(span);
        self.replace_segment_range::<U>(
            bounds.start.raw.min(bounds.end.raw),
            bounds.start.raw.max(bounds.end.raw),
            replacement,
            empty,
        );
    }

    /// Resolve both endpoints before deletion can destroy input anchor identities, then delete normalized bounds.
    pub(crate) fn delete_span_content<T: TextSpan, U: TextUnit>(
        &mut self,
        span: T,
        empty: impl Fn() -> S,
    ) where
        Self: SpanResolution<T, U>,
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let bounds = self.resolve_span(span);
        self.delete_segment_range::<U>(
            bounds.start.raw.min(bounds.end.raw),
            bounds.start.raw.max(bounds.end.raw),
            empty,
        );
    }

    /// Resolve one position and its signed selection endpoint, then perform the shared segment replacement.
    pub(crate) fn apply_segment_edit<P: TextPosition, U: TextUnit>(
        &mut self,
        pos: P,
        selection_offset: TextOffset<U>,
        replacement: S,
        empty: impl Fn() -> S,
    ) where
        Self: PositionResolution<P, U>,
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let start = self.resolve_position(pos).raw;
        let end = start
            .checked_add_signed(selection_offset.raw)
            .expect("selection is out of bounds");
        self.replace_segment_range::<U>(start.min(end), start.max(end), replacement, empty);
    }

    /// Snapshot every position and signed selection endpoint before executing the shared replacement batch.
    pub(crate) fn batch_apply_segment_edit<B: TextPositionBatch, U: TextUnit>(
        &mut self,
        positions: &B,
        selection_offset: TextOffset<U>,
        replacement: S,
        empty: impl Fn() -> S,
    ) where
        Self: PositionResolution<B::Member, U>,
        S: BytePosition<U> + Clone,
        S::Summary: SizeIn<U>,
    {
        let mut ranges = Vec::with_capacity(positions.len() as usize);
        for index in 0..positions.len() {
            let start = self.resolve_position(positions.get(index)).raw;
            let end = start
                .checked_add_signed(selection_offset.raw)
                .expect("selection is out of bounds");
            ranges.push((start.min(end), start.max(end)));
        }
        self.replace_segment_ranges::<U>(ranges, replacement, empty);
    }

    /// Snapshot all span endpoints before applying the same replacement segment to every normalized selection.
    pub(crate) fn batch_replace_spans_with_segment<B: TextSpanBatch, U: TextUnit>(
        &mut self,
        spans: &B,
        replacement: S,
        empty: impl Fn() -> S,
    ) where
        Self: SpanResolution<B::Member, U>,
        S: BytePosition<U> + Clone,
        S::Summary: SizeIn<U>,
    {
        let mut ranges = Vec::with_capacity(spans.len() as usize);
        for index in 0..spans.len() {
            let bounds = self.resolve_span(spans.get(index));
            ranges.push((
                bounds.start.raw.min(bounds.end.raw),
                bounds.start.raw.max(bounds.end.raw),
            ));
        }
        self.replace_segment_ranges::<U>(ranges, replacement, empty);
    }

    /// Insert a segment at an absolute coordinate in U, splitting mixed-affinity groups as needed.
    ///
    /// Before anchors retain the original cut; After anchors are rebound to the cut
    /// after inserted content. Empty insertion does not change anchor ownership.
    pub(crate) fn insert_segment_at<U: TextUnit>(&mut self, position: u32, inserted: S)
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.try_insert_segment_at::<U>(position, inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub(crate) fn try_insert_segment_at<U: TextUnit>(
        &mut self,
        position: u32,
        inserted: S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let size = self.bst.size_in::<U>();
        if position > size {
            return Err(EditError::OutOfBounds);
        }
        self.try_insert_segment_in_bounds::<U, false>(position, inserted, size)
    }

    // The caller has checked position against the current size in U.
    fn try_insert_segment_in_bounds<U: TextUnit, const VALIDATED_BYTES: bool>(
        &mut self,
        position: u32,
        inserted: S,
        size: u32,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let summary = inserted.summary();
        let inserted_size = summary.size_in();
        if !VALIDATED_BYTES {
            size.checked_add(inserted_size)
                .ok_or(EditError::SizeOverflow)?;
        }
        let site = self.bst.locate_insertion::<U>(position);
        if inserted_size == 0 {
            if !VALIDATED_BYTES && let InsertionSite::Leaf(node, local) = site {
                self.bst.leaf_byte_position::<U>(node, local)?;
            }
            return Ok(());
        }
        if !VALIDATED_BYTES {
            self.bst.check_byte_growth(summary.size())?;
        }
        let mut oversized = Vec::new();
        let (node, boundary) = match site {
            InsertionSite::Cut(node, boundary) => (node, boundary),
            InsertionSite::Leaf(node, local) => {
                if VALIDATED_BYTES {
                    self.bst.replace_leaf_bytes(
                        LeafEdit {
                            leaf: node,
                            bytes: local..local,
                        },
                        Some(inserted),
                        &mut oversized,
                    );
                } else {
                    self.bst
                        .try_insert_at_leaf::<U>(node, local, inserted, &mut oversized)?;
                }
                return self
                    .bst
                    .normalize_storage(&mut oversized)
                    .map_err(Into::into);
            }
        };
        // The cut found by the descent owns a reverse group in a completed tree.
        let group = self.live_group(boundary);
        let after_count = group
            .iter()
            .filter(|&&anchor| {
                // SAFETY: Reverse-group membership guarantees a live slot.
                self.live_anchor_entry(anchor).affinity == AnchorAffinity::After
            })
            .count();
        if after_count == 0 {
            self.bst
                .insert_at_known_cut::<Right>(node, inserted, &mut oversized);
        } else if after_count == group.len() {
            self.bst
                .insert_at_known_cut::<Left>(node, inserted, &mut oversized);
        } else {
            let leaf = self
                .bst
                .check_insertion_split::<U>(node, position, after_count)?;
            // Before anchors stay at the old cut. After anchors move to the
            // cut at the end of the inserted segment.
            self.bst.replace_leaf_bytes(
                LeafEdit { leaf, bytes: 0..0 },
                Some(inserted),
                &mut oversized,
            );
            let after_boundary = if let Ok(offset) = i32::try_from(inserted_size) {
                self.bst.create_boundary_at_node_offset::<U>(node, offset)
            } else {
                self.bst
                    .create_boundary_at_absolute_position::<U>(position + inserted_size)
            };
            let mut slot = 0;
            // Rebinding changes membership, so each step borrows the current group.
            while let Some(&anchor) = self.live_group(boundary).get(slot) {
                // SAFETY: The anchor was read from the current reverse group.
                let entry = self.live_anchor_entry(anchor);
                if entry.affinity == AnchorAffinity::After {
                    self.rebind_anchor_boundary(anchor, after_boundary);
                } else {
                    slot += 1;
                }
            }
            self.bst.release_boundary(after_boundary);
        }
        self.bst
            .normalize_storage(&mut oversized)
            .map_err(Into::into)
    }

    pub(crate) fn try_replace_segment_range<U: TextUnit>(
        &mut self,
        start: u32,
        end: u32,
        replacement: S,
        empty: impl Fn() -> S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U> + BytePosition<ByteUnit>,
        S::Summary: SizeIn<U> + SizeIn<ByteUnit>,
    {
        if start == end {
            return self.try_insert_segment_at::<U>(start, replacement);
        }
        let size = self.bst.size_in::<U>();
        if start > end || end > size {
            return Err(EditError::OutOfBounds);
        }
        let keep_start = preserves_start_cut(&self.anchors, &self.coincident_anchors);
        let edit = self
            .bst
            .leaf_for_replacement::<U>(start, end, &keep_start)
            .map(|(leaf, prefix)| self.bst.checked_leaf_edit::<U>(leaf, prefix, start, end))
            .transpose()?;
        let (first, last, removed_bytes) = match &edit {
            Some(edit) => (0, 0, edit.bytes.end - edit.bytes.start),
            None => {
                let first = self.bst.byte_position_in_bounds::<U>(start)?;
                let last = self.bst.byte_position_in_bounds::<U>(end)?;
                (first, last, last - first)
            }
        };
        let summary = replacement.summary();
        let inserted_size = SizeIn::<U>::size_in(&summary);
        (size - (end - start))
            .checked_add(inserted_size)
            .ok_or(EditError::SizeOverflow)?;
        self.check_replacement_bytes(removed_bytes, summary.size())?;
        if let Some(edit) = edit {
            let mut oversized = Vec::new();
            self.bst.replace_leaf_bytes(
                edit,
                (inserted_size != 0).then_some(replacement),
                &mut oversized,
            );
            return self
                .bst
                .normalize_storage(&mut oversized)
                .map_err(Into::into);
        }
        let bytes = self.bst.byte_len();
        self.try_delete_segment_in_bounds::<ByteUnit, true>(first, last, bytes, empty)?;
        self.try_insert_segment_in_bounds::<ByteUnit, true>(
            first,
            replacement,
            bytes - removed_bytes,
        )
    }

    pub(crate) fn try_replace_segment_ranges<U: TextUnit>(
        &mut self,
        mut ranges: Vec<(u32, u32)>,
        replacement: S,
        empty: impl Fn() -> S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U> + BytePosition<ByteUnit> + Clone,
        S::Summary: SizeIn<U> + SizeIn<ByteUnit>,
    {
        ranges.sort_unstable();
        let original_size = self.bst.size_in::<U>();
        let summary = replacement.summary();
        let mut size = original_size;
        let mut bytes = self.bst.byte_len();
        let mut after = original_size;
        for range in ranges.iter_mut().rev() {
            let (start, end) = *range;
            if start > end || end > original_size {
                return Err(EditError::OutOfBounds);
            }
            if end > after {
                return Err(EditError::OverlappingEdits);
            }
            after = start;
            let first = self.bst.byte_position_in_bounds::<U>(start)?;
            let last = if start == end {
                first
            } else {
                self.bst.byte_position_in_bounds::<U>(end)?
            };
            size = (size - (end - start))
                .checked_add(SizeIn::<U>::size_in(&summary))
                .ok_or(EditError::SizeOverflow)?;
            bytes = (bytes - (last - first))
                .checked_add(summary.size())
                .ok_or(EditError::SizeOverflow)?;
            *range = (first, last);
        }
        let insert = SizeIn::<U>::size_in(&summary) != 0;
        self.apply_segment_ranges::<ByteUnit, true>(
            &ranges,
            replacement,
            insert,
            summary.size(),
            empty,
        )
    }

    fn check_replacement_bytes(&self, removed: u32, inserted: u32) -> Result<(), EditError> {
        (self.bst.byte_len() - removed)
            .checked_add(inserted)
            .ok_or(EditError::SizeOverflow)?;
        Ok(())
    }

    /// Preflight the resulting length, delete normalized absolute bounds, and insert replacement at start.
    pub(crate) fn replace_segment_range<U: TextUnit>(
        &mut self,
        start: u32,
        end: u32,
        replacement: S,
        empty: impl Fn() -> S,
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let size = self.bst.size_in::<U>();
        assert!(start <= end && end <= size, "replacement is out of bounds");
        let summary = replacement.summary();
        let inserted_size = summary.size_in();
        (size - (end - start))
            .checked_add(inserted_size)
            .expect("text size overflow");
        if start == end {
            self.insert_segment_at::<U>(start, replacement);
            return;
        }
        let keep_start = preserves_start_cut(&self.anchors, &self.coincident_anchors);
        if let Some((leaf, prefix)) = self.bst.leaf_for_replacement::<U>(start, end, &keep_start) {
            let edit = self
                .bst
                .checked_leaf_edit::<U>(leaf, prefix, start, end)
                .unwrap_or_else(|error| panic!("{error}"));
            let inserted_bytes = if inserted_size == 0 {
                0
            } else {
                summary.size()
            };
            self.check_replacement_bytes(edit.bytes.end - edit.bytes.start, inserted_bytes)
                .unwrap_or_else(|error| panic!("{error}"));
            let mut oversized = Vec::new();
            self.bst.replace_leaf_bytes(
                edit,
                (inserted_size != 0).then_some(replacement),
                &mut oversized,
            );
            self.bst
                .normalize_storage(&mut oversized)
                .unwrap_or_else(|error| panic!("{error}"));
            return;
        }
        self.delete_segment_range::<U>(start, end, empty);
        self.insert_segment_at::<U>(start, replacement);
    }

    /// Coordinates refer to the original document. Nonempty selections may
    /// touch but cannot overlap; duplicate insertions are allowed. Snapshot
    /// resolution belongs to the caller, before any anchor can be destroyed.
    pub(crate) fn replace_segment_ranges<U: TextUnit>(
        &mut self,
        mut ranges: Vec<(u32, u32)>,
        replacement: S,
        empty: impl Fn() -> S,
    ) where
        S: BytePosition<U> + Clone,
        S::Summary: SizeIn<U>,
    {
        ranges.sort_unstable();
        let original_size = self.bst.size_in::<U>();
        let mut previous_end = 0;
        for &(start, end) in &ranges {
            assert!(
                start <= end && end <= original_size,
                "replacement is out of bounds"
            );
            assert!(start >= previous_end, "batch selections overlap");
            previous_end = end;
        }
        let summary = replacement.summary();
        let replacement_size = summary.size_in();
        let mut size = original_size;
        for &(start, end) in ranges.iter().rev() {
            size = (size - (end - start))
                .checked_add(replacement_size)
                .expect("text size overflow");
        }
        if replacement_size == 0 {
            ranges.retain(|&(start, end)| start != end);
        }
        self.apply_segment_ranges::<U, false>(
            &ranges,
            replacement,
            replacement_size != 0,
            summary.size(),
            empty,
        )
        .unwrap_or_else(|error| panic!("{error}"));
    }

    // VALIDATED_BYTES means U is ByteUnit and preflight already checked every
    // split and each intermediate size in right-to-left execution order.
    fn apply_segment_ranges<U: TextUnit, const VALIDATED_BYTES: bool>(
        &mut self,
        mut ranges: &[(u32, u32)],
        replacement: S,
        insert: bool,
        inserted_bytes: u32,
        empty: impl Fn() -> S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U> + Clone,
        S::Summary: SizeIn<U>,
    {
        let mut edits = Vec::with_capacity(ranges.len());
        let mut replacement = Some(replacement);
        while !ranges.is_empty() {
            let keep_start = preserves_start_cut(&self.anchors, &self.coincident_anchors);
            self.bst
                .plan_leaf_edits::<U, VALIDATED_BYTES>(ranges, &mut edits, &keep_start);
            ranges = &ranges[..ranges.len() - edits.len()];
            if !edits.is_empty() {
                let inserted = if !insert {
                    None
                } else if ranges.is_empty() {
                    replacement.take()
                } else {
                    replacement.clone()
                };
                self.bst.replace_leaf_edits::<VALIDATED_BYTES>(
                    &edits,
                    inserted,
                    if insert { inserted_bytes } else { 0 },
                )?;
            }

            // The next edit touches a cut. Its repair can move other cuts or
            // release a pair's distant endpoint, so plan again after applying it.
            if let Some((&(start, end), remaining)) = ranges.split_last() {
                let inserted = if remaining.is_empty() {
                    replacement.take().unwrap()
                } else {
                    replacement.as_ref().unwrap().clone()
                };
                if VALIDATED_BYTES {
                    let size = self.bst.byte_len();
                    self.try_delete_segment_in_bounds::<U, true>(start, end, size, &empty)?;
                    self.try_insert_segment_in_bounds::<U, true>(
                        start,
                        inserted,
                        size - (end - start),
                    )?;
                } else {
                    self.try_delete_segment_range::<U>(start, end, &empty)?;
                    self.try_insert_segment_at::<U>(start, inserted)?;
                }
                ranges = remaining;
            }
        }
        Ok(())
    }

    /// Destroy selected anchors and owning pairs, coalesce surviving endpoints,
    /// then let BST repair the text range and released cuts in one batch.
    /// `empty` must construct a segment with the additive-identity summary.
    pub(crate) fn delete_segment_range<U: TextUnit>(
        &mut self,
        start: u32,
        end: u32,
        empty: impl Fn() -> S,
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.try_delete_segment_range::<U>(start, end, empty)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub(crate) fn try_delete_segment_range<U: TextUnit>(
        &mut self,
        start: u32,
        end: u32,
        empty: impl Fn() -> S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let size = self.bst.size_in::<U>();
        if start > end || end > size {
            return Err(EditError::OutOfBounds);
        }
        self.try_delete_segment_in_bounds::<U, false>(start, end, size, empty)
    }

    fn try_delete_segment_in_bounds<U: TextUnit, const VALIDATED_BYTES: bool>(
        &mut self,
        start: u32,
        end: u32,
        size: u32,
        empty: impl Fn() -> S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        if start == end {
            return Ok(());
        }
        let (left, right) = match self.bst.locate_deletion::<U, VALIDATED_BYTES>(start, end)? {
            DeletionSite::Leaf(edit) if end - start < size => {
                let mut oversized = Vec::new();
                self.bst.replace_leaf_bytes(edit, None, &mut oversized);
                return Ok(());
            }
            DeletionSite::Leaf(_) => (None, None),
            DeletionSite::Cuts(left, right) => (left, right),
        };
        let mut interior = Vec::new();
        let mut edges = SmallVec::<Anchor, 4>::new();
        let mut collapse = SmallVec::<Anchor, 4>::new();
        let mut pairs = HashSet::new();
        let mut select = |anchor, entry: &AnchorEntry, edge| {
            if entry.delete_behaviour == AnchorDeleteBehaviour::Collapse {
                collapse.push(anchor);
            } else {
                match entry.user {
                    AnchorUser::Direct if edge => edges.push(anchor),
                    AnchorUser::Direct => interior.push(anchor),
                    AnchorUser::Pair(pair) => {
                        pairs.insert(pair);
                    }
                }
            }
        };
        self.bst
            .visit_cut_positions::<U>(start, end, |boundary, position| {
                for &anchor in self.coincident_anchors.get_strict(boundary.as_usize()) {
                    // SAFETY: The cut's reverse group contains only live anchors.
                    let entry = self.live_anchor_entry(anchor);
                    if Some(boundary) != left || entry.affinity == AnchorAffinity::After {
                        select(anchor, entry, position == start);
                    }
                }
            });
        if let Some(boundary) = right {
            for &anchor in self.coincident_anchors.get_strict(boundary.as_usize()) {
                // SAFETY: The cut's reverse group contains only live anchors.
                let entry = self.live_anchor_entry(anchor);
                if entry.affinity == AnchorAffinity::Before {
                    select(anchor, entry, true);
                }
            }
        }

        let survives_pair = |entry: &AnchorEntry| match entry.user {
            AnchorUser::Direct => true,
            AnchorUser::Pair(pair) => !pairs.contains(&pair),
        };
        collapse.retain(|&anchor| survives_pair(self.live_anchor_entry(anchor)));
        let limit = usize::from(crate::sumtree::bst::MAX_BOUNDARY_REFS);
        let edge_refs = [left, right]
            .into_iter()
            .flatten()
            .map(|boundary| self.bst.boundary_ref_count(boundary))
            .sum::<usize>();
        if edge_refs + collapse.len() > limit {
            let survivors = [
                (left, AnchorAffinity::Before),
                (right, AnchorAffinity::After),
            ]
            .into_iter()
            .filter_map(|(boundary, affinity)| boundary.map(|b| (b, affinity)))
            .map(|(boundary, affinity)| {
                self.coincident_anchors
                    .get_strict(boundary.as_usize())
                    .iter()
                    .filter(|&&anchor| {
                        let entry = self.live_anchor_entry(anchor);
                        entry.affinity == affinity && survives_pair(entry)
                    })
                    .count()
            })
            .sum::<usize>();
            if survivors + collapse.len() > limit {
                return Err(EditError::ReferenceOverflow);
            }
        }

        let mut released = Vec::new();
        for pair in pairs {
            let entry = self.take_pair_entry(pair);
            released.extend(self.release_anchor_deferred(entry.start));
            released.extend(self.release_anchor_deferred(entry.end));
        }
        for anchor in edges {
            released.extend(self.release_anchor_deferred(anchor));
        }
        // The range reduction visits every strictly interior cut.
        for anchor in interior {
            let _ = self.release_anchor_deferred(anchor);
        }

        let left = left.filter(|boundary| {
            !self
                .coincident_anchors
                .get_strict(boundary.as_usize())
                .is_empty()
        });
        let right = right.filter(|boundary| {
            !self
                .coincident_anchors
                .get_strict(boundary.as_usize())
                .is_empty()
        });
        let seam = left
            .or(right)
            .or_else(|| collapse.first().map(|&anchor| self.boundary_of(anchor)));
        if let Some(destination) = seam {
            if let (Some(_), Some(source)) = (left, right) {
                while let Some(&anchor) =
                    self.coincident_anchors.get_strict(source.as_usize()).last()
                {
                    let old = self.rebind_anchor_group(anchor, destination).unwrap();
                    if self.bst.release_boundary_deferred(old) {
                        released.push(old);
                    }
                }
            }
            for anchor in collapse {
                if let Some(old) = self.rebind_anchor_group(anchor, destination)
                    && self.bst.release_boundary_deferred(old)
                {
                    released.push(old);
                }
            }
        }
        self.bst
            .delete_range::<U, VALIDATED_BYTES>(start, end, seam, &released, empty);
        Ok(())
    }
}

/// Adapt line and point positions to absolute query origins through existing resolution.
macro_rules! resolved_query_origin {
    ($position:ty) => {
        impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> QueryOrigin<S, U, MAX_WEIGHT>
            for $position
        where
            AnchorBst<S, MAX_WEIGHT>: PositionResolution<$position, U>,
        {
            /// Return an optional retained-boundary origin and a signed displacement in U.
            ///
            /// A missing origin denotes an absolute coordinate. Extents retain their base
            /// origin and add their displacement instead of restarting navigation.
            fn query_origin(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (Option<BoundaryHandle>, i64)
            where
                S::Summary: SizeIn<U>,
            {
                (None, i64::from(model.resolve_position(self).raw))
            }
        }
    };
}

resolved_query_origin!(LineStart);
resolved_query_origin!(LineEnd);
resolved_query_origin!(Point<U>);

/// Adapt row and point spans to endpoint query coordinates through existing resolution.
macro_rules! resolved_query_span {
    ($span:ty) => {
        impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> QuerySpanBounds<S, U, MAX_WEIGHT>
            for $span
        where
            AnchorBst<S, MAX_WEIGHT>: SpanResolution<$span, U>,
        {
            /// Resolve both span coordinates in U while retaining one shared base where the representation supplies it.
            fn query_bounds(self, model: &AnchorBst<S, MAX_WEIGHT>) -> (u32, u32)
            where
                S::Summary: SizeIn<U>,
            {
                let bounds = model.resolve_span(self);
                (bounds.start.raw, bounds.end.raw)
            }
        }
    };
}

resolved_query_span!(Row);
resolved_query_span!(Point<U>);

impl<const MAX_WEIGHT: u32, S: TextSegment> PositionOperations<LineStart>
    for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: LineSummary,
{
    /// Compare document coordinates; handle identities must not be used as positional ordering.
    fn try_compare_pos(
        &mut self,
        first: LineStart,
        second: LineStart,
    ) -> Result<cmp::Ordering, PositionError> {
        self.check_row(first.row().max(second.row()))?;
        Ok(self.compare_pos(first, second))
    }

    fn compare_pos(&mut self, first: LineStart, second: LineStart) -> cmp::Ordering {
        first.row().cmp(&second.row())
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> PositionOperations<LineEnd> for AnchorBst<S, MAX_WEIGHT>
where
    S::Summary: LineSummary,
{
    /// Compare document coordinates; handle identities must not be used as positional ordering.
    fn try_compare_pos(
        &mut self,
        first: LineEnd,
        second: LineEnd,
    ) -> Result<cmp::Ordering, PositionError> {
        self.check_row(first.row().max(second.row()))?;
        Ok(self.compare_pos(first, second))
    }

    fn compare_pos(&mut self, first: LineEnd, second: LineEnd) -> cmp::Ordering {
        first.row().cmp(&second.row())
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> PositionOperations<Point<U>>
    for AnchorBst<S, MAX_WEIGHT>
where
    S: LineLookup<U>,
    S::Summary: SizeIn<U> + LineSummary,
{
    /// Compare document coordinates; handle identities must not be used as positional ordering.
    fn try_compare_pos(
        &mut self,
        first: Point<U>,
        second: Point<U>,
    ) -> Result<cmp::Ordering, PositionError> {
        let positions = self.try_resolve_position_pair(first, second)?;
        Ok(positions.start.raw.cmp(&positions.end.raw))
    }

    fn compare_pos(&mut self, first: Point<U>, second: Point<U>) -> cmp::Ordering {
        first
            .row
            .cmp(&second.row)
            .then_with(|| first.col.cmp(&second.col))
    }
}

// Anchor bounds retain their topology-based implementation. Other new bounds
// resolve through the existing numeric interval operations, keeping their
// normalization and empty-span semantics consistent.
/// Resolve non-anchor bounds and reuse the numeric interval-operation semantics.
macro_rules! resolved_span_operations {
    ($span:ty $(, $generic:ident : $bound:path)*) => {
        impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit, $($generic: $bound),*> SpanOperations<$span, U>
            for AnchorBst<S, MAX_WEIGHT>
        where
            Self: SpanResolution<$span, U>,
        {
            /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
            fn resolve_intersection(
                &mut self,
                first: $span,
                second: $span,
            ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
                let first = self.resolve_span(first);
                let second = self.resolve_span(second);
                self.resolve_intersection(first, second)
            }

            /// Return a contiguous normalized union, or None for disjoint nonempty spans.
            ///
            /// Touching spans join; empty operands are ignored, with two empties choosing
            /// the earlier coordinate.
            fn resolve_union(
                &mut self,
                first: $span,
                second: $span,
            ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
                let first = self.resolve_span(first);
                let second = self.resolve_span(second);
                self.resolve_union(first, second)
            }
        }
    };
}

resolved_span_operations!(Row);
resolved_span_operations!(BoundsSpan<LineStart>);
resolved_span_operations!(BoundsSpan<LineEnd>);

enum BoundsOperation {
    Intersection,
    Union,
}

impl BoundsOperation {
    fn apply<T: Copy + Ord>(&self, first: (T, T), second: (T, T)) -> Option<(T, T)> {
        match self {
            Self::Intersection => intersect_intervals(first, second),
            Self::Union => unite_intervals(first, second),
        }
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment> AnchorBst<S, MAX_WEIGHT> {
    fn absolute_bounds_operation<P: TextPosition, U: TextUnit>(
        &self,
        first: BoundsSpan<P>,
        second: BoundsSpan<P>,
        operation: BoundsOperation,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>>
    where
        Self: SpanResolution<BoundsSpan<P>, U>,
    {
        let a = self.resolve_span(first);
        let b = self.resolve_span(second);
        let (start, end) = operation.apply((a.start.raw, a.end.raw), (b.start.raw, b.end.raw))?;
        Some(BoundsSpan::new(
            AbsolutePosition::new(start),
            AbsolutePosition::new(end),
        ))
    }

    fn point_bounds_operation<U: TextUnit>(
        &self,
        first: BoundsSpan<Point<U>>,
        second: BoundsSpan<Point<U>>,
        operation: BoundsOperation,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>>
    where
        Self: SpanResolution<BoundsSpan<Point<U>>, U>,
    {
        let row = first.start.row;
        if row != first.end.row || row != second.start.row || row != second.end.row {
            return self.absolute_bounds_operation(first, second, operation);
        }
        let a = (first.start.col.raw, first.end.col.raw);
        let b = (second.start.col.raw, second.end.col.raw);
        let result = operation.apply(a, b);
        // Validate every input even if the intersection or union is empty.
        let max = a.0.max(a.1).max(b.0).max(b.1);
        let origin = self
            .resolve_span(BoundsSpan::new(
                Point::new(row, TextSize::zero()),
                Point::new(row, TextSize::new(max)),
            ))
            .start
            .raw;
        let (start, end) = result?;
        Some(BoundsSpan::new(
            AbsolutePosition::new(origin + start),
            AbsolutePosition::new(origin + end),
        ))
    }

    fn extent_bounds_operation<P: TextPosition, U: TextUnit>(
        &self,
        first: BoundsSpan<Extent<P, U>>,
        second: BoundsSpan<Extent<P, U>>,
        operation: BoundsOperation,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>>
    where
        Self: SpanResolution<BoundsSpan<Extent<P, U>>, U>,
    {
        let base = &first.start.base;
        if *base != first.end.base || *base != second.start.base || *base != second.end.base {
            return self.absolute_bounds_operation(first, second, operation);
        }
        let a = (first.start.offset.raw, first.end.offset.raw);
        let b = (second.start.offset.raw, second.end.offset.raw);
        let result = operation.apply(a, b);
        // The extreme offsets validate all operands against the u32 coordinate space.
        let min = a.0.min(a.1).min(b.0).min(b.1);
        let max = a.0.max(a.1).max(b.0).max(b.1);
        let start = Extent {
            base: base.clone(),
            offset: TextOffset::new(min),
        };
        let end = Extent {
            base: first.start.base,
            offset: TextOffset::new(max),
        };
        let minimum = self.resolve_span(BoundsSpan::new(start, end)).start.raw;
        let (start, end) = result?;
        Some(BoundsSpan::new(
            AbsolutePosition::new(minimum + min.abs_diff(start)),
            AbsolutePosition::new(minimum + min.abs_diff(end)),
        ))
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> SpanOperations<BoundsSpan<Point<U>>, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    Self: SpanResolution<BoundsSpan<Point<U>>, U>,
{
    fn resolve_intersection(
        &mut self,
        first: BoundsSpan<Point<U>>,
        second: BoundsSpan<Point<U>>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.point_bounds_operation(first, second, BoundsOperation::Intersection)
    }

    fn resolve_union(
        &mut self,
        first: BoundsSpan<Point<U>>,
        second: BoundsSpan<Point<U>>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.point_bounds_operation(first, second, BoundsOperation::Union)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, P: TextPosition, U: TextUnit>
    SpanOperations<BoundsSpan<Extent<P, U>>, U> for AnchorBst<S, MAX_WEIGHT>
where
    Self: SpanResolution<BoundsSpan<Extent<P, U>>, U>,
{
    fn resolve_intersection(
        &mut self,
        first: BoundsSpan<Extent<P, U>>,
        second: BoundsSpan<Extent<P, U>>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.extent_bounds_operation(first, second, BoundsOperation::Intersection)
    }

    fn resolve_union(
        &mut self,
        first: BoundsSpan<Extent<P, U>>,
        second: BoundsSpan<Extent<P, U>>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        self.extent_bounds_operation(first, second, BoundsOperation::Union)
    }
}

impl<const MAX_WEIGHT: u32, S: TextSegment, U: TextUnit> SpanOperations<Point<U>, U>
    for AnchorBst<S, MAX_WEIGHT>
where
    Self: SpanResolution<Point<U>, U>,
{
    /// Return normalized bounds for the nonempty intersection, or None for empty/disjoint spans.
    fn resolve_intersection(
        &mut self,
        first: Point<U>,
        second: Point<U>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        if first.row == second.row {
            let col = first.col.min(second.col);
            return (col != TextSize::zero())
                .then(|| self.resolve_span(Point::new(first.row, col)));
        }
        let first = self.resolve_span(first);
        let second = self.resolve_span(second);
        self.resolve_intersection(first, second)
    }

    /// Return the intersection length, using zero for empty or disjoint spans.
    fn intersection_size(&mut self, first: Point<U>, second: Point<U>) -> TextSize<U> {
        if first.row == second.row {
            return first.col.min(second.col);
        }
        let first = self.resolve_span(first);
        let second = self.resolve_span(second);
        self.intersection_size(first, second)
    }

    /// Return a contiguous normalized union, or None for disjoint nonempty spans.
    ///
    /// Touching spans join; empty operands are ignored, with two empties choosing
    /// the earlier coordinate.
    fn resolve_union(
        &mut self,
        first: Point<U>,
        second: Point<U>,
    ) -> Option<BoundsSpan<AbsolutePosition<U>>> {
        if first.row == second.row {
            return Some(self.resolve_span(Point::new(first.row, first.col.max(second.col))));
        }
        let first = self.resolve_span(first);
        let second = self.resolve_span(second);
        self.resolve_union(first, second)
    }

    /// Return the contiguous union length, or zero when no contiguous union exists.
    fn union_size(&mut self, first: Point<U>, second: Point<U>) -> TextSize<U> {
        if first.row == second.row {
            return first.col.max(second.col);
        }
        let first = self.resolve_span(first);
        let second = self.resolve_span(second);
        self.union_size(first, second)
    }
}
