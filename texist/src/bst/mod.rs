//! Implicit-topology Boundary Subdivision Tree storage and navigation.
//!
//! Every occupied node has either two children or no children. Leaves own segments;
//! internal nodes own subdivision handles. A node at index i has children 2i and
//! 2i + 1. Boundary handles remain stable when nodes move: their pool entries track
//! the current index. Each node stores its subtree summary. Absolute prefixes
//! are derived from topology. Removing a subdivision merges text; deleting a text range
//! is a separate operation. Handles must belong to this tree and remain live.
//!
//! Callers can explicitly rebalance the whole tree.

use crate::model::{anchor::AnchorAffinity, unit::TextUnit};
use std::{
    cmp,
    collections::HashSet,
    marker::PhantomData,
    mem::ManuallyDrop,
    num::NonZeroU32,
    ops::{AddAssign, Range, RangeInclusive},
    ptr,
    sync::OnceLock,
};
use unyk::{
    collections::{SlabArray, SlabPool},
    marker::PhantomInvariant,
    mem::OutputBuffer,
    num::AdditiveIdentity,
};

// An arbitrary TextSegment can panic after consuming a leaf. In unwind builds
// stale topology is allowed to reach these accessors; check indices, occupancy
// and union tags at the point of use. Abort builds never resume the interrupted
// operation and can use the invariants of a completed edit.
pub(crate) trait LiveSlots<T> {
    /// In abort builds, index must designate an initialized occupied slot.
    unsafe fn live_slot(&self, index: usize) -> &T;
    /// In abort builds, index must designate an initialized occupied slot.
    unsafe fn live_slot_mut(&mut self, index: usize) -> &mut T;
}

impl<T> LiveSlots<T> for SlabArray<T> {
    #[inline]
    unsafe fn live_slot(&self, index: usize) -> &T {
        #[cfg(panic = "unwind")]
        {
            self.get_strict(index)
        }
        #[cfg(panic = "abort")]
        unsafe {
            self.get_unchecked(index)
        }
    }

    #[inline]
    unsafe fn live_slot_mut(&mut self, index: usize) -> &mut T {
        #[cfg(panic = "unwind")]
        {
            self.get_mut_strict(index)
        }
        #[cfg(panic = "abort")]
        unsafe {
            self.get_mut_unchecked(index)
        }
    }
}

impl<T> LiveSlots<T> for SlabPool<T> {
    #[inline]
    unsafe fn live_slot(&self, index: usize) -> &T {
        #[cfg(panic = "unwind")]
        {
            self.get_strict(index)
        }
        #[cfg(panic = "abort")]
        unsafe {
            self.get_unchecked(index)
        }
    }

    #[inline]
    unsafe fn live_slot_mut(&mut self, index: usize) -> &mut T {
        #[cfg(panic = "unwind")]
        {
            self.get_mut_strict(index)
        }
        #[cfg(panic = "abort")]
        unsafe {
            self.get_unchecked_mut(index)
        }
    }
}

pub(crate) trait ReleaseLiveSlot {
    /// In abort builds, index must designate an initialized occupied slot.
    unsafe fn release_live_slot(&mut self, index: usize);
}

impl<T> ReleaseLiveSlot for SlabPool<T> {
    #[inline]
    unsafe fn release_live_slot(&mut self, index: usize) {
        #[cfg(panic = "unwind")]
        self.release_strict(index);
        #[cfg(panic = "abort")]
        unsafe {
            self.release_unchecked(index)
        };
    }
}

/// A rejected boundary or text operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditError {
    /// A supplied coordinate falls outside the document.
    OutOfBounds,
    /// A coordinate does not identify a valid split in the text storage.
    InvalidSplit,
    /// A boundary, anchor, or pair slot is not occupied.
    InvalidHandle,
    /// A pair owns the anchor and must be destroyed as a unit.
    PairOwnedAnchor,
    /// Snapshot edit ranges overlap.
    OverlappingEdits,
    /// A batch of positions was not sorted.
    UnsortedPositions,
    /// The caller's output buffer is too short.
    OutputTooShort,
    /// The resulting size cannot be represented.
    SizeOverflow,
    /// A cut would exceed the boundary's reference limit.
    ReferenceOverflow,
    /// The requested cut cannot be represented by the implicit topology.
    NodeIndexOverflow,
    /// The supplied branch does not select a child.
    InvalidBranch,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfBounds => "position is out of bounds",
            Self::InvalidSplit => "invalid text split position",
            Self::InvalidHandle => "invalid handle",
            Self::PairOwnedAnchor => "owned anchors must be destroyed through their pair",
            Self::OverlappingEdits => "batch selections overlap",
            Self::UnsortedPositions => "positions must be nondecreasing",
            Self::OutputTooShort => "output buffer is too short",
            Self::SizeOverflow => "text size overflow",
            Self::ReferenceOverflow => "boundary reference count overflow",
            Self::NodeIndexOverflow => "node index overflow",
            Self::InvalidBranch => "branch offset must be zero or one",
        })
    }
}

impl std::error::Error for EditError {}

/// A full binary subdivision tree with stable boundary handles and local summaries.
///
/// Leaves own text segments; internal nodes represent cuts between them. Tree
/// indices encode topology and can change during promotion. Boundary identities
/// are kept separately in a reference-counted pool.
///
/// If you catch a panic from a mutation in an unwind build, discard the tree and
/// its handles. A panic during topology repair can leave the tree unusable.
pub struct Bst<S: TextSegment> {
    /// Sparse occupied slots addressed by implicit topology indices.
    nodes: SlabArray<Option<Node<S>>>,
    /// Stable boundary identities, reference counts, and current node locations.
    boundaries: SlabPool<BoundaryEntry>,
}

/// A borrowed view of a boundary's cached node location. Creating or dropping
/// a session does not change the boundary's reference count.
pub struct BstSession<'s, S: TextSegment> {
    /// Immutably borrowed tree; outside mutation is excluded for this borrow.
    bst: &'s Bst<S>,
    /// Cached internal-node index of the focused live boundary.
    node: NodeIndex,
    prefix: OnceLock<S::Summary>,
}

/// An exclusive session focused on one boundary. Session operations preserve
/// its node location; releasing the focused boundary consumes the session.
pub struct BstSessionMut<'s, S: TextSegment> {
    /// Exclusively borrowed tree; mutations are restricted to session operations.
    bst: &'s mut Bst<S>,
    /// Cached focus index, preserved by the currently exposed mutations.
    node: NodeIndex,
    prefix: OnceLock<S::Summary>,
}

impl<S: TextSegment> Bst<S> {
    /// Borrow a boundary and cache its current node index without retaining a reference.
    #[inline]
    pub fn session<'s>(&'s self, boundary: BoundaryHandle) -> BstSession<'s, S> {
        BstSession {
            bst: self,
            node: self.get_boundary(boundary).node,
            prefix: OnceLock::new(),
        }
    }

    /// Obtain a mutable session if the handle's slot is live.
    pub fn try_session_mut(
        &mut self,
        boundary: BoundaryHandle,
    ) -> Result<BstSessionMut<'_, S>, EditError> {
        let node = self
            .boundaries
            .get(boundary.as_usize())
            .ok_or(EditError::InvalidHandle)?
            .node;
        Ok(BstSessionMut {
            bst: self,
            node,
            prefix: OnceLock::new(),
        })
    }

    /// Exclusively borrow a boundary and cache its node index without retaining a reference.
    #[inline]
    pub fn session_mut<'s>(&'s mut self, boundary: BoundaryHandle) -> BstSessionMut<'s, S> {
        let node = self.get_boundary(boundary).node;
        BstSessionMut {
            bst: self,
            node,
            prefix: OnceLock::new(),
        }
    }
}

/// Walk neighboring cuts during a sequence of nearby queries in one coordinate unit.
///
/// The immutable borrow keeps both topology and cached positions current.
pub struct BstBoundaryCursor<'s, S: TextSegment, U: TextUnit> {
    bst: &'s Bst<S>,
    origin: u32,
    size: u32,
    left: Option<(NodeIndex, u32)>,
    right: Option<(NodeIndex, u32)>,
    unit: PhantomInvariant<U>,
}

impl<S: TextSegment, U: TextUnit> BstBoundaryCursor<'_, S, U>
where
    S::Summary: SizeIn<U>,
{
    /// Return the nearest cut or document edge, preferring the lower position on ties.
    /// The displacement is measured from the original focus. Nearby queries reuse
    /// the current bracket, and longer moves walk the intervening cuts.
    pub fn nearest_at_offset(&mut self, offset: i32) -> u32 {
        let position = self
            .origin
            .checked_add_signed(offset)
            .expect("position is out of bounds");
        assert!(position <= self.size, "position is out of bounds");
        while let Some((node, at)) = self.left {
            if at <= position {
                break;
            }
            self.right = self.left;
            self.left = self.adjacent::<Left>(node, at);
        }
        while let Some((node, at)) = self.right {
            if at >= position {
                break;
            }
            self.left = self.right;
            self.right = self.adjacent::<Right>(node, at);
        }
        let left = self.left.map_or(0, |(_, at)| at);
        let right = self.right.map_or(self.size, |(_, at)| at);
        if position - left <= right - position {
            left
        } else {
            right
        }
    }

    fn adjacent<B: Branch>(&self, node: NodeIndex, at: u32) -> Option<(NodeIndex, u32)> {
        let (leaf, entry) = self.bst.fringe_leaf::<B>(node);
        let next = Bst::<S>::adjacent_ancestor::<B>(leaf)?;
        let distance = entry.local_summary.size_in();
        let next_at = if B::SIBLING_OFFSET == Left::SIBLING_OFFSET {
            at - distance
        } else {
            at + distance
        };
        Some((next, next_at))
    }
}

impl<'s, S: TextSegment> BstSession<'s, S> {
    /// Start a moving nearest-boundary cursor at the retained focus.
    pub fn boundary_cursor<U: TextUnit>(&self) -> BstBoundaryCursor<'s, S, U>
    where
        S::Summary: SizeIn<U>,
    {
        let origin = self.resolve_boundary::<U>();
        let mut cursor = BstBoundaryCursor {
            bst: self.bst,
            origin,
            size: self.bst.size_in::<U>(),
            left: Some((self.node, origin)),
            right: None,
            unit: PhantomData,
        };
        cursor.right = cursor.adjacent::<Right>(self.node, origin);
        cursor
    }
}

/// A strictly surrounding boundary and its distance in the query's selected unit.
///
/// A missing boundary denotes the corresponding document edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundaryDistance {
    /// Strict neighbor identity, or None for the corresponding document edge.
    pub boundary: Option<BoundaryHandle>,
    /// Nonnegative distance from the query to this neighbor or edge, in the query unit.
    pub distance: u32,
}

/// Exact and strictly surrounding boundaries. Missing sides refer to the
/// document endpoints; distances use the unit selected by the query method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundaryQueryResult {
    /// Absolute query coordinate in the unit selected by the query method.
    pub position: u32,
    /// Existing boundary exactly at position, without acquiring a reference.
    pub at: Option<BoundaryHandle>,
    /// Strictly preceding boundary or document-start fallback.
    pub left: BoundaryDistance,
    /// Strictly following boundary or document-end fallback.
    pub right: BoundaryDistance,
}

/// A single descent identifies the cut or the leaf-local edit coordinate.
pub(crate) enum InsertionSite {
    Cut(NodeIndex, BoundaryHandle),
    Leaf(NodeIndex, u32),
}

/// One snapshot replacement expressed as bytes inside an unchanged leaf.
struct LeafEdit {
    leaf: NodeIndex,
    bytes: Range<u32>,
}

impl<S: TextSegment> Bst<S> {
    /// Locate the segment containing a unit at position, returning its local
    /// offset in U. Cuts select text on their right; EOF has no unit to read.
    pub fn segment_at_position<U: TextUnit>(&self, position: u32) -> (&S, u32)
    where
        S::Summary: SizeIn<U>,
    {
        assert!(position < self.size_in::<U>(), "position has no text unit");
        let mut index = NodeIndex::ROOT;
        let mut local = position;
        loop {
            let node = unsafe { self.get_node_unchecked(index) };
            if node.is_leaf() {
                return (unsafe { node.leaf_unchecked() }, local);
            }
            let left = index.left();
            let size = self.subtree_size::<U>(left);
            if local < size {
                index = left;
            } else {
                local -= size;
                index = index.right();
            }
        }
    }

    /// Visit intersecting segments in text order. Input bounds use U and are
    /// normalized; the callback receives segment-local byte ranges. Full leaves
    /// require no unit conversion, and subtrees outside the range are skipped.
    pub fn visit_segments_in_span<U: TextUnit>(
        &self,
        start: u32,
        end: u32,
        mut visit: impl FnMut(&S, Range<u32>),
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let (start, end) = (start.min(end), start.max(end));
        assert!(end <= self.size_in::<U>(), "span is out of bounds");
        if start != end {
            self.visit_segments_under::<U>(NodeIndex::ROOT, 0, start, end, &mut visit);
        }
    }

    /// Visit intersecting leaves below an occupied node and convert only partial-leaf endpoints to bytes.
    fn visit_segments_under<U: TextUnit>(
        &self,
        index: NodeIndex,
        offset: u32,
        start: u32,
        end: u32,
        visit: &mut impl FnMut(&S, Range<u32>),
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let node = unsafe { self.get_node_unchecked(index) };
        let size = node.local_summary.size_in();
        if size == 0 || end <= offset || offset + size <= start {
            return;
        }
        if node.is_leaf() {
            let segment = unsafe { node.leaf_unchecked() };
            let start = start.max(offset) - offset;
            let end = end.min(offset + size) - offset;
            let byte_start = if start == 0 {
                0
            } else {
                segment.byte_position(start)
            };
            let byte_end = if end == size {
                node.local_summary.size()
            } else {
                segment.byte_position(end)
            };
            visit(segment, byte_start..byte_end);
        } else {
            let cut = offset + self.subtree_size::<U>(index.left());
            if start < cut {
                self.visit_segments_under::<U>(index.left(), offset, start, end, visit);
            }
            if cut < end {
                self.visit_segments_under::<U>(index.right(), cut, start, end, visit);
            }
        }
    }

    // Batch edits defer structural repair until the text range and all released
    // cuts are known. A zero-count entry stays allocated until that repair.
    /// Decrement a boundary reference without repairing topology; return whether it reached zero.
    ///
    /// The caller must include zero-count cuts in subsequent batch repair before
    /// exposing the tree for ordinary operations.
    pub(crate) fn release_boundary_deferred(&mut self, boundary: BoundaryHandle) -> bool {
        self.get_boundary_mut(boundary).dec_ref_count()
    }

    /// Deletes text and repairs all cuts released by the model as one batch.
    /// The caller has destroyed interior handles and coalesced surviving edge
    /// handles onto `seam`; no other live cut may lie inside the deleted range.
    pub(crate) fn delete_range<U: TextUnit>(
        &mut self,
        start: u32,
        end: u32,
        seam: Option<BoundaryHandle>,
        released: &[BoundaryHandle],
        empty: impl Fn() -> S,
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let original_size = self.size_in::<U>();
        assert!(
            start <= end && end <= original_size,
            "deletion is out of bounds"
        );
        if start == end {
            return;
        }
        let seam_node = seam.map(|boundary| self.boundary_node(boundary));
        let mut dirty = HashSet::new();
        // Interior cuts are reached through range pruning. Pair destruction can
        // also release cuts outside the range, so mark just those repair paths.
        for &boundary in released {
            let entry = self.get_boundary(boundary);
            debug_assert_eq!(entry.ref_count, 0);
            let position = self.resolve_boundary_node::<U>(entry.node);
            if position <= start || position >= end {
                let mut node = Some(entry.node);
                while let Some(index) = node {
                    if !dirty.insert(index) {
                        break;
                    }
                    node = index.parent();
                }
            }
        }
        {
            if !self.reduce_deleted_range::<U>(
                NodeIndex::ROOT,
                0,
                start..end,
                seam_node,
                &dirty,
                &empty,
            ) {
                *unsafe { self.nodes.live_slot_mut(NodeIndex::ROOT.as_usize()) } =
                    Some(Node::new_leaf(empty()));
            }
            debug_assert_eq!(self.size_in::<U>(), original_size - (end - start));
        }
    }

    /// Reduce an occupied subtree using original deletion coordinates.
    ///
    /// Return whether a subtree survives. Preserve the seam cut and released-cut
    /// repair paths; trim partial leaves, discard covered subtrees, and repair parents.
    fn reduce_deleted_range<U: TextUnit>(
        &mut self,
        node: NodeIndex,
        first: u32,
        range: Range<u32>,
        seam: Option<NodeIndex>,
        dirty: &HashSet<NodeIndex>,
        empty: &impl Fn() -> S,
    ) -> bool
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        // Read original coordinates before children change summaries or move.
        let entry = unsafe { self.get_node_unchecked(node) };
        let (start, end) = (range.start, range.end);
        let last = first + entry.local_summary.size_in();
        if start <= first && last <= end && !seam.is_some_and(|index| node.is_ancestor_of(index)) {
            self.free_released_subtree(node);
            return false;
        }
        if (last <= start || end <= first) && !dirty.contains(&node) {
            return true;
        }
        if entry.is_leaf() {
            let local_start = start.saturating_sub(first).min(last - first);
            let local_end = end.saturating_sub(first).min(last - first);
            let segment = unsafe { entry.leaf_unchecked() };
            let byte_start = segment.byte_position(local_start);
            let byte_end = segment.byte_position(local_end);
            let entry = unsafe { self.take_node_unchecked(node) };
            let segment = entry
                .into_leaf_segment()
                .replace_byte_range(byte_start..byte_end, None);
            // SAFETY: Taking the old leaf left this slot allocated.
            *unsafe { self.nodes.get_mut_unchecked(node.as_usize()) } =
                Some(Node::new_leaf(segment));
            return true;
        }
        let boundary = unsafe { entry.get_boundary_unchecked() };
        let cut = first + self.subtree_size::<U>(node.left());
        let left =
            self.reduce_deleted_range::<U>(node.left(), first, range.clone(), seam, dirty, empty);
        let right = self.reduce_deleted_range::<U>(node.right(), cut, range, seam, dirty, empty);
        // SAFETY: This node's cut survives both child reductions.
        if unsafe { self.boundaries.live_slot(boundary.as_usize()) }.ref_count != 0 {
            // A live endpoint cut must retain two children even if one side
            // (or the entire document) has become empty.
            for (present, child) in [(left, node.left()), (right, node.right())] {
                if !present {
                    *unsafe { self.nodes.live_slot_mut(child.as_usize()) } =
                        Some(Node::new_leaf(empty()));
                }
            }
            self.refresh_node(node);
            return true;
        }
        match (left, right) {
            (false, false) => {
                drop(unsafe { self.take_node_unchecked(node) });
                // SAFETY: The boundary belongs to the internal node just removed.
                unsafe { self.boundaries.release_live_slot(boundary.as_usize()) };
                false
            }
            (true, false) => {
                self.replace_with_child::<Left>(node);
                true
            }
            (false, true) => {
                self.replace_with_child::<Right>(node);
                true
            }
            (true, true) => {
                self.coalesce_released_boundary(node);
                true
            }
        }
    }

    /// Drop an occupied subtree whose internal boundaries all have zero references.
    ///
    /// Panics if a live boundary would be discarded.
    fn free_released_subtree(&mut self, node: NodeIndex) {
        let entry = unsafe { self.take_node_unchecked(node) };
        if let Some(boundary) = entry.get_boundary() {
            assert_eq!(
                // SAFETY: The occupied node owns this cut until release below.
                unsafe { self.boundaries.live_slot(boundary.as_usize()) }.ref_count,
                0,
                "live boundary inside deleted subtree"
            );
            // SAFETY: The cut was just checked and has no remaining references.
            unsafe { self.boundaries.release_live_slot(boundary.as_usize()) };
            self.free_released_subtree(node.left());
            self.free_released_subtree(node.right());
        }
    }

    // Both child trees have already been reduced. Repair their seam without
    // refreshing ancestors or shifting the suffix once per removed boundary.
    /// Remove a zero-reference cut after both children have been reduced.
    ///
    /// Merge the adjacent fringe leaves and repair local topology.
    fn coalesce_released_boundary(&mut self, node: NodeIndex) {
        let boundary = unsafe { self.get_node_unchecked(node).get_boundary_unchecked() };
        debug_assert_eq!(self.get_boundary(boundary).ref_count, 0);
        let mut left = node.left();
        while unsafe { self.get_node_unchecked(left) }.is_internal() {
            left = left.right();
        }
        let mut right = node.right();
        while unsafe { self.get_node_unchecked(right) }.is_internal() {
            right = right.left();
        }
        let left_leaf = unsafe { self.take_node_unchecked(left) };
        let right_leaf = unsafe { self.take_node_unchecked(right) };
        let merged = S::merge(
            left_leaf.into_leaf_segment(),
            right_leaf.into_leaf_segment(),
        );
        *unsafe { self.nodes.live_slot_mut(right.as_usize()) } = Some(Node::new_leaf(merged));
        let mut current = unsafe { right.parent_unchecked() };
        while current != node {
            self.refresh_node(current);
            current = unsafe { current.parent_unchecked() };
        }
        if left == node.left() {
            self.replace_with_child::<Right>(node);
        } else {
            let predecessor = unsafe { left.parent_unchecked() };
            let replacement = unsafe {
                self.get_node_unchecked(predecessor)
                    .get_boundary_unchecked()
            };
            unsafe {
                self.get_node_mut_unchecked(node)
                    .replace_boundary_unchecked(replacement)
            };
            unsafe {
                self.get_node_mut_unchecked(predecessor)
                    .replace_boundary_unchecked(boundary)
            };
            // SAFETY: Both occupied nodes owned these cuts before exchanging them.
            unsafe {
                self.boundaries.live_slot_mut(replacement.as_usize()).node = node;
                self.boundaries.live_slot_mut(boundary.as_usize()).node = predecessor;
            }
            self.replace_with_child::<Left>(predecessor);
            let mut current = unsafe { predecessor.parent_unchecked() };
            while current != node {
                self.refresh_node(current);
                current = unsafe { current.parent_unchecked() };
            }
            self.refresh_node(node);
        }
    }

    /// Inserts a segment at an absolute position. An existing boundary remains
    /// before the insertion; its right subtree receives the new segment.
    pub fn insert_segment_at_position<U: TextUnit>(&mut self, position: u32, inserted: S)
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.try_insert_segment_at_position::<U>(position, inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Insert after checking the coordinate and both unit and canonical sizes.
    pub fn try_insert_segment_at_position<U: TextUnit>(
        &mut self,
        position: u32,
        inserted: S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let size = self.size_in::<U>();
        if position > size {
            return Err(EditError::OutOfBounds);
        }
        let summary = inserted.summary();
        size.checked_add(summary.size_in())
            .ok_or(EditError::SizeOverflow)?;
        self.check_byte_growth(summary.size())?;
        match self.locate_insertion::<U>(position) {
            InsertionSite::Cut(node, _) => {
                self.insert_at_known_cut::<Right>(node, inserted);
                Ok(())
            }
            InsertionSite::Leaf(node, local) => self.try_insert_at_leaf::<U>(node, local, inserted),
        }
    }

    pub(crate) fn locate_insertion<U: TextUnit>(&self, position: u32) -> InsertionSite
    where
        S::Summary: SizeIn<U>,
    {
        let (node, local) = self.query_relative::<U>(position, NodeIndex::ROOT);
        match unsafe { self.get_node_unchecked(node) }.get_boundary() {
            Some(handle) => InsertionSite::Cut(node, handle),
            None => InsertionSite::Leaf(node, local),
        }
    }

    /// Insert into an already located leaf after the document size checks.
    pub(crate) fn try_insert_at_leaf<U: TextUnit>(
        &mut self,
        node: NodeIndex,
        local: u32,
        inserted: S,
    ) -> Result<(), EditError>
    where
        S: BytePosition<U>,
    {
        let at = self.leaf_byte_position::<U>(node, local)?;
        self.update_leaf_segment(node, |segment| {
            segment.replace_byte_range(at..at, Some(inserted))
        });
        Ok(())
    }

    pub(crate) fn leaf_byte_position<U: TextUnit>(
        &self,
        node: NodeIndex,
        local: u32,
    ) -> Result<u32, EditError>
    where
        S: BytePosition<U>,
    {
        let segment = unsafe { self.get_node_unchecked(node).leaf_unchecked() };
        segment
            .try_byte_position(local)
            .ok_or(EditError::InvalidSplit)
    }

    pub(crate) fn check_byte_growth(&self, bytes: u32) -> Result<(), EditError> {
        unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .size()
            .checked_add(bytes)
            .ok_or(EditError::SizeOverflow)?;
        Ok(())
    }

    /// Inserts on the selected side of a boundary. Left appends to its left
    /// subtree, moving the boundary after the insertion; Right prepends to its
    /// right subtree, preserving the boundary before the insertion.
    pub fn insert_segment_at_boundary<B: Branch>(&mut self, boundary: BoundaryHandle, inserted: S) {
        self.insert_beside_cut::<B>(self.boundary_node(boundary), inserted);
    }

    /// Insert beside a boundary after checking its handle, side and canonical size.
    pub fn try_insert_segment_at_boundary<B: Branch>(
        &mut self,
        boundary: BoundaryHandle,
        inserted: S,
    ) -> Result<(), EditError> {
        let node = self
            .boundaries
            .get(boundary.as_usize())
            .ok_or(EditError::InvalidHandle)?
            .node;
        self.try_insert_beside_cut::<B>(node, inserted)
    }

    fn try_insert_beside_cut<B: Branch>(
        &mut self,
        node: NodeIndex,
        inserted: S,
    ) -> Result<(), EditError> {
        if B::SIBLING_OFFSET > 1 {
            return Err(EditError::InvalidBranch);
        }
        self.check_byte_growth(inserted.summary().size())?;
        if B::SIBLING_OFFSET == Left::SIBLING_OFFSET {
            self.insert_at_known_cut::<Left>(node, inserted);
        } else {
            self.insert_at_known_cut::<Right>(node, inserted);
        }
        Ok(())
    }

    #[inline]
    fn insert_beside_cut<B: Branch>(&mut self, node: NodeIndex, inserted: S) {
        self.try_insert_beside_cut::<B>(node, inserted)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Preflight the extra cut needed when an insertion separates affinities.
    pub(crate) fn check_insertion_split<U: TextUnit>(
        &self,
        node: NodeIndex,
        position: u32,
        moved: usize,
    ) -> Result<(), EditError>
    where
        S::Summary: SizeIn<U>,
    {
        let (fringe, entry) = self.fringe_leaf::<Right>(node);
        if entry.local_summary.size_in() == 0 {
            let mut next = Self::adjacent_ancestor::<Right>(fringe);
            let mut existing = false;
            while let Some(index) = next {
                if self.resolve_boundary_node::<U>(index) != position {
                    break;
                }
                existing = true;
                let handle = unsafe { self.get_node_unchecked(index).get_boundary_unchecked() };
                if self.boundary_ref_count(handle) + moved + 1 > usize::from(u8::MAX) {
                    return Err(EditError::ReferenceOverflow);
                }
                next = self.adjacent_boundary::<Right>(index);
            }
            if existing {
                return Ok(());
            }
        }
        if fringe.get() > u32::MAX / 2 {
            return Err(EditError::NodeIndexOverflow);
        }
        Ok(())
    }

    /// Insert beside a known cut after checking the document size.
    /// The caller selects Left or Right and the cut remains in its slot.
    pub(crate) fn insert_at_known_cut<B: Branch>(&mut self, cut: NodeIndex, inserted: S) {
        let (node, _) = self.fringe_leaf::<B>(cut);
        self.update_leaf_segment(node, |segment| {
            if B::SIBLING_OFFSET == Left::SIBLING_OFFSET {
                S::merge(segment, inserted)
            } else {
                segment.replace_byte_range(0..0, Some(inserted))
            }
        });
    }

    /// Locate a replacement that stays inside one leaf. A permitted start cut
    /// stays before the replacement; a cut at the end still needs anchor repair.
    pub(crate) fn leaf_for_replacement<U: TextUnit>(
        &self,
        start: u32,
        end: u32,
        keep_start: &impl Fn(BoundaryHandle) -> bool,
    ) -> Option<(NodeIndex, u32)>
    where
        S::Summary: SizeIn<U>,
    {
        let mut node = NodeIndex::ROOT;
        let mut prefix = 0;
        loop {
            let entry = unsafe { self.get_node_unchecked(node) };
            let Some(boundary) = entry.get_boundary() else {
                return Some((node, prefix));
            };
            let cut = prefix + self.subtree_size::<U>(node.left());
            if start < cut {
                if end >= cut {
                    return None;
                }
                node = node.left();
            } else {
                if start == cut && !keep_start(boundary) {
                    return None;
                }
                prefix = cut;
                node = node.right();
            }
        }
    }

    /// Replace a range already known to lie inside the leaf.
    pub(crate) fn replace_in_leaf<U: TextUnit>(
        &mut self,
        leaf: NodeIndex,
        prefix: u32,
        start: u32,
        end: u32,
        replacement: S,
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let entry = unsafe { self.get_node_unchecked(leaf) };
        let segment = unsafe { entry.leaf_unchecked() };
        let first = segment.byte_position(start - prefix);
        let last = segment.byte_position(end - prefix);
        let summary = replacement.summary();
        let insert = summary.size_in() != 0;
        let inserted_bytes = if insert { summary.size() } else { 0 };
        (unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .size()
            - (last - first))
            .checked_add(inserted_bytes)
            .expect("text size overflow");
        self.update_leaf_segment(leaf, |segment| {
            segment.replace_byte_range(first..last, insert.then_some(replacement))
        });
    }

    /// Apply sorted, disjoint snapshot edits whose ranges stay within leaves.
    ///
    /// Return the replacement untouched when any edit needs anchor repair.
    pub(crate) fn try_replace_leaf_ranges<U: TextUnit>(
        &mut self,
        ranges: &[(u32, u32)],
        replacement: S,
        keep_start: &impl Fn(BoundaryHandle) -> bool,
    ) -> Result<(), S>
    where
        S: BytePosition<U> + Clone,
        S::Summary: SizeIn<U>,
    {
        let mut edits = Vec::with_capacity(ranges.len());
        if !self.collect_leaf_edits::<U>(NodeIndex::ROOT, 0, ranges, &mut edits, keep_start) {
            return Err(replacement);
        }

        // The caller checked size in U. Native-unit rope edits must also
        // fit the canonical byte coordinate space at each snapshot step.
        let summary = replacement.summary();
        let insert = summary.size_in() != 0;
        let replacement_bytes = if insert { summary.size() } else { 0 };
        let mut size = unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .size();
        for edit in edits.iter().rev() {
            size = (size - (edit.bytes.end - edit.bytes.start))
                .checked_add(replacement_bytes)
                .expect("text size overflow");
        }

        let mut remaining = edits.len();
        let mut replacement = insert.then_some(replacement);
        {
            self.apply_leaf_edits(NodeIndex::ROOT, &edits, &mut || {
                remaining -= 1;
                if remaining == 0 {
                    replacement.take()
                } else {
                    replacement.as_ref().cloned()
                }
            });
        }
        Ok(())
    }

    /// Share descent for sorted ranges and convert endpoints against the original leaves.
    fn collect_leaf_edits<U: TextUnit>(
        &self,
        node: NodeIndex,
        prefix: u32,
        ranges: &[(u32, u32)],
        edits: &mut Vec<LeafEdit>,
        keep_start: &impl Fn(BoundaryHandle) -> bool,
    ) -> bool
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        if ranges.is_empty() {
            return true;
        }
        let entry = unsafe { self.get_node_unchecked(node) };
        if entry.is_leaf() {
            let segment = unsafe { entry.leaf_unchecked() };
            edits.extend(ranges.iter().map(|&(start, end)| LeafEdit {
                leaf: node,
                bytes: segment.byte_position(start - prefix)..segment.byte_position(end - prefix),
            }));
            return true;
        }

        let cut = prefix + self.subtree_size::<U>(node.left());
        let (left, right) = ranges.split_at(ranges.partition_point(|&(start, _)| start < cut));
        if left.last().is_some_and(|&(_, end)| end >= cut)
            || right.first().is_some_and(|&(start, _)| {
                start == cut && !keep_start(entry.get_boundary().unwrap())
            })
        {
            return false;
        }
        self.collect_leaf_edits::<U>(node.left(), prefix, left, edits, keep_start)
            && self.collect_leaf_edits::<U>(node.right(), cut, right, edits, keep_start)
    }

    /// Apply edited leaves in document order and refresh their shared ancestors.
    fn apply_leaf_edits(
        &mut self,
        node: NodeIndex,
        edits: &[LeafEdit],
        replacement: &mut impl FnMut() -> Option<S>,
    ) {
        if edits.is_empty() {
            return;
        }
        if unsafe { self.get_node_unchecked(node) }.is_leaf() {
            let segment = unsafe { self.take_node_unchecked(node) }.into_leaf_segment();
            let updated = if let [edit] = edits {
                segment.replace_byte_range(edit.bytes.clone(), replacement())
            } else {
                // Split back to front so each saved suffix contains only the
                // unchanged text immediately after its edit.
                let mut segment = segment;
                let mut suffixes = Vec::with_capacity(edits.len() - 1);
                for edit in edits[1..].iter().rev() {
                    let (through_end, suffix) = segment.split(edit.bytes.end);
                    (segment, _) = through_end.split(edit.bytes.start);
                    suffixes.push(suffix);
                }
                let first = &edits[0].bytes;
                let (through_end, suffix) = segment.split(first.end);
                (segment, _) = through_end.split(first.start);
                for suffix in std::iter::once(suffix).chain(suffixes.into_iter().rev()) {
                    if let Some(inserted) = replacement() {
                        segment = S::merge(segment, inserted);
                    }
                    segment = S::merge(segment, suffix);
                }
                segment
            };
            // SAFETY: Taking the old leaf left this slot allocated.
            *unsafe { self.nodes.get_mut_unchecked(node.as_usize()) } =
                Some(Node::new_leaf(updated));
            return;
        }

        let (left, right) = edits.split_at(edits.partition_point(|edit| edit.leaf < node));
        self.apply_leaf_edits(node.left(), left, replacement);
        self.apply_leaf_edits(node.right(), right, replacement);
        self.refresh_node(node);
    }

    /// Replace an occupied leaf and refresh only its ancestor path.
    fn update_leaf_segment(&mut self, node: NodeIndex, update: impl FnOnce(S) -> S) {
        let mut entry = unsafe { self.take_node_unchecked(node) };
        let previous = std::mem::replace(&mut entry.local_summary, S::Summary::ZERO);
        let leaf = Node::new_leaf(update(entry.into_leaf_segment()));
        let unchanged = previous.same_summary(&leaf.local_summary);
        // SAFETY: Taking the old leaf left this slot allocated.
        *unsafe { self.nodes.get_mut_unchecked(node.as_usize()) } = Some(leaf);
        if !unchanged {
            let mut current = node;
            while let Some(parent) = current.parent() {
                self.refresh_node(parent);
                current = parent;
            }
        }
    }

    /// Find an exact existing cut at an absolute position in U without retaining it.
    pub fn boundary_at_position<U: TextUnit>(&self, position: u32) -> Option<BoundaryHandle>
    where
        S::Summary: SizeIn<U>,
    {
        assert!(position <= self.size_in::<U>(), "position is out of bounds");
        let (node, _) = self.query_relative::<U>(position, NodeIndex::ROOT);
        unsafe { self.get_node_unchecked(node) }.get_boundary()
    }

    /// Validate both split positions and locate any endpoint cuts in one shared descent.
    /// The caller supplies ordered endpoints within the document.
    pub(crate) fn checked_span_end_cuts<U: TextUnit>(
        &self,
        mut start: u32,
        mut end: u32,
    ) -> Result<(Option<BoundaryHandle>, Option<BoundaryHandle>), EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let mut node = NodeIndex::ROOT;
        loop {
            let entry = unsafe { self.get_node_unchecked(node) };
            let Some(boundary) = entry.get_boundary() else {
                let leaf = unsafe { entry.leaf_unchecked() };
                leaf.try_byte_position(start)
                    .ok_or(EditError::InvalidSplit)?;
                leaf.try_byte_position(end).ok_or(EditError::InvalidSplit)?;
                return Ok((None, None));
            };
            let left = node.left();
            let cut = self.subtree_size::<U>(left);
            if end < cut {
                node = left;
            } else if start > cut {
                start -= cut;
                end -= cut;
                node = node.right();
            } else {
                let start_cut = if start == cut {
                    Some(boundary)
                } else {
                    self.checked_endpoint_cut::<U>(left, start)?
                };
                let end_cut = if end == cut {
                    Some(boundary)
                } else {
                    self.checked_endpoint_cut::<U>(node.right(), end - cut)?
                };
                return Ok((start_cut, end_cut));
            }
        }
    }

    /// Validate one subtree-local endpoint after the two search paths diverge.
    fn checked_endpoint_cut<U: TextUnit>(
        &self,
        root: NodeIndex,
        position: u32,
    ) -> Result<Option<BoundaryHandle>, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let (node, local) = self.query_relative::<U>(position, root);
        let entry = unsafe { self.get_node_unchecked(node) };
        let boundary = entry.get_boundary();
        if boundary.is_none() {
            let leaf = unsafe { entry.leaf_unchecked() };
            leaf.try_byte_position(local)
                .ok_or(EditError::InvalidSplit)?;
        }
        Ok(boundary)
    }

    /// Return exact and surrounding relations for a position in the selected query unit.
    pub fn query_position<U: TextUnit>(&self, position: u32) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        assert!(position <= self.size_in::<U>(), "position is out of bounds");
        self.query_position_under::<U>(position, NodeIndex::ROOT, 0, None, None)
    }

    /// Queries normalized endpoints, sharing their descent to the subtree
    /// where the two search paths diverge. Equal endpoints are queried once.
    pub fn query_span<U: TextUnit>(
        &self,
        start: u32,
        end: u32,
    ) -> (BoundaryQueryResult, BoundaryQueryResult)
    where
        S::Summary: SizeIn<U>,
    {
        let (start, end) = (start.min(end), start.max(end));
        assert!(end <= self.size_in::<U>(), "position is out of bounds");
        let mut node = NodeIndex::ROOT;
        let mut prefix = 0;
        let mut left = None;
        let mut right = None;
        loop {
            if unsafe { self.get_node_unchecked(node) }.is_leaf() {
                break;
            }
            let value = prefix + self.subtree_size::<U>(node.left());
            if end < value {
                right = Some(node);
                node = node.left();
            } else if start > value {
                left = Some(node);
                prefix = value;
                node = node.right();
            } else {
                break;
            }
        }
        let first = self.query_position_under::<U>(start, node, prefix, left, right);
        let second = if start == end {
            first
        } else {
            self.query_position_under::<U>(end, node, prefix, left, right)
        };
        (first, second)
    }

    /// Visits boundaries in [start, end), in text order, pruning subtrees
    /// outside the range. Reversed inputs are normalized; empty ranges visit none.
    pub fn visit_boundaries_in_span<U: TextUnit>(
        &self,
        start: u32,
        end: u32,
        mut visit: impl FnMut(BoundaryHandle),
    ) where
        S::Summary: SizeIn<U>,
    {
        self.visit_cut_positions::<U>(start, end, |boundary, _| visit(boundary));
    }

    /// Visit half-open cut coordinates and their handles in one traversal.
    pub(crate) fn visit_cut_positions<U: TextUnit>(
        &self,
        start: u32,
        end: u32,
        mut visit: impl FnMut(BoundaryHandle, u32),
    ) where
        S::Summary: SizeIn<U>,
    {
        let (start, end) = (start.min(end), start.max(end));
        assert!(end <= self.size_in::<U>(), "position is out of bounds");
        if start != end {
            self.visit_boundaries_under::<U>(NodeIndex::ROOT, 0, start, end, &mut visit);
        }
    }

    /// Enumerate occupied internal cuts in the half-open range, pruning by their absolute positions.
    fn visit_boundaries_under<U: TextUnit>(
        &self,
        node: NodeIndex,
        prefix: u32,
        start: u32,
        end: u32,
        visit: &mut impl FnMut(BoundaryHandle, u32),
    ) where
        S::Summary: SizeIn<U>,
    {
        let entry = unsafe { self.get_node_unchecked(node) };
        if let Some(boundary) = entry.get_boundary() {
            let position = prefix + self.subtree_size::<U>(node.left());
            if start <= position {
                self.visit_boundaries_under::<U>(node.left(), prefix, start, end, visit);
            }
            if start <= position && position < end {
                visit(boundary, position);
            }
            if position < end {
                self.visit_boundaries_under::<U>(node.right(), position, start, end, visit);
            }
        }
    }

    /// Descend from a known subtree while carrying outer predecessor and successor candidates.
    fn query_position_under<U: TextUnit>(
        &self,
        position: u32,
        mut node: NodeIndex,
        mut prefix: u32,
        mut left: Option<NodeIndex>,
        mut right: Option<NodeIndex>,
    ) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        loop {
            let entry = unsafe { self.get_node_unchecked(node) };
            if entry.is_leaf() {
                return self.query_position_with_neighbors::<U>(position, None, left, right);
            }
            let value = prefix + self.subtree_size::<U>(node.left());
            match position.cmp(&value) {
                cmp::Ordering::Less => {
                    right = Some(node);
                    node = node.left();
                }
                cmp::Ordering::Greater => {
                    left = Some(node);
                    prefix = value;
                    node = node.right();
                }
                cmp::Ordering::Equal => {
                    // If an adjoining subtree is a leaf, its outer neighbor
                    // is already known from the shared descent.
                    if unsafe { self.get_node_unchecked(node.left()) }.is_internal() {
                        left = self.adjacent_boundary::<Left>(node);
                    }
                    if unsafe { self.get_node_unchecked(node.right()) }.is_internal() {
                        right = self.adjacent_boundary::<Right>(node);
                    }
                    return self.query_position_with_neighbors::<U>(
                        position,
                        entry.get_boundary(),
                        left,
                        right,
                    );
                }
            }
        }
    }

    /// Query exact and strict surrounding boundaries at the retained boundary.
    pub fn query_boundary<U: TextUnit>(&self, boundary: BoundaryHandle) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        self.query_boundary_node::<U>(self.boundary_node(boundary))
    }

    /// Query an internal node without a handle-to-node lookup.
    fn query_boundary_node<U: TextUnit>(&self, node: NodeIndex) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        let position = self.resolve_boundary_node::<U>(node);
        self.query_position_from_node::<U>(position, node)
    }

    /// Query a displacement in U from the boundary using finger navigation where possible.
    pub fn query_boundary_at_offset<U: TextUnit>(
        &self,
        boundary: BoundaryHandle,
        offset: i32,
    ) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        self.query_boundary_node_at_offset::<U>(self.boundary_node(boundary), offset)
    }

    /// Query from a cached internal node, handling unanchored document endpoints via a root query.
    fn query_boundary_node_at_offset<U: TextUnit>(
        &self,
        origin: NodeIndex,
        offset: i32,
    ) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        if offset == 0 {
            return self.query_boundary_node::<U>(origin);
        }
        let position = self
            .resolve_boundary_node::<U>(origin)
            .checked_add_signed(offset)
            .expect("position is out of bounds");
        let size = self.size_in::<U>();
        assert!(position <= size, "position is out of bounds");
        // Finger navigation requires existing cuts at document endpoints.
        // A root query also handles endpoints that have no boundary yet.
        if position == 0 || position == size {
            return self.query_position::<U>(position);
        }
        let (node, _) = self.query_offset::<U>(origin, offset);
        self.query_position_from_node::<U>(position, node)
    }

    /// Find the leaf immediately beside a known internal cut.
    fn fringe_leaf<B: Branch>(&self, cut: NodeIndex) -> (NodeIndex, &Node<S>) {
        let mut current = cut.branch::<B>();
        loop {
            let entry = unsafe { self.get_node_unchecked(current) };
            if entry.is_leaf() {
                return (current, entry);
            }
            current = current.branch::<B::Opposite>();
        }
    }

    /// Find the preceding or following internal cut from a cut or leaf.
    fn adjacent_boundary<B: Branch>(&self, node: NodeIndex) -> Option<NodeIndex> {
        let leaf = if unsafe { self.get_node_unchecked(node) }.is_internal() {
            self.fringe_leaf::<B>(node).0
        } else {
            node
        };
        Self::adjacent_ancestor::<B>(leaf)
    }

    fn adjacent_ancestor<B: Branch>(mut node: NodeIndex) -> Option<NodeIndex> {
        while let Some(parent) = node.parent() {
            if node.is_branch::<B::Opposite>() {
                return Some(parent);
            }
            node = parent;
        }
        None
    }

    /// Build an exact-or-between relation from a located node and its topological neighbors.
    fn query_position_from_node<U: TextUnit>(
        &self,
        position: u32,
        node: NodeIndex,
    ) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        let at = unsafe { self.get_node_unchecked(node) }.get_boundary();
        self.query_position_with_neighbors::<U>(
            position,
            at,
            self.adjacent_boundary::<Left>(node),
            self.adjacent_boundary::<Right>(node),
        )
    }

    /// Resolve neighbor candidates and skip numerically coincident cuts to obtain strict neighbors.
    fn query_position_with_neighbors<U: TextUnit>(
        &self,
        position: u32,
        at: Option<BoundaryHandle>,
        mut left: Option<NodeIndex>,
        mut right: Option<NodeIndex>,
    ) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        let left = loop {
            match left {
                Some(index) => {
                    let value = self.resolve_boundary_node::<U>(index);
                    if value < position {
                        break BoundaryDistance {
                            boundary: unsafe { self.get_node_unchecked(index) }.get_boundary(),
                            distance: position - value,
                        };
                    }
                    left = self.adjacent_boundary::<Left>(index);
                }
                None => {
                    break BoundaryDistance {
                        boundary: None,
                        distance: position,
                    };
                }
            }
        };
        let right = loop {
            match right {
                Some(index) => {
                    let value = self.resolve_boundary_node::<U>(index);
                    if value > position {
                        break BoundaryDistance {
                            boundary: unsafe { self.get_node_unchecked(index) }.get_boundary(),
                            distance: value - position,
                        };
                    }
                    right = self.adjacent_boundary::<Right>(index);
                }
                None => {
                    break BoundaryDistance {
                        boundary: None,
                        distance: self.size_in::<U>() - position,
                    };
                }
            }
        };
        BoundaryQueryResult {
            position,
            at,
            left,
            right,
        }
    }

    /// Return the represented length in U.
    #[inline]
    pub fn size_in<U: TextUnit>(&self) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .size_in()
    }

    /// Zero-based row start, including the final empty row after a line break.
    pub fn resolve_line_start<U: TextUnit>(&self, row: u32) -> u32
    where
        S: LineLookup<U>,
        S::Summary: SizeIn<U> + LineSummary,
    {
        assert!(row <= self.line_breaks(), "row is out of bounds");
        if row == 0 {
            return 0;
        }
        let (leaf, local_break, prefix) = self.line_break_leaf::<U>(row - 1);
        prefix + unsafe { leaf.leaf_unchecked() }.line_start(local_break + 1)
    }

    /// Zero-based row end, excluding its line terminator.
    pub fn resolve_line_end<U: TextUnit>(&self, row: u32) -> u32
    where
        S: LineLookup<U>,
        S::Summary: SizeIn<U> + LineSummary,
    {
        let breaks = self.line_breaks();
        assert!(row <= breaks, "row is out of bounds");
        if row == breaks {
            return self.size_in::<U>();
        }
        let (leaf, local_break, prefix) = self.line_break_leaf::<U>(row);
        prefix + unsafe { leaf.leaf_unchecked() }.line_end(local_break)
    }

    /// Resolve both endpoints of a row, sharing the lookup when both breaks are in one leaf.
    pub(crate) fn resolve_line_bounds<U: TextUnit>(&self, row: u32) -> (u32, u32)
    where
        S: LineLookup<U>,
        S::Summary: SizeIn<U> + LineSummary,
    {
        let breaks = self.line_breaks();
        assert!(row <= breaks, "row is out of bounds");
        if row == breaks {
            return (self.resolve_line_start::<U>(row), self.size_in::<U>());
        }

        let (leaf, local_break, prefix) = self.line_break_leaf::<U>(row);
        let segment = unsafe { leaf.leaf_unchecked() };
        if local_break != 0 {
            let (start, end) = segment.line_bounds(local_break);
            return (prefix + start, prefix + end);
        }

        // The previous break, if present, is in a different leaf.
        (
            self.resolve_line_start::<U>(row),
            prefix + segment.line_end(local_break),
        )
    }

    /// Visit starts of consecutive rows in document order, sharing tree descent.
    pub(crate) fn visit_line_starts<U: TextUnit>(
        &self,
        rows: Range<u32>,
        mut visit: impl FnMut(u32),
    ) where
        S: LineLookup<U>,
        S::Summary: SizeIn<U> + LineSummary,
    {
        assert!(
            rows.start <= rows.end && rows.end.saturating_sub(1) <= self.line_breaks(),
            "row range is out of bounds"
        );
        if rows.is_empty() {
            return;
        }
        if rows.start == 0 {
            visit(0);
        }
        self.visit_line_starts_under::<U>(
            NodeIndex::ROOT,
            0,
            rows.start.saturating_sub(1)..rows.end - 1,
            &mut visit,
        );
    }

    fn visit_line_starts_under<U: TextUnit>(
        &self,
        node: NodeIndex,
        prefix: u32,
        breaks: Range<u32>,
        visit: &mut impl FnMut(u32),
    ) where
        S: LineLookup<U>,
        S::Summary: SizeIn<U> + LineSummary,
    {
        if breaks.is_empty() {
            return;
        }
        let entry = unsafe { self.get_node_unchecked(node) };
        if entry.is_leaf() {
            let segment = unsafe { entry.leaf_unchecked() };
            segment.visit_line_starts(breaks.start + 1..breaks.end + 1, |start| {
                visit(prefix + start)
            });
            return;
        }
        let left = &unsafe { self.get_node_unchecked(node.left()) }.local_summary;
        let left_breaks = left.line_breaks();
        self.visit_line_starts_under::<U>(
            node.left(),
            prefix,
            breaks.start..breaks.end.min(left_breaks),
            visit,
        );
        self.visit_line_starts_under::<U>(
            node.right(),
            prefix + left.size_in(),
            breaks.start.saturating_sub(left_breaks)..breaks.end.saturating_sub(left_breaks),
            visit,
        );
    }

    /// Return the number of line breaks, excluding the implicit first row.
    pub fn line_breaks(&self) -> u32
    where
        S::Summary: LineSummary,
    {
        unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .line_breaks()
    }

    // Find the leaf containing a particular line break, rather than a row
    // fragment: a logical row can cross arbitrarily many leaves without breaks.
    /// Descend by subtree LF counts to locate the leaf containing a zero-based line-break ordinal.
    fn line_break_leaf<U: TextUnit>(&self, mut ordinal: u32) -> (&Node<S>, u32, u32)
    where
        S::Summary: LineSummary + SizeIn<U>,
    {
        debug_assert!(ordinal < self.line_breaks());
        let mut index = NodeIndex::ROOT;
        let mut prefix = 0;
        loop {
            let node = unsafe { self.get_node_unchecked(index) };
            if node.is_leaf() {
                return (node, ordinal, prefix);
            }
            let left = unsafe { self.get_node_unchecked(index.left()) };
            let breaks = left.local_summary.line_breaks();
            if ordinal < breaks {
                index = index.left();
            } else {
                ordinal -= breaks;
                prefix += left.local_summary.size_in();
                index = index.right();
            }
        }
    }

    /// Read the node stored for a cut already proven live.
    ///
    /// # Safety
    /// The handle must designate an occupied boundary slot in this tree.
    #[inline]
    pub(crate) unsafe fn live_boundary_node(&self, boundary: BoundaryHandle) -> NodeIndex {
        unsafe { self.boundaries.live_slot(boundary.as_usize()) }.node
    }

    #[inline]
    fn subtree_size<U: TextUnit>(&self, index: NodeIndex) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        unsafe { self.get_node_unchecked(index) }
            .local_summary
            .size_in()
    }

    #[inline]
    fn prefix_size<U: TextUnit>(&self, mut index: NodeIndex) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        let mut size = 0;
        while let Some(contributor) = index.resolve_contributor() {
            size += self.subtree_size::<U>(contributor);
            index = contributor;
        }
        size
    }

    fn prefix_summary(&self, index: NodeIndex) -> S::Summary {
        match index.resolve_contributor() {
            None => S::Summary::ZERO,
            Some(contributor) => self
                .prefix_summary(contributor)
                .combine(&unsafe { self.get_node_unchecked(contributor) }.local_summary),
        }
    }

    /// Return the boundary's absolute position in U from the local summaries of its contributors.
    #[inline]
    pub fn resolve_boundary<U: TextUnit>(&self, boundary: BoundaryHandle) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        self.resolve_boundary_node::<U>(self.boundary_node(boundary))
    }

    /// Look up the current internal-node location of a live boundary handle.
    #[inline]
    pub(crate) fn boundary_node(&self, boundary: BoundaryHandle) -> NodeIndex {
        self.get_boundary(boundary).node
    }

    /// Resolve the cut as the prefix before its right subtree.
    #[inline]
    pub(crate) fn resolve_boundary_node<U: TextUnit>(&self, node: NodeIndex) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        self.prefix_size::<U>(node.right())
    }

    /// Compare boundary locations in in-order topology without resolving text summaries.
    #[inline]
    pub fn compare_boundaries(&self, left: BoundaryHandle, right: BoundaryHandle) -> cmp::Ordering {
        if left == right {
            return cmp::Ordering::Equal;
        }
        self.get_boundary(left)
            .node
            .cmp(&self.get_boundary(right).node)
    }

    /// Construct a tree with one owned leaf, an empty prefix, and no allocated boundaries.
    #[inline]
    pub fn with_root(segment: S) -> Self {
        let nodes = SlabArray::with_first(Some(Node::new_leaf(segment)));
        let boundaries = SlabPool::new();
        Self { nodes, boundaries }
    }

    /// Acquire one additional logical reference to a live boundary.
    #[inline]
    pub fn retain_boundary(&mut self, boundary: BoundaryHandle) {
        self.get_boundary_mut(boundary).inc_ref_count();
    }

    /// Retain a live boundary without panicking on a vacant handle or a full count.
    pub fn try_retain_boundary(&mut self, boundary: BoundaryHandle) -> Result<(), EditError> {
        let entry = self
            .boundaries
            .get_mut(boundary.as_usize())
            .ok_or(EditError::InvalidHandle)?;
        entry.ref_count = entry
            .ref_count
            .checked_add(1)
            .ok_or(EditError::ReferenceOverflow)?;
        Ok(())
    }

    pub(crate) fn boundary_ref_count(&self, boundary: BoundaryHandle) -> usize {
        usize::from(self.get_boundary(boundary).ref_count)
    }

    /// Retain a cut already proven live.
    ///
    /// # Safety
    /// The boundary slot must be occupied and the tree usable.
    #[inline]
    pub(crate) unsafe fn retain_live_boundary(&mut self, boundary: BoundaryHandle) {
        unsafe { self.boundaries.live_slot_mut(boundary.as_usize()) }.inc_ref_count();
    }

    /// Release one logical reference; final release removes the cut and merges its adjacent text.
    pub fn release_boundary(&mut self, boundary: BoundaryHandle) {
        let node = self.boundary_node(boundary);
        // SAFETY: A successful lookup established an occupied boundary slot.
        unsafe { self.release_live_boundary_at(boundary, node) };
    }

    /// Return an error for a vacant boundary. Custom segment operations can still panic.
    pub fn try_release_boundary(&mut self, boundary: BoundaryHandle) -> Result<(), EditError> {
        let entry = self
            .boundaries
            .get(boundary.as_usize())
            .ok_or(EditError::InvalidHandle)?;
        let node = entry.node;
        // The checked entry owns this node and carries a positive count.
        unsafe { self.release_live_boundary_at(boundary, node) };
        Ok(())
    }

    /// Release a boundary retained by a known live owner.
    ///
    /// # Safety
    /// The boundary slot must be occupied with a positive reference count.
    /// The tree must be usable.
    pub(crate) unsafe fn release_live_boundary(&mut self, boundary: BoundaryHandle) {
        let node = unsafe { self.live_boundary_node(boundary) };
        unsafe { self.release_live_boundary_at(boundary, node) };
    }

    /// # Safety
    /// The boundary must have a positive reference count and own this node.
    /// The tree must be usable.
    #[inline]
    unsafe fn release_live_boundary_at(&mut self, boundary: BoundaryHandle, node: NodeIndex) {
        let entry = unsafe { self.boundaries.live_slot_mut(boundary.as_usize()) };
        if entry.dec_ref_count() {
            self.destroy_node(node);
        }
    }
}

impl<S: TextSegment> Bst<S> {
    /// Repack the entire tree into a complete, left-filled shape.
    ///
    /// Boundary handles, coordinates, and leaf contents survive the rebuild.
    /// Allocated storage is retained for later cuts. Returns whether the shape changed.
    pub fn rebalance_tree(&mut self) -> bool {
        self.rebalance_subtree(NodeIndex::ROOT)
    }

    fn rebalance_subtree(&mut self, root: NodeIndex) -> bool {
        let (count, highest) = self.subtree_slots(root);
        let height = count.ilog2();
        let first_on_last_level = 1_u64 << height;
        let deepest_count = count as u64 + 1 - first_on_last_level;
        let compact_highest = (u64::from(root.get()) << height) + deepest_count - 1;
        if compact_highest == u64::from(highest) {
            return false;
        }

        // The complete shape occupies the shallowest slots and cannot need
        // an index beyond the old high-water mark of this subtree.
        debug_assert!(compact_highest < u64::from(highest));
        let mut entries = Vec::with_capacity(count);
        self.take_subtree_in_order(root, &mut entries);
        self.install_complete_subtree(root, &mut entries);
        self.refresh_ancestor_heights(root);
        true
    }

    fn subtree_slots(&self, node: NodeIndex) -> (usize, u32) {
        if unsafe { self.get_node_unchecked(node) }.is_leaf() {
            return (1, node.get());
        }
        let (left_count, left_last) = self.subtree_slots(node.left());
        let (right_count, right_last) = self.subtree_slots(node.right());
        (1 + left_count + right_count, left_last.max(right_last))
    }

    fn take_subtree_in_order(&mut self, index: NodeIndex, entries: &mut Vec<Option<Node<S>>>) {
        let node = unsafe { self.take_node_unchecked(index) };
        if node.is_leaf() {
            entries.push(Some(node));
            return;
        }
        self.take_subtree_in_order(index.left(), entries);
        entries.push(Some(node));
        self.take_subtree_in_order(index.right(), entries);
    }

    fn complete_left_len(nodes: usize) -> usize {
        let half_level = 1 << (nodes.ilog2() - 1);
        let last_level = nodes - (2 * half_level - 1);
        half_level - 1 + last_level.min(half_level)
    }

    fn install_complete_subtree(&mut self, index: NodeIndex, entries: &mut [Option<Node<S>>]) {
        if entries.len() == 1 {
            *unsafe { self.nodes.live_slot_mut(index.as_usize()) } = entries[0].take();
            return;
        }
        let left_count = Self::complete_left_len(entries.len());
        let (left, rest) = entries.split_at_mut(left_count);
        let (entry, right) = rest.split_first_mut().unwrap();
        let node = entry.take().unwrap();
        let boundary = node.get_boundary().expect("in-order cut");
        self.install_complete_subtree(index.left(), left);
        self.install_complete_subtree(index.right(), right);

        // SAFETY: Repacking moves nodes without releasing their boundary entries.
        unsafe { self.boundaries.live_slot_mut(boundary.as_usize()) }.node = index;
        *unsafe { self.nodes.live_slot_mut(index.as_usize()) } = Some(node);
        self.refresh_node(index);
    }
}

impl<S: TextSegment> Bst<S> {
    /// Remove a subdivision while preserving all text and surviving boundary identities.
    ///
    /// Merge its adjacent fringe leaves, promote a replacement cut when needed, and
    /// repair heights and summaries. The removed boundary must have no live owners.
    fn destroy_node(&mut self, idx: NodeIndex) {
        let boundary = unsafe { self.get_node_unchecked(idx) }
            .get_boundary()
            .expect("only internal nodes represent boundaries");

        let mut left = idx.left();
        while unsafe { self.get_node_unchecked(left) }.is_internal() {
            left = left.right();
        }
        let mut right = idx.right();
        while unsafe { self.get_node_unchecked(right) }.is_internal() {
            right = right.left();
        }

        // These are the two leaves adjacent to the removed boundary. Keep the
        // merged segment in the right leaf's slot, starting at the left's offset.
        let mut left_leaf = unsafe { self.take_node_unchecked(left) };
        let mut right_leaf = unsafe { self.take_node_unchecked(right) };
        let left_segment = unsafe { left_leaf.take_segment_unchecked(boundary, 1) };
        let right_segment = unsafe { right_leaf.take_segment_unchecked(boundary, 1) };
        let merged = Node::new_leaf(S::merge(left_segment, right_segment));
        *unsafe { self.nodes.live_slot_mut(right.as_usize()) } = Some(merged);

        // Refresh the ancestors of the merged leaf within the right subtree.
        let mut current = unsafe { right.parent_unchecked() };
        while current != idx {
            self.refresh_node(current);
            current = unsafe { current.parent_unchecked() };
        }

        if left == idx.left() {
            // There is no surviving boundary in the left subtree.
            self.replace_with_child::<Right>(idx);
        } else {
            // The predecessor boundary's right child was the consumed leaf.
            // Promote its left child and transfer that boundary to the hole at idx.
            let predecessor = unsafe { left.parent_unchecked() };
            let replacement = unsafe {
                self.get_node_unchecked(predecessor)
                    .get_boundary_unchecked()
            };
            // Exchange the boundaries before promotion: the predecessor survives
            // at idx, while replace_with_child releases the obsolete boundary.
            unsafe {
                self.get_node_mut_unchecked(idx)
                    .replace_boundary_unchecked(replacement)
            };
            unsafe {
                self.get_node_mut_unchecked(predecessor)
                    .replace_boundary_unchecked(boundary)
            };
            // SAFETY: Both occupied nodes owned these cuts before exchanging them.
            unsafe {
                self.boundaries.live_slot_mut(replacement.as_usize()).node = idx;
                self.boundaries.live_slot_mut(boundary.as_usize()).node = predecessor;
            }
            self.replace_with_child::<Left>(predecessor);

            let mut current = unsafe { predecessor.parent_unchecked() };
            while current != idx {
                self.refresh_node(current);
                current = unsafe { current.parent_unchecked() };
            }

            self.refresh_node(idx);
        }

        // Text is unchanged, but promotion can reduce ancestor heights.
        let mut ancestor = idx.parent();
        while let Some(current) = ancestor {
            self.refresh_node(current);
            ancestor = current.parent();
        }
    }

    /// Recompute one internal node's local summary and height from its two occupied children.
    fn refresh_node(&mut self, idx: NodeIndex) {
        let left = unsafe { self.get_node_unchecked(idx.left()) };
        let right = unsafe { self.get_node_unchecked(idx.right()) };
        let summary = left.local_summary.combine(&right.local_summary);
        let height = 1 + left.height.max(right.height);
        let node = unsafe { self.get_node_mut_unchecked(idx) };
        node.local_summary = summary;
        node.set_internal_height(height);
    }

    /// A subdivision preserves local text summaries, so only the height changes.
    fn refresh_height(&mut self, index: NodeIndex) -> bool {
        let left = unsafe { self.get_node_unchecked(index.left()) };
        let right = unsafe { self.get_node_unchecked(index.right()) };
        let height = 1 + left.height.max(right.height);
        let parent = unsafe { self.get_node_mut_unchecked(index) };
        if parent.height == height {
            return false;
        }
        parent.set_internal_height(height);
        true
    }

    /// Propagate a leaf-split height change upward, stopping when an ancestor height is unchanged.
    fn refresh_ancestor_heights(&mut self, idx: NodeIndex) {
        let mut ancestor = idx.parent();
        while let Some(current) = ancestor {
            if !self.refresh_height(current) {
                break;
            }
            ancestor = current.parent();
        }
    }
}

impl<S: TextSegment> Bst<S> {
    /// Create or retain a subdivision at an absolute position in U, returning one owned reference.
    #[inline]
    pub fn create_boundary_at_absolute_position<U: TextUnit>(&mut self, pos: u32) -> BoundaryHandle
    where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        assert!(pos <= self.size_in::<U>(), "position is out of bounds");
        self.create_boundary_at_position::<U>(pos)
    }

    /// Create or retain a cut after checking bounds, split position and capacity.
    pub fn try_create_boundary_at_absolute_position<U: TextUnit>(
        &mut self,
        pos: u32,
    ) -> Result<BoundaryHandle, EditError>
    where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        if pos > self.size_in::<U>() {
            return Err(EditError::OutOfBounds);
        }
        let (node, local) = self.query_relative::<U>(pos, NodeIndex::ROOT);
        self.try_create_boundary_at_location::<U>(node, local)
    }

    fn try_create_boundary_at_location<U: TextUnit>(
        &mut self,
        node: NodeIndex,
        local: u32,
    ) -> Result<BoundaryHandle, EditError>
    where
        S: BytePosition<U>,
    {
        let entry = unsafe { self.get_node_unchecked(node) };
        if let Some(handle) = entry.get_boundary() {
            self.try_retain_boundary(handle)?;
            return Ok(handle);
        }
        if node.get() > u32::MAX / 2 {
            return Err(EditError::NodeIndexOverflow);
        }
        let byte = unsafe { entry.leaf_unchecked() }
            .try_byte_position(local)
            .ok_or(EditError::InvalidSplit)?;
        let boundary = self.make_boundary_at_byte(node, byte);
        self.refresh_ancestor_heights(node);
        Ok(boundary)
    }

    pub(crate) fn byte_len(&self) -> u32 {
        unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .size()
    }

    /// Check a canonical split position without editing the tree.
    pub(crate) fn checked_byte_position<U: TextUnit>(&self, pos: u32) -> Result<u32, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        if pos > self.size_in::<U>() {
            return Err(EditError::OutOfBounds);
        }
        let (node, local) = self.query_relative::<U>(pos, NodeIndex::ROOT);
        let entry = unsafe { self.get_node_unchecked(node) };
        if entry.is_internal() {
            return Ok(self.prefix_bytes(node.right()));
        }
        let byte = unsafe { entry.leaf_unchecked() }
            .try_byte_position(local)
            .ok_or(EditError::InvalidSplit)?;
        Ok(self.prefix_bytes(node) + byte)
    }

    fn prefix_bytes(&self, mut node: NodeIndex) -> u32 {
        let mut bytes = 0;
        while let Some(contributor) = node.resolve_contributor() {
            bytes += unsafe { self.get_node_unchecked(contributor) }
                .local_summary
                .size();
            node = contributor;
        }
        bytes
    }

    /// Creates or retains one boundary per position, writing handles in input order.
    /// Positions must be nondecreasing and within the text, including its endpoints.
    /// Only the first `positions.len()` output slots are written.
    pub fn create_boundary_at_sorted_positions<U: TextUnit>(
        &mut self,
        positions: &[u32],
        out: OutputBuffer<'_, BoundaryHandle>,
    ) -> ()
    where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        assert!(out.len() >= positions.len(), "output buffer is too short");
        assert!(positions.is_sorted(), "positions must be nondecreasing");
        if let Some(&last) = positions.last() {
            assert!(last <= self.size_in::<U>(), "position is out of bounds");
        }
        let (out, _) = out.split_at_mut(positions.len());
        self.create_boundaries_under_at_sorted_positions::<U>(NodeIndex::ROOT, 0, positions, out);
    }

    /// Validate an entire sorted batch before writing handles or changing the tree.
    pub fn try_create_boundary_at_sorted_positions<U: TextUnit>(
        &mut self,
        positions: &[u32],
        out: OutputBuffer<'_, BoundaryHandle>,
    ) -> Result<(), EditError>
    where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        if out.len() < positions.len() {
            return Err(EditError::OutputTooShort);
        }
        if !positions.is_sorted() {
            return Err(EditError::UnsortedPositions);
        }
        if positions
            .last()
            .is_some_and(|&pos| pos > self.size_in::<U>())
        {
            return Err(EditError::OutOfBounds);
        }
        self.check_boundary_batch::<U>(NodeIndex::ROOT, 0, positions)?;
        self.create_boundary_at_sorted_positions::<U>(positions, out);
        Ok(())
    }

    fn check_boundary_batch<U: TextUnit>(
        &self,
        root: NodeIndex,
        prefix: u32,
        positions: &[u32],
    ) -> Result<(), EditError>
    where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        if positions.is_empty() {
            return Ok(());
        }
        let node = unsafe { self.get_node_unchecked(root) };
        if let Some(handle) = node.get_boundary() {
            let cut = prefix + self.subtree_size::<U>(root.left());
            let first = positions.partition_point(|&p| p < cut);
            let last = first + positions[first..].partition_point(|&p| p == cut);
            if self.boundary_ref_count(handle) + last - first > usize::from(u8::MAX) {
                return Err(EditError::ReferenceOverflow);
            }
            self.check_boundary_batch::<U>(root.left(), prefix, &positions[..first])?;
            self.check_boundary_batch::<U>(root.right(), cut, &positions[last..])
        } else {
            let text = unsafe { node.leaf_unchecked() };
            let mut cuts = 0;
            for group in positions.chunk_by(|a, b| a == b) {
                u8::try_from(group.len()).map_err(|_| EditError::ReferenceOverflow)?;
                cuts += 1;
            }
            Self::sorted_subtree_highest_slot(root, cuts)?;
            if !text.split_positions_are_valid(positions.iter().map(|&position| position - prefix))
            {
                return Err(EditError::InvalidSplit);
            }
            Ok(())
        }
    }

    /// The complete shape fills its final level from the left, even below a nonroot slot.
    fn sorted_subtree_highest_slot(root: NodeIndex, cuts: usize) -> Result<usize, EditError> {
        let nodes = 2 * cuts as u64 + 1;
        let height = nodes.ilog2();
        if root.get().ilog2() + height >= u32::BITS {
            return Err(EditError::NodeIndexOverflow);
        }
        let first = 1_u64 << height;
        let highest = (u64::from(root.get()) << height) + nodes - first;
        let highest = u32::try_from(highest).map_err(|_| EditError::NodeIndexOverflow)?;
        Ok(highest as usize)
    }

    /// Create or retain a subdivision at a signed displacement in U from the focused boundary.
    ///
    /// The returned handle owns one reference; the focus itself is unchanged.
    /// Unanchored document endpoints are created through the absolute path.
    #[inline]
    pub fn create_boundary_at_offset<U: TextUnit>(
        &mut self,
        boundary: BoundaryHandle,
        offset: i32,
    ) -> BoundaryHandle
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.create_boundary_at_node_offset::<U>(self.boundary_node(boundary), offset)
    }

    /// Create a cut relative to a live boundary, returning checked input errors.
    pub fn try_create_boundary_at_offset<U: TextUnit>(
        &mut self,
        boundary: BoundaryHandle,
        offset: i32,
    ) -> Result<BoundaryHandle, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let node = self
            .boundaries
            .get(boundary.as_usize())
            .ok_or(EditError::InvalidHandle)?
            .node;
        self.try_create_boundary_at_node_offset::<U>(node, offset)
    }

    fn try_create_boundary_at_node_offset<U: TextUnit>(
        &mut self,
        origin: NodeIndex,
        offset: i32,
    ) -> Result<BoundaryHandle, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        if offset == 0 {
            return self.try_create_boundary_at_location::<U>(origin, 0);
        }
        let position = self
            .resolve_boundary_node::<U>(origin)
            .checked_add_signed(offset)
            .ok_or(EditError::OutOfBounds)?;
        let size = self.size_in::<U>();
        if position > size {
            return Err(EditError::OutOfBounds);
        }
        if position == 0 || position == size {
            return self.try_create_boundary_at_absolute_position::<U>(position);
        }
        let (node, local) = self.query_offset::<U>(origin, offset);
        self.try_create_boundary_at_location::<U>(node, local)
    }

    /// Create or retain a cut relative to a cached internal node.
    ///
    /// Zero retains the focus; document endpoints use absolute creation. Interior
    /// targets use finger navigation and split a leaf only when no cut exists.
    fn create_boundary_at_node_offset<U: TextUnit>(
        &mut self,
        origin: NodeIndex,
        offset: i32,
    ) -> BoundaryHandle
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        if offset == 0 {
            let boundary = unsafe { self.get_node_unchecked(origin).get_boundary_unchecked() };
            // SAFETY: The occupied focus node owns this cut.
            unsafe { self.retain_live_boundary(boundary) };
            return boundary;
        }
        let position = self
            .resolve_boundary_node::<U>(origin)
            .checked_add_signed(offset)
            .expect("position is out of bounds");
        let size = self.size_in::<U>();
        assert!(position <= size, "position is out of bounds");
        if position == 0 || position == size {
            return self.create_boundary_at_absolute_position::<U>(position);
        }
        let (node, local_pos) = self.query_offset::<U>(origin, offset);
        if unsafe { self.get_node_unchecked(node) }.is_internal() {
            let boundary = unsafe { self.get_node_unchecked(node).get_boundary_unchecked() };
            // SAFETY: The located internal node owns this cut.
            unsafe { self.retain_live_boundary(boundary) };
            boundary
        } else {
            let boundary = self.make_boundary::<U>(node, local_pos);
            self.refresh_ancestor_heights(node);
            boundary
        }
    }
}

impl<S: TextSegment> Bst<S> {
    /// Partition the requests at existing cuts and directly build each affected leaf.
    fn create_boundaries_under_at_sorted_positions<U: TextUnit>(
        &mut self,
        root: NodeIndex,
        prefix: u32,
        positions: &[u32],
        out: OutputBuffer<'_, BoundaryHandle>,
    ) where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        if positions.is_empty() {
            return;
        }

        let node = unsafe { self.get_node_unchecked(root) };
        let Some(boundary) = node.get_boundary() else {
            self.build_leaf_subdivision::<U>(root, prefix, positions, out);
            return;
        };
        let position = prefix + self.subtree_size::<U>(root.left());
        if positions[positions.len() - 1] < position {
            self.create_boundaries_under_at_sorted_positions::<U>(
                root.left(),
                prefix,
                positions,
                out,
            );
        } else if positions[0] > position {
            self.create_boundaries_under_at_sorted_positions::<U>(
                root.right(),
                position,
                positions,
                out,
            );
        } else {
            let first = positions.partition_point(|&pos| pos < position);
            let last = first + positions[first..].partition_point(|&pos| pos == position);
            let count = last - first;
            if count != 0 {
                let additional = u8::try_from(count).expect("boundary reference count overflow");
                // The occupied internal node owns this cut.
                let entry = unsafe { self.boundaries.live_slot_mut(boundary.as_usize()) };
                entry.ref_count = entry
                    .ref_count
                    .checked_add(additional)
                    .expect("boundary reference count overflow");
            }
            let (left, rest) = out.split_at_mut(first);
            let (mut equal, right) = rest.split_at_mut(count);
            for slot in 0..count {
                equal.write(slot, boundary);
            }
            self.create_boundaries_under_at_sorted_positions::<U>(
                root.left(),
                prefix,
                &positions[..first],
                left,
            );
            self.create_boundaries_under_at_sorted_positions::<U>(
                root.right(),
                position,
                &positions[last..],
                right,
            );
        }
        self.refresh_height(root);
    }

    fn build_leaf_subdivision<U: TextUnit>(
        &mut self,
        root: NodeIndex,
        prefix: u32,
        positions: &[u32],
        mut out: OutputBuffer<'_, BoundaryHandle>,
    ) where
        S: BytePosition<U>,
    {
        // One distinct cut needs neither a split plan nor a leaf buffer.
        if positions[0] == positions[positions.len() - 1] {
            let count = u8::try_from(positions.len()).expect("boundary reference count overflow");
            let handle = self.make_boundary::<U>(root, positions[0] - prefix);
            // This operation just acquired the handle and hasn't released it.
            unsafe { self.boundaries.get_unchecked_mut(handle.as_usize()) }.ref_count = count;
            for slot in 0..positions.len() {
                out.write(slot, handle);
            }
            return;
        }

        let groups = positions.chunk_by(|a, b| a == b);
        let counts: Vec<u8> = groups
            .clone()
            .map(|group| u8::try_from(group.len()).expect("boundary reference count overflow"))
            .collect();
        let highest = Self::sorted_subtree_highest_slot(root, counts.len())
            .unwrap_or_else(|error| panic!("{error}"));
        let segment = unsafe { self.get_node_unchecked(root).leaf_unchecked() };
        let mut bytes = Vec::with_capacity(counts.len());
        segment
            .append_sorted_byte_positions(groups.map(|group| group[0] - prefix), &mut bytes)
            .expect("invalid text split position");

        while self.nodes.len() < highest {
            self.nodes.grow_with(|_| None);
        }
        let segment = unsafe { self.take_node_unchecked(root) }.into_leaf_segment();
        let pieces = segment.split_at_sorted_bytes(&bytes);
        assert_eq!(
            pieces.len(),
            counts.len() + 1,
            "wrong number of leaf segments"
        );
        let mut pieces = pieces.into_iter();
        let mut written = 0;
        let root_node =
            self.build_sorted_subdivision(root, &counts, &mut pieces, &mut out, &mut written);
        // The original leaf occupied this slot and taking it did not shrink the slab.
        *unsafe { self.nodes.get_mut_unchecked(root.as_usize()) } = Some(root_node);
        debug_assert_eq!(written, positions.len());
    }

    fn build_sorted_subdivision(
        &mut self,
        root: NodeIndex,
        counts: &[u8],
        pieces: &mut impl Iterator<Item = S>,
        out: &mut OutputBuffer<'_, BoundaryHandle>,
        written: &mut usize,
    ) -> Node<S> {
        if counts.is_empty() {
            return Node::new_leaf(pieces.next().expect("missing leaf segment"));
        }
        let left_cuts = (Self::complete_left_len(2 * counts.len() + 1) - 1) / 2;
        let (left, rest) = counts.split_at(left_cuts);
        let (&count, right) = rest.split_first().expect("missing cut");
        let id = self.boundaries.acquire(BoundaryEntry {
            ref_count: count,
            node: root,
        });
        let boundary = BoundaryHandle::new(u32::try_from(id).expect("boundary ID overflow"));

        let left_index = root.left();
        let right_index = root.right();
        let left = self.build_sorted_subdivision(left_index, left, pieces, out, written);
        for _ in 0..count {
            out.write(*written, boundary);
            *written += 1;
        }
        let right = self.build_sorted_subdivision(right_index, right, pieces, out, written);

        let summary = left.local_summary.combine(&right.local_summary);
        let height = 1 + left.height.max(right.height);
        // The caller grew the slab through the highest planned slot.
        *unsafe { self.nodes.get_mut_unchecked(left_index.as_usize()) } = Some(left);
        *unsafe { self.nodes.get_mut_unchecked(right_index.as_usize()) } = Some(right);
        Node::new_internal(summary, height, boundary)
    }

    /// Locate an absolute coordinate, retaining a cut or splitting its containing leaf.
    fn create_boundary_at_position<U: TextUnit>(&mut self, pos: u32) -> BoundaryHandle
    where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        let (idx, at) = self.query_relative::<U>(pos, NodeIndex::ROOT);
        if unsafe { self.get_node_unchecked(idx) }.is_internal() {
            let handle = unsafe { self.get_node_unchecked(idx).get_boundary_unchecked() };
            // SAFETY: The occupied internal node owns this cut.
            unsafe { self.boundaries.live_slot_mut(handle.as_usize()) }.inc_ref_count();
            handle
        } else {
            let boundary = self.make_boundary::<U>(idx, at);
            self.refresh_ancestor_heights(idx);
            boundary
        }
    }

    /// Convert a leaf-local coordinate in U to bytes and split the leaf into two children.
    fn make_boundary<U: TextUnit>(&mut self, idx: NodeIndex, at: u32) -> BoundaryHandle
    where
        S: BytePosition<U>,
    {
        let split_at = unsafe { self.get_node_unchecked(idx).leaf_unchecked() }.byte_position(at);
        self.make_boundary_at_byte(idx, split_at)
    }

    /// Create a document-edge cut without requiring a unit-specific capability.
    pub(crate) fn create_endpoint_boundary<B: Branch>(&mut self) -> BoundaryHandle {
        let mut position = if B::SIBLING_OFFSET == 0 {
            0
        } else {
            unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
                .local_summary
                .size()
        };
        let mut index = NodeIndex::ROOT;
        loop {
            let node = unsafe { self.get_node_unchecked(index) };
            if node.is_leaf() {
                let boundary = self.make_boundary_at_byte(index, position);
                self.refresh_ancestor_heights(index);
                return boundary;
            }
            let cut = unsafe { self.get_node_unchecked(index.left()) }
                .local_summary
                .size();
            match position.cmp(&cut) {
                cmp::Ordering::Equal => {
                    let boundary = unsafe { node.get_boundary_unchecked() };
                    // SAFETY: The occupied endpoint node owns this cut.
                    unsafe { self.retain_live_boundary(boundary) };
                    return boundary;
                }
                cmp::Ordering::Less => index = index.left(),
                cmp::Ordering::Greater => {
                    position -= cut;
                    index = index.right();
                }
            }
        }
    }

    /// Split an occupied leaf at a byte offset and allocate its internal boundary.
    ///
    /// The caller supplies a valid storage boundary and refreshes ancestor heights.
    fn make_boundary_at_byte(&mut self, idx: NodeIndex, split_at: u32) -> BoundaryHandle {
        assert!(idx.get() <= u32::MAX / 2, "node index overflow");
        while self.nodes.len() < idx.right().as_usize() {
            self.nodes.grow_with(|_| None);
        }
        {
            let id = self.boundaries.acquire(BoundaryEntry {
                ref_count: 1,
                node: idx,
            });
            let handle = BoundaryHandle::new(u32::try_from(id).expect("boundary ID overflow"));
            let node = unsafe { self.get_node_mut_unchecked(idx) };
            let segment = unsafe { node.take_segment_unchecked(handle, 1) };
            let (left_segment, right_segment) = segment.split(split_at);
            let left_node = Node::new_leaf(left_segment);
            let right_node = Node::new_leaf(right_segment);
            // SAFETY: Both child slots were allocated above, and the callbacks
            // between allocation and installation never access the slab.
            *unsafe { self.nodes.get_mut_unchecked(idx.left().as_usize()) } = Some(left_node);
            *unsafe { self.nodes.get_mut_unchecked(idx.right().as_usize()) } = Some(right_node);
            handle
        }
    }
}

impl<S: TextSegment> Bst<S> {
    /// Promote the chosen occupied child subtree into its parent's slot, removing overwritten cuts.
    #[inline]
    fn replace_with_child<B: Branch>(&mut self, idx: NodeIndex) -> () {
        self.move_upwards(idx.branch::<B>(), idx);
    }

    /// Relocate an occupied descendant subtree into an ancestor slot and update boundary locations.
    ///
    /// Overwritten destinations are discarded; source nodes are moved, not cloned.
    #[inline]
    fn move_upwards(&mut self, src: NodeIndex, dst: NodeIndex) -> () {
        if src.is_left() {
            self.move_upwrads_inner::<Left>(src, dst)
        } else {
            self.move_upwrads_inner::<Right>(src, dst)
        }
    }

    /// Move a subtree along a fixed branch, visiting the opposite branch first to avoid source/destination overlap.
    fn move_upwrads_inner<B: Branch>(&mut self, src: NodeIndex, dst: NodeIndex) -> () {
        // Recursive moves can reach slots already vacated by an earlier move.
        if let Some(dst_node) = self.take_node(dst) {
            if let Some(boundary) = dst_node.get_boundary() {
                // SAFETY: The removed destination node owned this cut.
                unsafe { self.boundaries.release_live_slot(boundary.as_usize()) };
            }
        }
        let src_node = unsafe { self.take_node_unchecked(src) };
        if src_node.is_internal() {
            let boundary = unsafe { src_node.get_boundary_unchecked() };
            // SAFETY: The source node owns a distinct cut from the released destination.
            unsafe { self.boundaries.live_slot_mut(boundary.as_usize()) }.node = dst;
            *unsafe { self.nodes.live_slot_mut(dst.as_usize()) } = Some(src_node);
            self.move_upwrads_inner::<B>(src.branch::<B::Opposite>(), dst.branch::<B::Opposite>());
            self.move_upwrads_inner::<B>(src.branch::<B>(), dst.branch::<B>())
        } else {
            *unsafe { self.nodes.live_slot_mut(dst.as_usize()) } = Some(src_node);
            self.free_subtree(dst.left());
            self.free_subtree(dst.right());
        }
    }

    /// Drop any occupied subtree at idx and release its boundary pool entries.
    ///
    /// Absent slots are ignored. The caller must ensure discarded boundaries have
    /// no surviving owners, or have been transferred before this cleanup.
    fn free_subtree(&mut self, idx: NodeIndex) -> () {
        let Some(node) = self.nodes.get_mut(idx.as_usize()).and_then(Option::take) else {
            return;
        };
        if let Some(handle) = node.get_boundary() {
            // SAFETY: The removed node owned the cut until this release.
            unsafe { self.boundaries.release_live_slot(handle.as_usize()) };
            self.free_subtree(idx.left());
            self.free_subtree(idx.right());
        }
    }
}

impl<S: TextSegment> Bst<S> {
    // Returns an internal node with offset zero for an existing boundary, or a
    // leaf with a positive local offset. Targets outside the text, or at text
    // endpoints without an existing boundary, panic until endpoints are modeled.
    /// Locate a signed displacement from an internal boundary by finger navigation.
    ///
    /// Return an internal node with local offset zero for an existing cut, or a leaf
    /// with a positive local offset. Out-of-range targets and unanchored document
    /// endpoints panic; callers handle those endpoints before entering this helper.
    fn query_offset<U: TextUnit>(&self, node: NodeIndex, offset: i32) -> (NodeIndex, u32)
    where
        S::Summary: SizeIn<U>,
    {
        let origin = unsafe { self.get_node_unchecked(node) };
        assert!(origin.is_internal(), "offset origin must be a boundary");
        // Track the target relative to the current subtree's start, rather
        // than relative to its boundary. Neighboring subtrees can be leaves.
        let mut rem_offset = i64::from(
            unsafe { self.get_node_unchecked(node.left()) }
                .local_summary
                .size_in(),
        ) + i64::from(offset);
        let mut current = node;
        loop {
            let subtree_size = i64::from(self.subtree_size::<U>(current));
            if 0 < rem_offset && rem_offset < subtree_size {
                return self.query_relative::<U>(rem_offset as u32, current);
            }
            // Endpoints can belong to an ancestor cut. Check coincident cuts
            // before climbing, even when one child has zero length.
            if unsafe { self.get_node_unchecked(current) }.is_internal()
                && rem_offset == i64::from(self.subtree_size::<U>(current.left()))
            {
                return (current, 0);
            }
            let Some(parent) = current.parent() else {
                assert!(
                    0 <= rem_offset && rem_offset <= subtree_size,
                    "offset target is out of bounds"
                );
                panic!("offset target is a text endpoint without an existing boundary");
            };
            if !current.is_left() {
                rem_offset += i64::from(self.subtree_size::<U>(parent.left()));
            }
            current = parent;
        }
    }

    /// Locate a cut or leaf carrying the target relative to the current subtree.
    fn query_relative<U: TextUnit>(
        &self,
        mut position: u32,
        mut current: NodeIndex,
    ) -> (NodeIndex, u32)
    where
        S::Summary: SizeIn<U>,
    {
        loop {
            let node = unsafe { self.get_node_unchecked(current) };
            if node.is_leaf() {
                return (current, position);
            }
            let left = current.left();
            let cut = self.subtree_size::<U>(left);
            match position.cmp(&cut) {
                cmp::Ordering::Less => current = left,
                cmp::Ordering::Greater => {
                    position -= cut;
                    current = current.right();
                }
                cmp::Ordering::Equal => return (current, 0),
            }
        }
    }
}

impl<S: TextSegment> Bst<S> {
    /// Borrow the pool entry for a live boundary owned by this tree.
    #[inline]
    fn get_boundary(&self, handle: BoundaryHandle) -> &BoundaryEntry {
        &self.boundaries[handle.as_usize()]
    }

    /// Mutably borrow the pool entry for a live boundary owned by this tree.
    #[inline]
    fn get_boundary_mut(&mut self, handle: BoundaryHandle) -> &mut BoundaryEntry {
        &mut self.boundaries[handle.as_usize()]
    }

    /// Borrow an optional node at an allocated topology index.
    #[inline]
    fn get_node(&self, idx: NodeIndex) -> Option<&Node<S>> {
        unsafe { self.nodes.live_slot(idx.as_usize()) }.as_ref()
    }

    /// Borrow an occupied node without checking slab bounds or occupancy.
    ///
    /// # Safety
    /// idx must identify an allocated, occupied slot in this tree.
    #[inline]
    unsafe fn get_node_unchecked(&self, idx: NodeIndex) -> &Node<S> {
        let node = self.get_node(idx);
        #[cfg(panic = "unwind")]
        {
            node.expect("missing BST node")
        }
        #[cfg(panic = "abort")]
        unsafe {
            node.unwrap_unchecked()
        }
    }

    /// Mutably borrow an optional node at an allocated topology index.
    #[inline]
    fn get_node_mut(&mut self, idx: NodeIndex) -> Option<&mut Node<S>> {
        unsafe { self.nodes.live_slot_mut(idx.as_usize()) }.as_mut()
    }

    /// Mutably borrow an occupied node without bounds or occupancy checks.
    ///
    /// # Safety
    /// idx must identify an allocated, occupied slot, and the returned reference must
    /// not overlap any other live reference into that node.
    #[inline]
    unsafe fn get_node_mut_unchecked(&mut self, idx: NodeIndex) -> &mut Node<S> {
        let node = self.get_node_mut(idx);
        #[cfg(panic = "unwind")]
        {
            node.expect("missing BST node")
        }
        #[cfg(panic = "abort")]
        unsafe {
            node.unwrap_unchecked()
        }
    }

    /// Remove and return a node from an allocated slot, leaving that slot empty.
    #[inline]
    fn take_node(&mut self, idx: NodeIndex) -> Option<Node<S>> {
        unsafe { self.nodes.live_slot_mut(idx.as_usize()) }.take()
    }

    /// Move a node out of an occupied slot.
    ///
    /// # Safety
    /// idx must be allocated and occupied. The caller must repair any parent/child
    /// relationships that require the now-empty slot before ordinary traversal.
    #[inline]
    unsafe fn take_node_unchecked(&mut self, idx: NodeIndex) -> Node<S> {
        let node = self.take_node(idx);
        #[cfg(panic = "unwind")]
        {
            node.expect("missing BST node")
        }
        #[cfg(panic = "abort")]
        unsafe {
            node.unwrap_unchecked()
        }
    }

    /// Check whether an index falls within allocated storage and contains a node.
    #[inline]
    fn is_occupied(&self, idx: NodeIndex) -> bool {
        unsafe { self.nodes.live_slot(idx.as_usize()) }.is_some()
    }
}

/// One occupied implicit-tree slot. Height zero selects the leaf union arm; a
/// positive height selects the boundary arm. Internal nodes must have two children.
struct Node<S: TextSegment> {
    /// Summary of all leaf content contained in this subtree.
    local_summary: S::Summary,
    /// Subtree height and union tag: zero is a leaf, positive is internal.
    height: u8,
    /// Leaf content or boundary identity, selected by height.
    data: NodeData<S>,
}

impl<S: TextSegment> Drop for Node<S> {
    /// Drop owned leaf content only when height selects the leaf union arm.
    #[inline]
    fn drop(&mut self) {
        if self.is_leaf() {
            unsafe { ManuallyDrop::drop(&mut self.data.leaf) };
        }
    }
}

impl<S: TextSegment> Node<S> {
    /// Consume a leaf and transfer its segment without running its leaf destructor twice.
    fn into_leaf_segment(mut self) -> S {
        assert!(self.is_leaf(), "only leaves contain segments");
        // This node is consumed immediately. Suppress its leaf destructor after
        // transferring the segment; its summary still drops normally.
        self.height = 1;
        unsafe { ManuallyDrop::take(&mut self.data.leaf) }
    }

    /// Construct leaf storage owning the supplied segment.
    #[inline]
    fn new_leaf(segment: S) -> Self {
        Self {
            local_summary: segment.summary(),
            height: 0,
            data: NodeData::new_leaf(segment),
        }
    }

    /// Construct internal storage for a boundary; the caller establishes both child nodes.
    #[inline]
    fn new_internal(local: S::Summary, height: u8, boundary: BoundaryHandle) -> Self {
        debug_assert_ne!(height, 0);
        Self {
            local_summary: local,
            height,
            data: NodeData::new_internal(boundary),
        }
    }

    /// Return whether height zero selects the leaf representation.
    #[inline]
    const fn is_leaf(&self) -> bool {
        self.height == 0
    }

    /// Return whether positive height selects the internal-boundary representation.
    #[inline]
    const fn is_internal(&self) -> bool {
        self.height != 0
    }

    /// Return this subtree's canonical byte length from its local summary.
    #[inline]
    fn weight(&self) -> u32 {
        self.local_summary.size()
    }

    /// Read the initialized leaf arm. In abort builds the caller proves the tag.
    #[inline]
    unsafe fn leaf_unchecked(&self) -> &S {
        #[cfg(panic = "unwind")]
        assert!(self.is_leaf(), "expected a BST leaf");
        unsafe { &*self.data.leaf }
    }

    #[inline]
    fn set_internal_height(&mut self, height: u8) {
        #[cfg(panic = "unwind")]
        assert!(
            self.is_internal() && height != 0,
            "expected an internal BST node"
        );
        self.height = height;
    }

    #[inline]
    unsafe fn replace_boundary_unchecked(&mut self, boundary: BoundaryHandle) {
        #[cfg(panic = "unwind")]
        assert!(self.is_internal(), "expected an internal BST node");
        self.data.internal = boundary;
    }

    /// Take leaf content and replace the union arm with an internal boundary.
    ///
    /// # Safety
    /// The node must currently be a leaf. new_height must be positive, and the caller
    /// must establish both children before traversing the new internal node.
    #[inline]
    unsafe fn take_segment_unchecked(&mut self, boundary: BoundaryHandle, new_height: u8) -> S {
        #[cfg(panic = "unwind")]
        assert!(self.is_leaf() && new_height != 0, "expected a BST leaf");
        self.height = new_height;
        unsafe {
            let segment = ptr::read(&*self.data.leaf);
            self.data.internal = boundary;
            segment
        }
    }

    /// Read the internal union arm without checking height.
    ///
    /// # Safety
    /// This node must be internal, so its boundary arm is initialized.
    unsafe fn get_boundary_unchecked(&self) -> BoundaryHandle {
        #[cfg(panic = "unwind")]
        assert!(self.is_internal(), "expected an internal BST node");
        unsafe { self.data.internal }
    }

    /// Return the stored boundary for an internal node, or None for a leaf.
    #[inline]
    fn get_boundary(&self) -> Option<BoundaryHandle> {
        if self.is_internal() {
            Some(unsafe { self.get_boundary_unchecked() })
        } else {
            None
        }
    }
}

/// Storage shared by the leaf segment and internal boundary representations.
///
/// Node height is the tag. Leaf destruction is explicit through ManuallyDrop.
union NodeData<S: TextSegment> {
    /// Boundary arm, valid only when the owning node has positive height.
    internal: BoundaryHandle,
    /// Owned leaf arm; the node destructor explicitly drops it when height is zero.
    leaf: ManuallyDrop<S>,
}

impl<S: TextSegment> NodeData<S> {
    /// Initialize the internal union arm with a boundary identity; the owning node supplies the height tag.
    #[inline]
    fn new_internal(boundary: BoundaryHandle) -> Self {
        Self { internal: boundary }
    }

    /// Initialize the leaf union arm with manually dropped owned segment storage.
    #[inline]
    fn new_leaf(segment: S) -> Self {
        Self {
            leaf: ManuallyDrop::new(segment),
        }
    }
}

/// Reference count and current topology location for one allocated boundary.
///
/// A zero count is transient during deferred deletion repair; normal final release
/// removes the subdivision and frees the pool entry.
#[derive(Debug)]
struct BoundaryEntry {
    /// Number of retained owners; zero is permitted only during deferred repair.
    ref_count: u8,
    /// Current internal-node slot representing this stable boundary.
    node: NodeIndex,
}

impl BoundaryEntry {
    /// Increment the number of logical owners without overflowing the count.
    #[inline]
    fn inc_ref_count(&mut self) {
        self.ref_count = self
            .ref_count
            .checked_add(1)
            .expect("boundary reference count overflow");
    }

    /// Release one logical owner and report whether the count reached zero; the old count must be positive.
    #[inline]
    fn dec_ref_count(&mut self) -> bool {
        self.ref_count = self
            .ref_count
            .checked_sub(1)
            .expect("boundary has no references");
        self.ref_count == 0
    }
}

/// A model-local identity for a retained subdivision.
///
/// Copying this value does not retain it. Each logical owner must acquire a
/// reference, and the handle becomes invalid after its final release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct BoundaryHandle(NonZeroU32);

impl BoundaryHandle {
    /// Wrap an allocated nonzero pool ID. The caller must supply a live, nonzero identity.
    #[inline]
    const fn new(n: u32) -> Self {
        Self(NonZeroU32::new(n).expect("boundary ID is zero"))
    }

    /// Return the raw stored coordinate or identity.
    #[inline]
    const fn get(self) -> u32 {
        self.0.get()
    }

    /// Convert the raw handle/index to the corresponding slab lookup index.
    #[inline]
    pub(crate) const fn as_usize(self) -> usize {
        self.get() as usize
    }
}

/// A nonzero implicit-tree location, with root 1 and children 2i and 2i + 1.
///
/// Its ordering is in-order position, not numeric allocation order. An index does
/// not prove that its slot is allocated or occupied, and is not a stable identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub(crate) struct NodeIndex(NonZeroU32);

impl Ord for NodeIndex {
    /// Compare in-order topology keys rather than the numeric breadth-first indices.
    #[inline]
    fn cmp(&self, other: &Self) -> cmp::Ordering {
        self.order_key().cmp(&other.order_key())
    }
}

impl PartialOrd for NodeIndex {
    /// Compare in-order topology keys rather than the numeric breadth-first indices.
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl NodeIndex {
    /// The root topology index, 1.
    const ROOT: Self = Self::new_const::<1>();

    /// Test whether this topology index is an ancestor of, or equal to, other, without checking occupancy.
    fn is_ancestor_of(self, other: Self) -> bool {
        let depth = self.depth();
        let other_depth = other.depth();
        depth <= other_depth && other.get() >> (other_depth - depth) == self.get()
    }

    // Compare subtree midpoints at a common bit width to obtain in-order,
    // rather than the breadth-first order of the raw indices.
    /// Encode a common-width subtree midpoint so integer comparison follows in-order topology.
    #[inline]
    pub(crate) const fn order_key(self) -> u64 {
        ((self.get() as u64) * 2 + 1) << self.get().leading_zeros()
    }

    /// Construct an index from a compile-time nonzero integer.
    #[inline]
    const fn new_const<const I: u32>() -> Self {
        const { assert!(I != 0) };
        unsafe { Self::new_unchecked(I) }
    }

    /// Construct an index without validating its raw value.
    ///
    /// # Safety
    /// idx must be nonzero. Construction does not establish allocation or occupancy.
    #[inline]
    const unsafe fn new_unchecked(idx: u32) -> Self {
        Self(unsafe { NonZeroU32::new_unchecked(idx) })
    }

    /// Construct a topology index, returning None for zero; occupancy is not checked.
    #[inline]
    fn new(idx: u32) -> Option<Self> {
        Some(Self(NonZeroU32::new(idx)?))
    }

    /// Return the raw stored coordinate or identity.
    #[inline]
    const fn get(self) -> u32 {
        self.0.get()
    }

    /// Convert the raw handle/index to the corresponding slab lookup index.
    #[inline]
    const fn as_usize(self) -> usize {
        self.get() as usize
    }

    /// Test whether this index is the distinguished root index 1.
    #[inline]
    fn is_root(self) -> bool {
        self == Self::ROOT
    }

    /// Return the parent index, or None for the root.
    #[inline]
    fn parent(self) -> Option<Self> {
        Self::new(self.get() / 2)
    }

    /// Compute the parent without checking for the root.
    ///
    /// # Safety
    /// This index must not be the root, so integer division yields a nonzero index.
    #[inline]
    const unsafe fn parent_unchecked(self) -> Self {
        #[cfg(panic = "unwind")]
        assert!(self.get() > 1, "root has no parent");
        unsafe { Self::new_unchecked(self.get() / 2) }
    }

    /// Compute the left child index; the caller must keep child indices representable in u32.
    #[inline]
    const fn left(self) -> Self {
        #[cfg(panic = "unwind")]
        assert!(self.get() <= u32::MAX / 2, "node index overflow");
        unsafe { Self::new_unchecked(self.get() * 2) }
    }

    /// Compute the right child index; the caller must keep child indices representable in u32.
    #[inline]
    const fn right(self) -> Self {
        #[cfg(panic = "unwind")]
        assert!(self.get() <= u32::MAX / 2, "node index overflow");
        unsafe { Self::new_unchecked(self.get() * 2 + 1) }
    }

    /// Test the encoded left-child parity; does not verify occupancy.
    #[inline]
    const fn is_left(self) -> bool {
        self.get() % 2 == 0
    }

    /// Test the encoded right-child parity; callers distinguish the root separately.
    #[inline]
    const fn is_right(self) -> bool {
        self.get() % 2 != 0
    }

    /// Compute the child chosen by B; the caller must keep its index representable in u32.
    #[inline]
    const fn branch<B: Branch>(self) -> Self {
        #[cfg(panic = "unwind")]
        assert!(self.get() <= u32::MAX / 2, "node index overflow");
        unsafe { Self::new_unchecked(self.get() * 2 + B::SIBLING_OFFSET) }
    }

    /// Compare this index's parity with the branch selected by B.
    #[inline]
    const fn is_branch<B: Branch>(self) -> bool {
        self.get() % 2 == B::SIBLING_OFFSET
    }

    /// Choose the left child for Before or the right child for After.
    #[inline]
    const fn branch_from_affinity(self, affinity: AnchorAffinity) -> Self {
        match affinity {
            AnchorAffinity::After => self.right(),
            AnchorAffinity::Before => self.left(),
        }
    }

    /// Compute the other child of the same parent; the caller must not pass the root.
    #[inline]
    fn sibling(self) -> Self {
        debug_assert!(
            !self.is_root(),
            "Cant call `sibling` on root. Root has no sibling."
        );
        unsafe { Self::new_unchecked(self.get() ^ 1) }
    }

    /// Return the neighboring same-depth index across the parent boundary, or None at a layer edge.
    #[inline]
    const fn cousin(self) -> Option<Self> {
        let n = self.get();
        if n == u32::MAX || n.is_power_of_two() || (n + 1).is_power_of_two() {
            None
        } else {
            Some(unsafe { self.cousin_unchecked() })
        }
    }

    /// Compute the neighboring same-depth index across the parent boundary.
    ///
    /// # Safety
    /// A same-depth cousin must exist, and the resulting arithmetic must stay nonzero
    /// and representable in u32.
    #[inline]
    const unsafe fn cousin_unchecked(self) -> Self {
        let n = self.get();
        let c = if n % 2 == 0 { n - 1 } else { n + 1 };
        unsafe { Self::new_unchecked(c) }
    }

    /// Return the first raw index at this index's depth.
    #[inline]
    const fn layer_start_raw(self) -> u32 {
        1 << self.get().ilog2()
    }

    /// Return the first index at this depth.
    #[inline]
    const fn layer_start(self) -> Self {
        unsafe { Self::new_unchecked(self.layer_start_raw()) }
    }

    /// Return the inclusive raw-index interval for this depth; its upper bound must be representable.
    #[inline]
    const fn layer_range(self) -> RangeInclusive<u32> {
        let (start, end) = self.layer_bounds_raw();
        start..=end - 1
    }

    /// Return the inclusive start and exclusive end of this depth's index layer.
    ///
    /// The caller must use a depth whose exclusive upper bound is representable.
    #[inline]
    const fn layer_bounds_raw(self) -> (u32, u32) {
        let start = self.layer_start_raw();
        let end = start * 2;
        (start, end)
    }

    /// Return index wrappers for the layer's inclusive start and exclusive end.
    #[inline]
    const fn layer_bounds(self) -> (Self, Self) {
        let (start, end) = self.layer_bounds_raw();
        unsafe { (Self::new_unchecked(start), Self::new_unchecked(end)) }
    }

    /// Return the zero-based depth and horizontal offset within that layer.
    #[inline]
    const fn depth_and_offset(self) -> (u8, u32) {
        let depth = self.depth();
        let offset = self.get() ^ (1u32 << depth);
        (depth, offset)
    }

    /// Return the number of encoded edges from the root.
    #[inline]
    const fn depth(self) -> u8 {
        self.get().ilog2() as u8
    }

    /// Apply a signed horizontal offset with wrapping integer arithmetic.
    ///
    /// # Safety
    /// The result must be nonzero and remain in the intended topology layer; debug
    /// assertions do not validate all of those requirements.
    #[inline]
    unsafe fn unchecked_offset(self, x: i32) -> Self {
        let n = self.get();
        let wrap_n = n.wrapping_add_signed(x);
        debug_assert_ne!(wrap_n, 0);
        debug_assert_eq!(wrap_n.ilog2(), wrap_n.ilog2());
        unsafe { Self::new_unchecked(wrap_n) }
    }

    /// Clamp a signed horizontal displacement to this index layer.
    ///
    /// The boolean reports whether the layer clamp left the arithmetically saturated
    /// raw candidate unchanged.
    #[inline]
    fn saturating_offset(self, x: i32) -> (Self, bool) {
        let n = self.get().saturating_add_signed(x);
        let range = self.layer_range();
        let sat_n = n.clamp(*range.start(), *range.end());
        (unsafe { Self::new_unchecked(sat_n) }, n == sat_n)
    }

    /// Apply a horizontal offset only when it remains in this layer and does not overflow.
    #[inline]
    fn checked_offset(self, x: i32) -> Option<Self> {
        let Some(n) = self.get().checked_add_signed(x) else {
            return None;
        };
        debug_assert_ne!(n, 0);
        if self.layer_range().contains(&n) {
            Some(unsafe { Self::new_unchecked(n) })
        } else {
            None
        }
    }

    /// Wrap a signed horizontal displacement within this topology layer.
    #[inline]
    const fn wrapping_offset(self, x: i32) -> Self {
        let (start, end) = self.layer_bounds_raw();
        let start = start as i64;
        let end = end as i64;
        let span = end - start;
        let n = start + (self.get() as i64 + x as i64 - start).rem_euclid(span);
        unsafe { Self::new_unchecked(n as u32) }
    }

    /// Return the left sibling of the closest right-branch ancestor, including
    /// this node if it is a right child. Its subtree immediately precedes ours.
    #[inline]
    fn resolve_contributor(self) -> Option<Self> {
        let n = self.get();
        let c = (n >> n.trailing_zeros()) - 1;
        Self::new(c)
    }
}

/// Owned leaf content that can be summarized, split, mutated, and concatenated.
///
/// Splits use byte offsets in canonical storage. Splitting and merging must preserve
/// text order and agree with summary composition; empty segments are permitted.
pub trait TextSegment: Sized {
    /// Composable metadata representing this segment's content.
    type Summary: TextSummary;
    /// The segment-specific mutation payload; its offsets and replacement data are defined by the implementation.
    type Mutation;

    /// Return the segment's current composable metadata.
    fn summary(&self) -> Self::Summary;
    /// Apply the segment-specific mutation and keep its summary consistent with its new content.
    fn mutate(&mut self, mutation: Self::Mutation);
    /// Consume a segment and split it at a valid byte boundary, preserving order and allowing empty halves.
    fn split(self, at: u32) -> (Self, Self);
    /// Consume adjacent left and right segments and concatenate them in that order.
    fn merge(left: Self, right: Self) -> Self;

    /// Split at strictly increasing byte boundaries, returning pieces in text order.
    ///
    /// Both segment endpoints are allowed and produce empty end pieces. The
    /// default uses balanced splits. Implementations can build the final
    /// pieces directly from the original storage.
    fn split_at_sorted_bytes(self, bytes: &[u32]) -> Vec<Self> {
        fn split<S: TextSegment>(segment: S, start: u32, cuts: &[u32], output: &mut Vec<S>) {
            if cuts.is_empty() {
                output.push(segment);
            } else {
                let (left, rest) = cuts.split_at(cuts.len() / 2);
                let (&cut, right) = rest.split_first().expect("missing split position");
                let (before, after) = segment.split(cut - start);
                split(before, start, left, output);
                split(after, cut, right, output);
            }
        }
        let mut output = Vec::with_capacity(bytes.len() + 1);
        split(self, 0, bytes, &mut output);
        output
    }

    /// Replace a segment-local byte range. None removes the range.
    ///
    /// The default splits and merges the segment. Implementations with mutable
    /// storage can reuse the original allocation. As with split, endpoints
    /// must be valid byte boundaries in the segment.
    fn replace_byte_range(self, range: Range<u32>, replacement: Option<Self>) -> Self {
        assert!(range.start <= range.end, "replacement bounds are reversed");
        if range.start == 0 && range.end == 0 {
            return match replacement {
                Some(replacement) => Self::merge(replacement, self),
                None => self,
            };
        }
        let (before, tail) = self.split(range.start);
        let after = if range.is_empty() {
            tail
        } else {
            tail.split(range.end - range.start).1
        };
        let before = match replacement {
            Some(replacement) => Self::merge(before, replacement),
            None => before,
        };
        Self::merge(before, after)
    }
}

/// A segment mutation capability that also reports the summary delta.
pub trait DeltaSegment: TextSegment
where
    Self::Summary: DeltaSummary,
{
    /// Apply a segment mutation and return its implementation-defined summary delta.
    fn mutate_with_delta(
        &mut self,
        mutation: Self::Mutation,
    ) -> <Self::Summary as DeltaSummary>::Delta;
}

/// Conversion from a segment-local coordinate in U to a byte split position.
///
/// The end position may be converted. Implementations reject coordinates that
/// cannot be represented as valid storage boundaries.
pub trait BytePosition<U: TextUnit>: TextSegment {
    /// Convert a segment-local coordinate in U to its canonical byte offset, accepting the end boundary.
    fn byte_position(&self, pos: u32) -> u32;

    /// Checked conversion. Override this if some in-range positions cannot be split.
    /// The default delegates to the implementation's existing conversion.
    fn try_byte_position(&self, pos: u32) -> Option<u32> {
        Some(self.byte_position(pos))
    }

    /// Append one byte offset per sorted position against the original leaf.
    /// Return None on a failed conversion. The caller may discard a partial
    /// output. Implementations can share scanning between positions.
    fn append_sorted_byte_positions(
        &self,
        positions: impl Iterator<Item = u32>,
        output: &mut Vec<u32>,
    ) -> Option<()> {
        for pos in positions {
            output.push(self.try_byte_position(pos)?);
        }
        Some(())
    }

    /// Validate nondecreasing positions in the original leaf.
    fn split_positions_are_valid(&self, mut positions: impl Iterator<Item = u32>) -> bool {
        positions.all(|pos| self.try_byte_position(pos).is_some())
    }
}

/// Segment-local line lookup in a selected coordinate unit.
///
/// Rows are zero-based; terminators are excluded from line ends. Logical lines can
/// continue across leaf boundaries, so local rows are fragments of document rows.
pub trait LineLookup<U: TextUnit>: TextSegment {
    /// Segment-local, zero-based row start in U, including the trailing empty
    /// row when the segment ends with a line break.
    fn line_start(&self, row: u32) -> u32;
    /// Segment-local row end in U, excluding its terminator. The final row ends
    /// at the segment's length; a row may continue in the next segment.
    fn line_end(&self, row: u32) -> u32;

    /// Segment-local start and end of one row in U.
    #[inline]
    fn line_bounds(&self, row: u32) -> (u32, u32) {
        (self.line_start(row), self.line_end(row))
    }

    /// Visit starts of consecutive segment-local rows in U.
    fn visit_line_starts(&self, rows: Range<u32>, mut visit: impl FnMut(u32)) {
        for row in rows {
            visit(self.line_start(row));
        }
    }
}

/// Composable metadata for ordered segment concatenation.
///
/// ZERO represents empty text. combine must be associative and preserve operand
/// order. size reports canonical byte length, used for storage and subtree weight.
pub trait TextSummary: Clone + AdditiveIdentity {
    /// Return canonical byte length.
    fn size(&self) -> u32;
    /// Compose summaries in left-to-right text order without inspecting the represented text.
    fn combine(&self, other: &Self) -> Self;

    /// Whether the complete summaries are interchangeable in prefix composition.
    ///
    /// Implementations may return false conservatively. Returning true allows
    /// the tree to skip refreshing unaffected ancestor summaries.
    fn same_summary(&self, _other: &Self) -> bool {
        false
    }
}

/// Summary metadata that can report and apply an additive change.
pub trait DeltaSummary: TextSummary {
    /// An additive summary change that can be accumulated before application.
    type Delta: AddAssign;

    /// Return this summary's additive difference from other.
    fn delta(&self, other: &Self) -> Self::Delta;
    /// Apply an additive summary change; the 1D structural implementation saturates its byte length.
    fn apply_delta(&mut self, delta: &Self::Delta);
}

/// The text length represented by a summary, measured in U.
pub trait SizeIn<U: TextUnit>: TextSummary {
    /// Return the represented length in U.
    fn size_in(&self) -> u32;
}

/// Line-break counts that compose across adjacent fragments of a logical line.
pub trait LineSummary: TextSummary {
    /// Counts line breaks, so concatenating fragments of a line adds no row.
    fn line_breaks(&self) -> u32;
}

/// A type-level choice of child direction in the implicit topology.
pub trait Branch {
    /// The opposite child direction.
    type Opposite: Branch;

    /// Child-index parity: zero for Left and one for Right.
    const SIBLING_OFFSET: u32;
}

/// The right branch, using child index 2i + 1.
pub struct Right;

impl Branch for Right {
    /// The opposite child direction.
    type Opposite = Left;

    /// Child-index parity: zero for Left and one for Right.
    const SIBLING_OFFSET: u32 = 1;
}

/// The left branch, using child index 2i.
pub struct Left;

impl Branch for Left {
    /// The opposite child direction.
    type Opposite = Right;

    /// Child-index parity: zero for Left and one for Right.
    const SIBLING_OFFSET: u32 = 0;
}

/// Implement shared cached-index queries for immutable and mutable boundary sessions.
macro_rules! session_reads {
    ($session:ident) => {
        impl<S: TextSegment> $session<'_, S> {
            /// Return the focused boundary identity directly from the cached internal node.
            #[inline]
            pub fn boundary(&self) -> BoundaryHandle {
                unsafe {
                    self.bst
                        .get_node_unchecked(self.node)
                        .get_boundary_unchecked()
                }
            }

            /// Summary of the entire subtree rooted at the focused boundary.
            #[inline]
            pub fn summary(&self) -> &S::Summary {
                &unsafe { self.bst.get_node_unchecked(self.node) }.local_summary
            }

            /// Absolute prefix before the focused subtree, rather than before
            /// its boundary. Computed on first access and cached for the session.
            /// Use resolve_boundary for the boundary position.
            #[inline]
            pub fn offset_summary(&self) -> &S::Summary {
                self.prefix
                    .get_or_init(|| self.bst.prefix_summary(self.node))
            }

            /// Return the focused subtree height; leaves have height zero.
            #[inline]
            pub fn height(&self) -> u8 {
                unsafe { self.bst.get_node_unchecked(self.node) }.height
            }

            /// Return the boundary's absolute position in U from the local summaries of its contributors.
            #[inline]
            pub fn resolve_boundary<U: TextUnit>(&self) -> u32
            where
                S::Summary: SizeIn<U>,
            {
                self.bst.resolve_boundary_node::<U>(self.node)
            }

            /// Query exact and strict surrounding boundaries at the retained boundary.
            pub fn query_boundary<U: TextUnit>(&self) -> BoundaryQueryResult
            where
                S::Summary: SizeIn<U>,
            {
                self.bst.query_boundary_node::<U>(self.node)
            }

            /// Query a displacement in U from the boundary using finger navigation where possible.
            pub fn query_boundary_at_offset<U: TextUnit>(&self, offset: i32) -> BoundaryQueryResult
            where
                S::Summary: SizeIn<U>,
            {
                self.bst
                    .query_boundary_node_at_offset::<U>(self.node, offset)
            }

            /// Only the other boundary needs a handle-to-node lookup.
            #[inline]
            pub fn compare_boundary(&self, other: BoundaryHandle) -> cmp::Ordering {
                self.node.cmp(&self.bst.boundary_node(other))
            }
        }
    };
}

session_reads!(BstSession);
session_reads!(BstSessionMut);

impl<S: TextSegment> BstSessionMut<'_, S> {
    /// Reborrow the session without permitting mutation while the view is used.
    #[inline]
    pub fn as_session(&self) -> BstSession<'_, S> {
        BstSession {
            bst: self.bst,
            node: self.node,
            prefix: OnceLock::new(),
        }
    }

    /// Insert on the selected side of the focused boundary. Left moves the
    /// boundary after the inserted segment; Right leaves it before the segment.
    pub fn insert_segment<B: Branch>(&mut self, inserted: S) {
        self.prefix.take();
        self.bst.insert_beside_cut::<B>(self.node, inserted);
    }

    /// Create or retain a boundary relative to the current position of the
    /// focus. The session continues to refer to its original boundary.
    pub fn create_boundary_at_offset<U: TextUnit>(&mut self, offset: i32) -> BoundaryHandle
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.prefix.take();
        self.bst
            .create_boundary_at_node_offset::<U>(self.node, offset)
    }

    /// Checked insertion beside the focus.
    pub fn try_insert_segment<B: Branch>(&mut self, inserted: S) -> Result<(), EditError> {
        self.prefix.take();
        self.bst.try_insert_beside_cut::<B>(self.node, inserted)
    }

    /// Checked creation relative to the focus.
    pub fn try_create_boundary_at_offset<U: TextUnit>(
        &mut self,
        offset: i32,
    ) -> Result<BoundaryHandle, EditError>
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.prefix.take();
        self.bst
            .try_create_boundary_at_node_offset::<U>(self.node, offset)
    }

    /// Acquire one additional reference, owned by the returned handle.
    pub fn retain_boundary(&mut self) -> BoundaryHandle {
        let boundary = self.boundary();
        // SAFETY: This session's occupied focus still owns the cut.
        unsafe { self.bst.retain_live_boundary(boundary) };
        boundary
    }

    /// Release one reference. This consumes the session even if other
    /// references survive, since the final release can remove its node.
    pub fn release_boundary(self) {
        let boundary = self.boundary();
        // SAFETY: This session's occupied focus still owns the cut.
        unsafe { self.bst.release_live_boundary_at(boundary, self.node) };
    }
}

#[cfg(test)]
mod tests {
    use super::{BoundaryHandle, Bst, Left, NodeIndex, Right, TextSegment, TextSummary};
    use crate::{anchor::bst::structural::StructuralSegment1D, model::unit::ByteUnit};
    use std::{
        collections::{HashMap, HashSet},
        mem::MaybeUninit,
    };
    use unyk::{mem::OutputBuffer, num::AdditiveIdentity};

    /// Check topology, all stored summaries, heights, handle locations, and references.
    fn assert_tree(
        tree: &Bst<StructuralSegment1D>,
        expected: &HashMap<BoundaryHandle, (u32, usize)>,
    ) {
        /// Independently recompute metadata from leaf content in document order.
        fn walk(
            tree: &Bst<StructuralSegment1D>,
            index: NodeIndex,
            prefix: <StructuralSegment1D as TextSegment>::Summary,
            seen: &mut HashSet<NodeIndex>,
            expected: &HashMap<BoundaryHandle, (u32, usize)>,
        ) -> (<StructuralSegment1D as TextSegment>::Summary, u8, usize) {
            assert!(seen.insert(index), "node visited twice: {index:?}");
            let node = tree.get_node(index).expect("missing child");
            assert_eq!(
                tree.prefix_summary(index),
                prefix,
                "wrong prefix at {index:?}"
            );
            if node.is_leaf() {
                let summary = unsafe { node.leaf_unchecked() }.summary();
                assert_eq!(node.local_summary, summary);
                assert_eq!(node.height, 0);
                return (summary, 0, 0);
            }
            let boundary = node.get_boundary().unwrap();
            let entry = tree.get_boundary(boundary);
            assert_eq!(entry.node, index);
            let (position, count) = expected.get(&boundary).expect("unexpected boundary");
            assert_eq!(usize::from(entry.ref_count), *count);
            let (left, lh, lc) = walk(tree, index.left(), prefix.clone(), seen, expected);
            assert_eq!(*position, prefix.size() + left.size());
            let (right, rh, rc) = walk(tree, index.right(), prefix.combine(&left), seen, expected);
            let summary = left.combine(&right);
            assert_eq!(
                node.local_summary, summary,
                "wrong local summary at {index:?}"
            );
            assert_eq!(node.height, 1 + lh.max(rh), "wrong height at {index:?}");
            (summary, node.height, lc + rc + 1)
        }
        let mut seen = HashSet::new();
        let (_, _, count) = walk(
            tree,
            NodeIndex::ROOT,
            AdditiveIdentity::ZERO,
            &mut seen,
            expected,
        );
        assert_eq!(count, expected.len());
        for raw in 1..=tree.nodes.len() {
            let index = NodeIndex::new(raw as u32).unwrap();
            if tree.get_node(index).is_some() {
                assert!(seen.contains(&index), "orphan occupied slot {index:?}");
            }
        }
    }

    /// Compare query results to sorted numeric positions, independently of topology.
    fn assert_queries(
        tree: &Bst<StructuralSegment1D>,
        expected: &HashMap<BoundaryHandle, (u32, usize)>,
    ) {
        for position in 0..=tree.size_in::<ByteUnit>() {
            let query = tree.query_position::<ByteUnit>(position);
            assert_eq!(query.position, position);
            let at = expected
                .iter()
                .find(|(_, (p, _))| *p == position)
                .map(|(&b, _)| b);
            assert_eq!(query.at, at);
            let left = expected
                .iter()
                .filter(|(_, (p, _))| *p < position)
                .max_by_key(|(_, (p, _))| *p);
            let right = expected
                .iter()
                .filter(|(_, (p, _))| *p > position)
                .min_by_key(|(_, (p, _))| *p);
            assert_eq!(query.left.boundary, left.map(|(&b, _)| b));
            assert_eq!(query.right.boundary, right.map(|(&b, _)| b));
            assert_eq!(
                query.left.distance,
                position - left.map_or(0, |(_, (p, _))| *p)
            );
            assert_eq!(
                query.right.distance,
                right.map_or(tree.size_in::<ByteUnit>(), |(_, (p, _))| *p) - position
            );
            for &boundary in expected.keys() {
                let origin = expected[&boundary].0;
                assert_eq!(
                    tree.query_boundary_at_offset::<ByteUnit>(
                        boundary,
                        position as i32 - origin as i32
                    ),
                    query
                );
            }
        }
    }

    #[test]
    fn an_invalid_public_branch_cannot_select_an_unoccupied_index() {
        use super::Branch;
        use std::panic::{AssertUnwindSafe, catch_unwind};

        struct InvalidBranch;
        impl Branch for InvalidBranch {
            type Opposite = Self;
            const SIBLING_OFFSET: u32 = 7;
        }

        let mut tree = Bst::with_root(StructuralSegment1D::new(8));
        let cut = tree.create_boundary_at_absolute_position::<ByteUnit>(4);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                tree.insert_segment_at_boundary::<InvalidBranch>(cut, StructuralSegment1D::new(1));
            }))
            .is_err()
        );
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                tree.session_mut(cut)
                    .insert_segment::<InvalidBranch>(StructuralSegment1D::new(1));
            }))
            .is_err()
        );
        assert_tree(&tree, &HashMap::from([(cut, (4, 1))]));
    }

    #[test]
    fn boundary_reference_counts_and_vacant_handles_are_checked() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        let mut tree = Bst::with_root(StructuralSegment1D::new(8));
        let boundary = tree.create_boundary_at_absolute_position::<ByteUnit>(4);
        for _ in 1..u8::MAX {
            tree.retain_boundary(boundary);
        }
        assert!(catch_unwind(AssertUnwindSafe(|| tree.retain_boundary(boundary))).is_err());
        assert_eq!(tree.resolve_boundary::<ByteUnit>(boundary), 4);
        for _ in 0..u8::MAX {
            tree.release_boundary(boundary);
        }
        assert!(catch_unwind(|| tree.resolve_boundary::<ByteUnit>(boundary)).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| tree.release_boundary(boundary))).is_err());
        assert_tree(&tree, &HashMap::new());
    }

    #[test]
    fn repacking_the_tree_keeps_its_cuts_and_reuses_existing_slots() {
        let mut tree = Bst::with_root(StructuralSegment1D::new(96));
        assert!(!tree.rebalance_tree());
        let old_root = tree.create_boundary_at_absolute_position::<ByteUnit>(50);
        let focus = tree.create_boundary_at_absolute_position::<ByteUnit>(10);
        let mut expected = HashMap::from([(old_root, (50, 1)), (focus, (10, 1))]);
        for position in 11..=22 {
            let boundary = tree.create_boundary_at_absolute_position::<ByteUnit>(position);
            expected.insert(boundary, (position, 1));
        }
        tree.retain_boundary(focus);
        expected.get_mut(&focus).unwrap().1 += 1;
        let (_, before) = tree.subtree_slots(NodeIndex::ROOT);
        let allocated = tree.nodes.len();

        assert!(tree.rebalance_tree());
        let (nodes, after) = tree.subtree_slots(NodeIndex::ROOT);
        assert_eq!(nodes, 29);
        assert_eq!((before, after), (24_575, 29));
        assert_eq!(tree.nodes.len(), allocated);
        assert_ne!(tree.boundary_node(old_root), NodeIndex::ROOT);
        assert!(!tree.rebalance_tree());
        assert_tree(&tree, &expected);
        assert_queries(&tree, &expected);

        tree.release_boundary(focus);
        tree.release_boundary(focus);
        expected.remove(&focus);
        assert_tree(&tree, &expected);
    }

    #[test]
    fn nearest_boundary_cursor_handles_reversals_ties_and_document_edges() {
        let mut tree = Bst::with_root(StructuralSegment1D::new(24));
        let focus = tree.create_boundary_at_absolute_position::<ByteUnit>(10);
        for position in [4, 7, 14, 18, 21] {
            tree.create_boundary_at_absolute_position::<ByteUnit>(position);
        }
        let mut cursor = tree.session(focus).boundary_cursor::<ByteUnit>();
        for target in [10, 12, 13, 17, 15, 6, 2, 0, 1, 24, 22, 3, 7, 9] {
            let expected = [0_u32, 4, 7, 10, 14, 18, 21, 24]
                .into_iter()
                .min_by_key(|at| (at.abs_diff(target), *at))
                .unwrap();
            assert_eq!(cursor.nearest_at_offset(target as i32 - 10), expected);
        }
    }

    /// Exercise every release ordering for several distinct five-cut tree shapes.
    #[test]
    fn subdivision_removal_preserves_full_binary_topology() {
        /// Visit every permutation without relying on random test ordering.
        fn permutations(items: &mut [usize], index: usize, visit: &mut impl FnMut(&[usize])) {
            if index == items.len() {
                visit(items);
                return;
            }
            for other in index..items.len() {
                items.swap(index, other);
                permutations(items, index + 1, visit);
                items.swap(index, other);
            }
        }
        for insertion in [[6, 2, 10, 4, 8], [2, 4, 6, 8, 10], [10, 8, 6, 4, 2]] {
            permutations(&mut [0, 1, 2, 3, 4], 0, &mut |order| {
                let mut tree = Bst::with_root(StructuralSegment1D::new(12));
                let mut expected = HashMap::new();
                let handles: Vec<_> = insertion
                    .iter()
                    .map(|&position| {
                        let handle =
                            tree.create_boundary_at_absolute_position::<ByteUnit>(position);
                        expected.insert(handle, (position, 1));
                        assert_tree(&tree, &expected);
                        handle
                    })
                    .collect();
                for &index in order {
                    let handle = handles[index];
                    tree.release_boundary(handle);
                    expected.remove(&handle);
                    assert_tree(&tree, &expected);
                    assert_queries(&tree, &expected);
                    assert_eq!(tree.size_in::<ByteUnit>(), 12);
                }
            });
        }
    }

    /// Duplicate and edge cuts retain references and relative queries agree with absolute queries.
    #[test]
    fn sorted_creation_and_relative_queries_cover_document_edges() {
        let mut tree = Bst::with_root(StructuralSegment1D::new(16));
        let positions = [0, 0, 2, 4, 4, 8, 12, 16, 16];
        let mut output = vec![MaybeUninit::uninit(); positions.len()];
        tree.create_boundary_at_sorted_positions::<ByteUnit>(
            &positions,
            OutputBuffer::new(&mut output),
        );
        let handles: Vec<_> = output
            .into_iter()
            .map(|slot| unsafe { slot.assume_init() })
            .collect();
        let mut expected = HashMap::new();
        for (&handle, &position) in handles.iter().zip(&positions) {
            let entry = expected.entry(handle).or_insert((position, 0));
            entry.1 += 1;
        }
        assert_tree(&tree, &expected);
        assert_queries(&tree, &expected);
        for handle in handles {
            tree.release_boundary(handle);
            let entry = expected.get_mut(&handle).unwrap();
            entry.1 -= 1;
            if entry.1 == 0 {
                expected.remove(&handle);
            }
            assert_tree(&tree, &expected);
            assert_queries(&tree, &expected);
        }
    }

    /// A mutable session keeps its original focus while creating cuts and inserting on either side.
    #[test]
    fn sessions_reuse_focus_and_release_explicit_references() {
        let mut tree = Bst::with_root(StructuralSegment1D::new(10));
        let focus = tree.create_boundary_at_absolute_position::<ByteUnit>(5);
        let (left, right, end);
        {
            let mut session = tree.session_mut(focus);
            assert_eq!(session.resolve_boundary::<ByteUnit>(), 5);
            left = session.create_boundary_at_offset::<ByteUnit>(-3);
            right = session.create_boundary_at_offset::<ByteUnit>(3);
            session.insert_segment::<Left>(StructuralSegment1D::new(2));
            assert_eq!(session.as_session().resolve_boundary::<ByteUnit>(), 7);
            session.insert_segment::<Right>(StructuralSegment1D::new(3));
            assert_eq!(session.boundary(), focus);
            assert_eq!(session.resolve_boundary::<ByteUnit>(), 7);
            end = session.create_boundary_at_offset::<ByteUnit>(8);
            assert_eq!(session.retain_boundary(), focus);
        }
        tree.session_mut(focus).release_boundary();
        let expected = HashMap::from([
            (focus, (7, 1)),
            (left, (2, 1)),
            (right, (13, 1)),
            (end, (15, 1)),
        ]);
        assert_tree(&tree, &expected);
        assert_queries(&tree, &expected);
        for handle in [focus, left, right, end] {
            tree.release_boundary(handle);
        }
        assert_tree(&tree, &HashMap::new());
    }

    #[test]
    fn contributor_summary_preserves_text_order_after_an_earlier_edit() {
        use crate::{
            model::unit::{CharUnit, Utf16Unit},
            rope::RopeSegment2D,
        };

        let parts = ["a🙂", "b\n", "猫c", "d\n", "é", "😀f", "g", "h"];
        let text = parts.concat();
        let positions: Vec<u32> = parts[..7]
            .iter()
            .scan(0, |offset, part| {
                *offset += part.len() as u32;
                Some(*offset)
            })
            .collect();
        let mut slots = [MaybeUninit::uninit(); 7];
        let mut tree = Bst::with_root(RopeSegment2D::from(text));
        tree.create_boundary_at_sorted_positions::<ByteUnit>(
            &positions,
            OutputBuffer::new(&mut slots),
        );
        let focus = unsafe { slots[6].assume_init() };
        assert_eq!(tree.boundary_node(focus).get(), 7);

        let check = |tree: &Bst<_>, inserted: &str| {
            let session = tree.session(focus);
            let prefix = inserted.to_owned() + &parts[..6].concat();
            let cut = prefix.clone() + parts[6];
            assert_eq!(
                session.offset_summary(),
                &RopeSegment2D::from(prefix).summary()
            );
            assert_eq!(session.resolve_boundary::<ByteUnit>(), cut.len() as u32);
            assert_eq!(
                session.resolve_boundary::<CharUnit>(),
                cut.chars().count() as u32
            );
            assert_eq!(
                session.resolve_boundary::<Utf16Unit>(),
                cut.encode_utf16().count() as u32
            );
        };
        check(&tree, "");
        tree.insert_segment_at_position::<ByteUnit>(0, RopeSegment2D::from("界\n"));
        check(&tree, "界\n");
    }

    /// Encoded ordering agrees with a direct in-order traversal of a complete topology.
    #[test]
    fn node_index_order_is_inorder_rather_than_heap_order() {
        /// Enumerate a complete topology independently of NodeIndex::cmp.
        fn inorder(raw: u32, max: u32, out: &mut Vec<NodeIndex>) {
            if raw > max {
                return;
            }
            inorder(raw * 2, max, out);
            out.push(NodeIndex::new(raw).unwrap());
            inorder(raw * 2 + 1, max, out);
        }
        let mut expected = Vec::new();
        inorder(1, 63, &mut expected);
        let mut actual: Vec<_> = (1..=63).map(|raw| NodeIndex::new(raw).unwrap()).collect();
        actual.sort();
        assert_eq!(actual, expected);
    }
}
