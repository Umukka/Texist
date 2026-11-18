//! Implicit-topology Boundary Subdivision Tree storage and navigation.
//!
//! Every occupied node has either two children or no children. Leaves own segments;
//! internal nodes own subdivision handles. A node at index i has children 2i and
//! 2i + 1. Boundary handles remain stable when nodes move: their pool entries track
//! the current index. Each node eagerly stores its subtree summary and the summary
//! of all preceding text. Removing a subdivision merges text; deleting a text range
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
};
use unyk::{
    collections::{SlabArray, SlabPool},
    marker::PhantomInvariant,
    mem::OutputBuffer,
    num::AdditiveIdentity,
};

/// A full binary subdivision tree with stable boundary handles and eager summaries.
///
/// Leaves own text segments; internal nodes represent cuts between them. Tree
/// indices encode topology and can change during promotion. Boundary identities
/// are kept separately in a reference-counted pool.
pub struct Bst<S: TextSegment> {
    /// Sparse occupied slots addressed by implicit topology indices.
    nodes: SlabArray<Option<Node<S>>>,
    /// Stable boundary identities, reference counts, and current node locations.
    boundaries: SlabPool<BoundaryEntry>,
    /// A caught panic during topology repair makes further traversal invalid.
    poisoned: bool,
}

/// A borrowed view of a boundary's cached node location. Creating or dropping
/// a session does not change the boundary's reference count.
pub struct BstSession<'s, S: TextSegment> {
    /// Immutably borrowed tree; outside mutation is excluded for this borrow.
    bst: &'s Bst<S>,
    /// Cached internal-node index of the focused live boundary.
    node: NodeIndex,
}

/// An exclusive session focused on one boundary. Session operations preserve
/// its node location; releasing the focused boundary consumes the session.
pub struct BstSessionMut<'s, S: TextSegment> {
    /// Exclusively borrowed tree; mutations are restricted to session operations.
    bst: &'s mut Bst<S>,
    /// Cached focus index, preserved by the currently exposed mutations.
    node: NodeIndex,
}

impl<S: TextSegment> Bst<S> {
    #[inline]
    pub(crate) fn assert_usable(&self) {
        assert!(!self.poisoned, "BST is unusable after a failed mutation");
    }

    /// A failed repair can leave holes or stale links. Keep the tree droppable
    /// and reject later operations after an unwinding panic.
    fn repair<R>(&mut self, repair: impl FnOnce(&mut Self) -> R) -> R {
        struct Repair<'a, S: TextSegment> {
            tree: &'a mut Bst<S>,
            completed: bool,
        }

        impl<S: TextSegment> Drop for Repair<'_, S> {
            fn drop(&mut self) {
                if !self.completed {
                    self.tree.poisoned = true;
                }
            }
        }

        let mut guard = Repair {
            tree: self,
            completed: false,
        };
        let result = repair(guard.tree);
        guard.completed = true;
        result
    }

    /// Borrow a boundary and cache its current node index without retaining a reference.
    #[inline]
    pub fn session<'s>(&'s self, boundary: BoundaryHandle) -> BstSession<'s, S> {
        BstSession {
            bst: self,
            node: self.get_boundary(boundary).node,
        }
    }

    /// Exclusively borrow a boundary and cache its node index without retaining a reference.
    #[inline]
    pub fn session_mut<'s>(&'s mut self, boundary: BoundaryHandle) -> BstSessionMut<'s, S> {
        let node = self.get_boundary(boundary).node;
        BstSessionMut { bst: self, node }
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
            self.left = self.adjacent::<Left>(node);
        }
        while let Some((node, at)) = self.right {
            if at >= position {
                break;
            }
            self.left = self.right;
            self.right = self.adjacent::<Right>(node);
        }
        let left = self.left.map_or(0, |(_, at)| at);
        let right = self.right.map_or(self.size, |(_, at)| at);
        if position - left <= right - position {
            left
        } else {
            right
        }
    }

    fn adjacent<B: Branch>(&self, node: NodeIndex) -> Option<(NodeIndex, u32)> {
        self.bst
            .adjacent_boundary::<B>(node)
            .map(|node| (node, self.bst.resolve_boundary_node::<U>(node)))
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
        cursor.right = cursor.adjacent::<Right>(self.node);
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
        loop {
            let node = unsafe { self.get_node_unchecked(index) };
            if node.is_leaf() {
                return (
                    unsafe { &*node.data.leaf },
                    position - node.offset_summary.size_in(),
                );
            }
            let cut = unsafe { self.get_node_unchecked(index.right()) }
                .offset_summary
                .size_in();
            index = if position < cut {
                index.left()
            } else {
                index.right()
            };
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
            self.visit_segments_under::<U>(NodeIndex::ROOT, start, end, &mut visit);
        }
    }

    /// Visit intersecting leaves below an occupied node and convert only partial-leaf endpoints to bytes.
    fn visit_segments_under<U: TextUnit>(
        &self,
        index: NodeIndex,
        start: u32,
        end: u32,
        visit: &mut impl FnMut(&S, Range<u32>),
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let node = unsafe { self.get_node_unchecked(index) };
        let offset = node.offset_summary.size_in();
        let size = node.local_summary.size_in();
        if size == 0 || end <= offset || offset + size <= start {
            return;
        }
        if node.is_leaf() {
            let segment = unsafe { &*node.data.leaf };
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
            let cut = unsafe { self.get_node_unchecked(index.right()) }
                .offset_summary
                .size_in();
            if start < cut {
                self.visit_segments_under::<U>(index.left(), start, end, visit);
            }
            if cut < end {
                self.visit_segments_under::<U>(index.right(), start, end, visit);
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
        self.repair(|tree| {
            if !tree.reduce_deleted_range::<U>(
                NodeIndex::ROOT,
                start,
                end,
                seam_node,
                &dirty,
                &empty,
            ) {
                *unsafe { tree.nodes.get_mut_unchecked(NodeIndex::ROOT.as_usize()) } = Some(
                    Node::new_leaf(empty(), <S::Summary as AdditiveIdentity>::ZERO),
                );
            }
            let seam_node = seam.map(|boundary| tree.boundary_node(boundary));
            tree.refresh_offsets_after_deletion::<U>(
                NodeIndex::ROOT,
                <S::Summary as AdditiveIdentity>::ZERO,
                start,
                seam_node,
            );
            debug_assert_eq!(tree.size_in::<U>(), original_size - (end - start));
        })
    }

    /// Reduce an occupied subtree using original deletion coordinates.
    ///
    /// Return whether a subtree survives. Preserve the seam cut and released-cut
    /// repair paths; trim partial leaves, discard covered subtrees, and repair parents.
    fn reduce_deleted_range<U: TextUnit>(
        &mut self,
        node: NodeIndex,
        start: u32,
        end: u32,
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
        let first = entry.offset_summary.size_in();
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
            let segment = unsafe { &*entry.data.leaf };
            let byte_start = segment.byte_position(local_start);
            let byte_end = segment.byte_position(local_end);
            let entry = unsafe { self.take_node_unchecked(node) };
            let offset = entry.offset_summary.clone();
            let (prefix, tail) = entry.into_leaf_segment().split(byte_start);
            let (_, suffix) = tail.split(byte_end - byte_start);
            *unsafe { self.nodes.get_mut_unchecked(node.as_usize()) } =
                Some(Node::new_leaf(S::merge(prefix, suffix), offset));
            return true;
        }
        let boundary = unsafe { entry.get_boundary_unchecked() };
        let cut_offset = unsafe { self.get_node_unchecked(node.right()) }
            .offset_summary
            .clone();
        let left = self.reduce_deleted_range::<U>(node.left(), start, end, seam, dirty, empty);
        let right = self.reduce_deleted_range::<U>(node.right(), start, end, seam, dirty, empty);
        // SAFETY: This node's cut survives both child reductions.
        if unsafe { self.boundaries.get_unchecked(boundary.as_usize()) }.ref_count != 0 {
            // A live endpoint cut must retain two children even if one side
            // (or the entire document) has become empty.
            for (present, child) in [(left, node.left()), (right, node.right())] {
                if !present {
                    *unsafe { self.nodes.get_mut_unchecked(child.as_usize()) } =
                        Some(Node::new_leaf(empty(), cut_offset.clone()));
                }
            }
            self.refresh_node(node);
            return true;
        }
        match (left, right) {
            (false, false) => {
                drop(unsafe { self.take_node_unchecked(node) });
                // SAFETY: The boundary belongs to the internal node just removed.
                unsafe { self.boundaries.release_unchecked(boundary.as_usize()) };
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
                unsafe { self.boundaries.get_unchecked(boundary.as_usize()) }.ref_count,
                0,
                "live boundary inside deleted subtree"
            );
            // SAFETY: The cut was just checked and has no remaining references.
            unsafe { self.boundaries.release_unchecked(boundary.as_usize()) };
            self.free_released_subtree(node.left());
            self.free_released_subtree(node.right());
        }
    }

    // Both child trees have already been reduced. Repair their seam without
    // refreshing ancestors or shifting the suffix once per removed boundary.
    /// Remove a zero-reference cut after both children have been reduced.
    ///
    /// Merge the adjacent fringe leaves and repair local topology without repeating
    /// global suffix-offset updates; the outer deletion pass updates those offsets.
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
        let offset = left_leaf.offset_summary.clone();
        let merged = S::merge(
            left_leaf.into_leaf_segment(),
            right_leaf.into_leaf_segment(),
        );
        *unsafe { self.nodes.get_mut_unchecked(right.as_usize()) } =
            Some(Node::new_leaf(merged, offset.clone()));
        let mut current = unsafe { right.parent_unchecked() };
        while current != node {
            unsafe { self.get_node_mut_unchecked(current) }.offset_summary = offset.clone();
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
            unsafe { self.get_node_mut_unchecked(node) }.data.internal = replacement;
            unsafe { self.get_node_mut_unchecked(predecessor) }
                .data
                .internal = boundary;
            // SAFETY: Both occupied nodes owned these cuts before exchanging them.
            unsafe {
                self.boundaries
                    .get_unchecked_mut(replacement.as_usize())
                    .node = node;
                self.boundaries.get_unchecked_mut(boundary.as_usize()).node = predecessor;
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

    /// Rebuild absolute prefix summaries after reduction, skipping unaffected nonempty prefix subtrees.
    fn refresh_offsets_after_deletion<U: TextUnit>(
        &mut self,
        node: NodeIndex,
        offset: S::Summary,
        start: u32,
        seam: Option<NodeIndex>,
    ) where
        S::Summary: SizeIn<U>,
    {
        let entry = unsafe { self.get_node_unchecked(node) };
        let size = entry.local_summary.size_in();
        if size != 0
            && offset.size_in() + size <= start
            && !seam.is_some_and(|index| node.is_ancestor_of(index))
        {
            // Prefix text and its absolute coordinates did not move. Local
            // coalescing has already repaired any orphan cuts on this side.
            return;
        }
        let internal = entry.is_internal();
        unsafe { self.get_node_mut_unchecked(node) }.offset_summary = offset.clone();
        if internal {
            let right_offset =
                offset.combine(&unsafe { self.get_node_unchecked(node.left()) }.local_summary);
            self.refresh_offsets_after_deletion::<U>(node.left(), offset, start, seam);
            self.refresh_offsets_after_deletion::<U>(node.right(), right_offset, start, seam);
        }
    }

    /// Inserts a segment at an absolute position. An existing boundary remains
    /// before the insertion; its right subtree receives the new segment.
    pub fn insert_segment_at_position<U: TextUnit>(&mut self, position: u32, inserted: S)
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        assert!(position <= self.size_in::<U>(), "position is out of bounds");
        self.size_in::<U>()
            .checked_add(inserted.summary().size_in())
            .expect("text size overflow");
        let (node, local) = self.query_position_under_by::<U>(position, NodeIndex::ROOT);
        let entry = unsafe { self.get_node_unchecked(node) };
        if let Some(boundary) = entry.get_boundary() {
            self.insert_segment_at_boundary::<Right>(boundary, inserted);
            return;
        }
        let at = unsafe { &*entry.data.leaf }.byte_position(local);
        self.update_leaf_segment(node, |segment| {
            let (left, right) = segment.split(at);
            S::merge(S::merge(left, inserted), right)
        });
    }

    /// Inserts on the selected side of a boundary. Left appends to its left
    /// subtree, moving the boundary after the insertion; Right prepends to its
    /// right subtree, preserving the boundary before the insertion.
    pub fn insert_segment_at_boundary<B: Branch>(&mut self, boundary: BoundaryHandle, inserted: S) {
        self.insert_beside_cut::<B>(self.boundary_node(boundary), inserted);
    }

    #[inline]
    fn insert_beside_cut<B: Branch>(&mut self, node: NodeIndex, inserted: S) {
        match B::SIBLING_OFFSET {
            0 => self.insert_segment_at_node::<Left>(node, inserted),
            1 => self.insert_segment_at_node::<Right>(node, inserted),
            _ => panic!("branch offset must be zero or one"),
        }
    }

    /// Insert into the fringe leaf on the selected side of a cached boundary node.
    ///
    /// The focused internal node stays in its slot; local and affected suffix summaries
    /// are refreshed after replacing the leaf content.
    fn insert_segment_at_node<B: Branch>(&mut self, boundary_node: NodeIndex, inserted: S) {
        self.assert_usable();
        unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .size()
            .checked_add(inserted.summary().size())
            .expect("text size overflow");
        let mut node = boundary_node.branch::<B>();
        while unsafe { self.get_node_unchecked(node) }.is_internal() {
            node = node.branch::<B::Opposite>();
        }
        self.update_leaf_segment(node, |segment| {
            if B::SIBLING_OFFSET == Left::SIBLING_OFFSET {
                S::merge(segment, inserted)
            } else {
                S::merge(inserted, segment)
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
    ) -> Option<NodeIndex>
    where
        S::Summary: SizeIn<U>,
    {
        let mut node = NodeIndex::ROOT;
        loop {
            let entry = unsafe { self.get_node_unchecked(node) };
            let Some(boundary) = entry.get_boundary() else {
                return Some(node);
            };
            let cut = self.resolve_boundary_node::<U>(node);
            if start < cut {
                if end >= cut {
                    return None;
                }
                node = node.left();
            } else {
                if start == cut && !keep_start(boundary) {
                    return None;
                }
                node = node.right();
            }
        }
    }

    /// Replace a range already known to lie inside the leaf.
    pub(crate) fn replace_in_leaf<U: TextUnit>(
        &mut self,
        leaf: NodeIndex,
        start: u32,
        end: u32,
        replacement: S,
    ) where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        let entry = unsafe { self.get_node_unchecked(leaf) };
        let prefix = entry.offset_summary.size_in();
        let segment = unsafe { &*entry.data.leaf };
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
            let (before, tail) = segment.split(first);
            let after = if first == last {
                tail
            } else {
                tail.split(last - first).1
            };
            let before = if insert {
                S::merge(before, replacement)
            } else {
                before
            };
            S::merge(before, after)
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
        if !self.collect_leaf_edits::<U>(NodeIndex::ROOT, ranges, &mut edits, keep_start) {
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
        self.repair(|tree| {
            tree.apply_leaf_edits(
                NodeIndex::ROOT,
                &edits,
                S::Summary::ZERO,
                false,
                &mut || {
                    remaining -= 1;
                    if remaining == 0 {
                        replacement.take()
                    } else {
                        replacement.as_ref().cloned()
                    }
                },
            );
        });
        Ok(())
    }

    /// Share descent for sorted ranges and convert endpoints against the original leaves.
    fn collect_leaf_edits<U: TextUnit>(
        &self,
        node: NodeIndex,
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
            let prefix = entry.offset_summary.size_in();
            let segment = unsafe { &*entry.data.leaf };
            edits.extend(ranges.iter().map(|&(start, end)| LeafEdit {
                leaf: node,
                bytes: segment.byte_position(start - prefix)..segment.byte_position(end - prefix),
            }));
            return true;
        }

        let cut = unsafe { self.get_node_unchecked(node.right()) }
            .offset_summary
            .size_in();
        let (left, right) = ranges.split_at(ranges.partition_point(|&(start, _)| start < cut));
        if left.last().is_some_and(|&(_, end)| end >= cut)
            || right.first().is_some_and(|&(start, _)| {
                start == cut && !keep_start(entry.get_boundary().unwrap())
            })
        {
            return false;
        }
        self.collect_leaf_edits::<U>(node.left(), left, edits, keep_start)
            && self.collect_leaf_edits::<U>(node.right(), right, edits, keep_start)
    }

    /// Rebuild edited summaries from left to right, visiting each affected
    /// prefix once. Subtrees entirely before the first edit stay untouched.
    fn apply_leaf_edits(
        &mut self,
        node: NodeIndex,
        edits: &[LeafEdit],
        prefix: S::Summary,
        prefix_may_change: bool,
        replacement: &mut impl FnMut() -> Option<S>,
    ) {
        if edits.is_empty() {
            if prefix_may_change {
                self.set_subtree_offset(node, prefix);
            }
            return;
        }
        if unsafe { self.get_node_unchecked(node) }.is_leaf() {
            let mut segment = unsafe { self.take_node_unchecked(node) }.into_leaf_segment();
            // Split the original segment back to front so each saved suffix
            // contains only the unchanged text immediately after its edit.
            let mut suffixes = Vec::with_capacity(edits.len().saturating_sub(1));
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
            *unsafe { self.nodes.get_mut_unchecked(node.as_usize()) } =
                Some(Node::new_leaf(segment, prefix));
            return;
        }

        let (left, right) = edits.split_at(edits.partition_point(|edit| edit.leaf < node));
        self.apply_leaf_edits(
            node.left(),
            left,
            prefix.clone(),
            prefix_may_change,
            replacement,
        );
        let left_summary = &unsafe { self.get_node_unchecked(node.left()) }.local_summary;
        let right_prefix = prefix.combine(left_summary);
        self.apply_leaf_edits(
            node.right(),
            right,
            right_prefix,
            prefix_may_change || !left.is_empty(),
            replacement,
        );
        self.refresh_node(node);
        unsafe { self.get_node_mut_unchecked(node) }.offset_summary = prefix;
    }

    /// Replace one occupied leaf and refresh ancestor local summaries, heights, and affected right-sibling prefixes.
    fn update_leaf_segment(&mut self, node: NodeIndex, update: impl FnOnce(S) -> S) {
        self.repair(|tree| {
            let mut entry = unsafe { tree.take_node_unchecked(node) };
            let offset = std::mem::replace(&mut entry.offset_summary, S::Summary::ZERO);
            let previous = std::mem::replace(&mut entry.local_summary, S::Summary::ZERO);
            let segment = update(entry.into_leaf_segment());
            let leaf = Node::new_leaf(segment, offset);
            let unchanged = previous.same_summary(&leaf.local_summary);
            *unsafe { tree.nodes.get_mut_unchecked(node.as_usize()) } = Some(leaf);
            if unchanged {
                return;
            }

            let mut current = node;
            while let Some(parent) = current.parent() {
                tree.refresh_node(parent);
                if current.is_left() {
                    // This right sibling lies entirely after the insertion. Its
                    // local summaries are unchanged, but every absolute prefix moves.
                    let prefix = unsafe { tree.get_node_unchecked(parent) }
                        .offset_summary
                        .combine(&unsafe { tree.get_node_unchecked(current) }.local_summary);
                    tree.set_subtree_offset(parent.right(), prefix);
                }
                current = parent;
            }
        })
    }

    /// Set a subtree's absolute prefix and recursively derive each child's prefix.
    fn set_subtree_offset(&mut self, node: NodeIndex, offset: S::Summary) {
        let entry = unsafe { self.get_node_mut_unchecked(node) };
        if entry.offset_summary.same_summary(&offset) {
            return;
        }
        entry.offset_summary = offset.clone();
        if entry.is_internal() {
            let right_offset =
                offset.combine(&unsafe { self.get_node_unchecked(node.left()) }.local_summary);
            self.set_subtree_offset(node.left(), offset);
            self.set_subtree_offset(node.right(), right_offset);
        }
    }

    /// Find an exact existing cut at an absolute position in U without retaining it.
    pub fn boundary_at_position<U: TextUnit>(&self, position: u32) -> Option<BoundaryHandle>
    where
        S::Summary: SizeIn<U>,
    {
        assert!(position <= self.size_in::<U>(), "position is out of bounds");
        let (node, _) = self.query_position_under_by::<U>(position, NodeIndex::ROOT);
        unsafe { self.get_node_unchecked(node) }.get_boundary()
    }

    /// Look up exact cuts at both endpoints with one common descent.
    pub(crate) fn boundaries_at_span_ends<U: TextUnit>(
        &self,
        start: u32,
        end: u32,
    ) -> (Option<BoundaryHandle>, Option<BoundaryHandle>)
    where
        S::Summary: SizeIn<U>,
    {
        let mut node = NodeIndex::ROOT;
        loop {
            let entry = unsafe { self.get_node_unchecked(node) };
            let Some(boundary) = entry.get_boundary() else {
                return (None, None);
            };
            let cut = self.resolve_boundary_node::<U>(node);
            if end < cut {
                node = node.left();
            } else if start > cut {
                node = node.right();
            } else {
                let start_cut = if start == cut {
                    Some(boundary)
                } else {
                    let (left, _) = self.query_position_under_by::<U>(start, node.left());
                    unsafe { self.get_node_unchecked(left) }.get_boundary()
                };
                let end_cut = if end == cut {
                    Some(boundary)
                } else {
                    let (right, _) = self.query_position_under_by::<U>(end, node.right());
                    unsafe { self.get_node_unchecked(right) }.get_boundary()
                };
                return (start_cut, end_cut);
            }
        }
    }

    /// Return exact and surrounding relations for a position in the selected query unit.
    pub fn query_position<U: TextUnit>(&self, position: u32) -> BoundaryQueryResult
    where
        S::Summary: SizeIn<U>,
    {
        assert!(position <= self.size_in::<U>(), "position is out of bounds");
        self.query_position_under::<U>(position, NodeIndex::ROOT, None, None)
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
        let mut left = None;
        let mut right = None;
        loop {
            if unsafe { self.get_node_unchecked(node) }.is_leaf() {
                break;
            }
            let value = self.resolve_boundary_node::<U>(node);
            if end < value {
                right = Some(node);
                node = node.left();
            } else if start > value {
                left = Some(node);
                node = node.right();
            } else {
                break;
            }
        }
        let first = self.query_position_under::<U>(start, node, left, right);
        let second = if start == end {
            first
        } else {
            self.query_position_under::<U>(end, node, left, right)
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
            self.visit_boundaries_under::<U>(NodeIndex::ROOT, start, end, &mut visit);
        }
    }

    /// Enumerate occupied internal cuts in the half-open range, pruning by their absolute positions.
    fn visit_boundaries_under<U: TextUnit>(
        &self,
        node: NodeIndex,
        start: u32,
        end: u32,
        visit: &mut impl FnMut(BoundaryHandle, u32),
    ) where
        S::Summary: SizeIn<U>,
    {
        let entry = unsafe { self.get_node_unchecked(node) };
        if let Some(boundary) = entry.get_boundary() {
            let position = self.resolve_boundary_node::<U>(node);
            if start <= position {
                self.visit_boundaries_under::<U>(node.left(), start, end, visit);
            }
            if start <= position && position < end {
                visit(boundary, position);
            }
            if position < end {
                self.visit_boundaries_under::<U>(node.right(), start, end, visit);
            }
        }
    }

    /// Descend from a known subtree while carrying outer predecessor and successor candidates.
    fn query_position_under<U: TextUnit>(
        &self,
        position: u32,
        mut node: NodeIndex,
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
            let value = self.resolve_boundary_node::<U>(node);
            match position.cmp(&value) {
                cmp::Ordering::Less => {
                    right = Some(node);
                    node = node.left();
                }
                cmp::Ordering::Greater => {
                    left = Some(node);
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

    // Find the preceding/following internal node in in-order topology, starting
    // from either an internal boundary or a leaf. No root search is needed.
    /// Find the preceding or following internal cut in in-order topology, climbing ancestors as needed.
    fn adjacent_boundary<B: Branch>(&self, node: NodeIndex) -> Option<NodeIndex> {
        if unsafe { self.get_node_unchecked(node) }.is_internal() {
            let mut current = node.branch::<B>();
            let mut candidate = None;
            while unsafe { self.get_node_unchecked(current) }.is_internal() {
                candidate = Some(current);
                current = current.branch::<B::Opposite>();
            }
            if candidate.is_some() {
                return candidate;
            }
        }
        let mut current = node;
        while let Some(parent) = current.parent() {
            if current.is_branch::<B::Opposite>() {
                return Some(parent);
            }
            current = parent;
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
        self.assert_usable();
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
        let (leaf, local_break) = self.line_break_leaf(row - 1);
        leaf.offset_summary.size_in() + unsafe { &*leaf.data.leaf }.line_start(local_break + 1)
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
        let (leaf, local_break) = self.line_break_leaf(row);
        leaf.offset_summary.size_in() + unsafe { &*leaf.data.leaf }.line_end(local_break)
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

        let (leaf, local_break) = self.line_break_leaf(row);
        let segment = unsafe { &*leaf.data.leaf };
        let prefix = leaf.offset_summary.size_in();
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
            rows.start.saturating_sub(1)..rows.end - 1,
            &mut visit,
        );
    }

    fn visit_line_starts_under<U: TextUnit>(
        &self,
        node: NodeIndex,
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
            let prefix = entry.offset_summary.size_in();
            let segment = unsafe { &*entry.data.leaf };
            segment.visit_line_starts(breaks.start + 1..breaks.end + 1, |start| {
                visit(prefix + start)
            });
            return;
        }
        let left_breaks = unsafe { self.get_node_unchecked(node.left()) }
            .local_summary
            .line_breaks();
        self.visit_line_starts_under::<U>(
            node.left(),
            breaks.start..breaks.end.min(left_breaks),
            visit,
        );
        self.visit_line_starts_under::<U>(
            node.right(),
            breaks.start.saturating_sub(left_breaks)..breaks.end.saturating_sub(left_breaks),
            visit,
        );
    }

    /// Return the number of line breaks, excluding the implicit first row.
    pub fn line_breaks(&self) -> u32
    where
        S::Summary: LineSummary,
    {
        self.assert_usable();
        unsafe { self.get_node_unchecked(NodeIndex::ROOT) }
            .local_summary
            .line_breaks()
    }

    // Find the leaf containing a particular line break, rather than a row
    // fragment: a logical row can cross arbitrarily many leaves without breaks.
    /// Descend by subtree LF counts to locate the leaf containing a zero-based line-break ordinal.
    fn line_break_leaf(&self, mut ordinal: u32) -> (&Node<S>, u32)
    where
        S::Summary: LineSummary,
    {
        debug_assert!(ordinal < self.line_breaks());
        let mut index = NodeIndex::ROOT;
        loop {
            let node = unsafe { self.get_node_unchecked(index) };
            if node.is_leaf() {
                return (node, ordinal);
            }
            let left = unsafe { self.get_node_unchecked(index.left()) };
            let breaks = left.local_summary.line_breaks();
            if ordinal < breaks {
                index = index.left();
            } else {
                ordinal -= breaks;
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
        unsafe { self.boundaries.get_unchecked(boundary.as_usize()) }.node
    }

    /// Return the boundary's absolute position in U from its eager prefix summary.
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

    /// Resolve a cached internal node through its right child's absolute prefix in U.
    #[inline]
    pub(crate) fn resolve_boundary_node<U: TextUnit>(&self, node: NodeIndex) -> u32
    where
        S::Summary: SizeIn<U>,
    {
        unsafe { self.get_node_unchecked(node.right()) }
            .offset_summary
            .size_in()
    }

    /// Compare boundary locations in in-order topology without resolving text summaries.
    #[inline]
    pub fn compare_boundaries(&self, left: BoundaryHandle, right: BoundaryHandle) -> cmp::Ordering {
        self.assert_usable();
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
        let nodes = SlabArray::with_first(Some(Node::new_leaf(
            segment,
            <S::Summary as AdditiveIdentity>::ZERO,
        )));
        let boundaries = SlabPool::new();
        Self {
            nodes,
            boundaries,
            poisoned: false,
        }
    }

    /// Acquire one additional logical reference to a live boundary.
    #[inline]
    pub fn retain_boundary(&mut self, boundary: BoundaryHandle) {
        self.get_boundary_mut(boundary).inc_ref_count();
    }

    /// Retain a cut already proven live.
    ///
    /// # Safety
    /// The boundary slot must be occupied and the tree usable.
    #[inline]
    pub(crate) unsafe fn retain_live_boundary(&mut self, boundary: BoundaryHandle) {
        unsafe { self.boundaries.get_unchecked_mut(boundary.as_usize()) }.inc_ref_count();
    }

    /// Release one logical reference; final release removes the cut and merges its adjacent text.
    pub fn release_boundary(&mut self, boundary: BoundaryHandle) {
        let node = self.boundary_node(boundary);
        // SAFETY: A successful lookup established an occupied boundary slot.
        unsafe { self.release_live_boundary_at(boundary, node) };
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
        let entry = unsafe { self.boundaries.get_unchecked_mut(boundary.as_usize()) };
        if entry.dec_ref_count() {
            self.repair(|tree| tree.destroy_node(node));
        }
    }
}

impl<S: TextSegment> Bst<S> {
    /// Repack the entire tree into a complete, left-filled shape.
    ///
    /// Boundary handles, coordinates, and leaf contents survive the rebuild.
    /// Allocated storage is retained for later cuts. Returns whether the shape changed.
    pub fn rebalance_tree(&mut self) -> bool {
        self.assert_usable();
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
        self.repair(|tree| {
            tree.take_subtree_in_order(root, &mut entries);
            tree.install_complete_subtree(root, &mut entries);
            tree.refresh_ancestor_heights(root);
            true
        })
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

    fn install_complete_subtree(&mut self, index: NodeIndex, entries: &mut [Option<Node<S>>]) {
        if entries.len() == 1 {
            *unsafe { self.nodes.get_mut_unchecked(index.as_usize()) } = entries[0].take();
            return;
        }
        let half_level = 1 << (entries.len().ilog2() - 1);
        let last_level = entries.len() + 1 - 2 * half_level;
        let left_count = half_level - 1 + last_level.min(half_level);
        let (left, rest) = entries.split_at_mut(left_count);
        let (entry, right) = rest.split_first_mut().unwrap();
        let node = entry.take().unwrap();
        let boundary = node.get_boundary().expect("in-order cut");
        self.install_complete_subtree(index.left(), left);
        self.install_complete_subtree(index.right(), right);

        let prefix = unsafe { self.get_node_unchecked(index.left()) }
            .offset_summary
            .clone();
        // SAFETY: Repacking moves nodes without releasing their boundary entries.
        unsafe { self.boundaries.get_unchecked_mut(boundary.as_usize()) }.node = index;
        *unsafe { self.nodes.get_mut_unchecked(index.as_usize()) } = Some(node);
        self.refresh_node(index);
        unsafe { self.get_node_mut_unchecked(index) }.offset_summary = prefix;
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
        let offset = left_leaf.offset_summary.clone();
        let left_segment = unsafe { left_leaf.take_segment_unchecked(boundary, 1) };
        let right_segment = unsafe { right_leaf.take_segment_unchecked(boundary, 1) };
        let merged = Node::new_leaf(S::merge(left_segment, right_segment), offset.clone());
        *unsafe { self.nodes.get_mut_unchecked(right.as_usize()) } = Some(merged);

        // Only this leftmost path in the right subtree acquires an earlier
        // offset. All other surviving segments still start at the same position.
        let mut current = unsafe { right.parent_unchecked() };
        while current != idx {
            unsafe { self.get_node_mut_unchecked(current) }.offset_summary = offset.clone();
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
            unsafe { self.get_node_mut_unchecked(idx) }.data.internal = replacement;
            unsafe { self.get_node_mut_unchecked(predecessor) }
                .data
                .internal = boundary;
            // SAFETY: Both occupied nodes owned these cuts before exchanging them.
            unsafe {
                self.boundaries
                    .get_unchecked_mut(replacement.as_usize())
                    .node = idx;
                self.boundaries.get_unchecked_mut(boundary.as_usize()).node = predecessor;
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
        node.height = height;
    }

    /// Propagate a leaf-split height change upward, stopping when an ancestor height is unchanged.
    fn refresh_ancestor_heights(&mut self, idx: NodeIndex) {
        let mut ancestor = idx.parent();
        while let Some(current) = ancestor {
            let left_height = unsafe { self.get_node_unchecked(current.left()) }.height;
            let right_height = unsafe { self.get_node_unchecked(current.right()) }.height;
            let height = 1 + left_height.max(right_height);
            let node = unsafe { self.get_node_mut_unchecked(current) };
            if node.height == height {
                break;
            }
            node.height = height;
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
        self.create_boundary_under_at_local_position::<U>(pos, NodeIndex::ROOT)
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
        self.assert_usable();
        assert!(out.len() >= positions.len(), "output buffer is too short");
        assert!(positions.is_sorted(), "positions must be nondecreasing");
        if let Some(&last) = positions.last() {
            assert!(last <= self.size_in::<U>(), "position is out of bounds");
        }
        let (out, _) = out.split_at_mut(positions.len());
        if !positions.is_empty() {
            self.repair(|tree| {
                tree.create_boundaries_under_at_sorted_positions::<U>(
                    NodeIndex::ROOT,
                    positions,
                    out,
                );
            });
        }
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
        self.assert_usable();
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
    /// Partition a sorted batch at existing cuts and split leaves around median requests.
    ///
    /// Duplicate positions retain the same boundary once per occurrence. The output
    /// region has one slot per input coordinate; node summaries are repaired on return.
    fn create_boundaries_under_at_sorted_positions<U: TextUnit>(
        &mut self,
        root: NodeIndex,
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
        let (position, boundary, created) = if node.is_leaf() {
            // Split around the middle request, rather than building a chain
            // by inserting the cuts in ascending order.
            let position = positions[positions.len() / 2];
            let local = position - node.offset_summary.size_in();
            let boundary = self.make_boundary::<U>(root, local);
            (position, boundary, true)
        } else {
            let position = unsafe { self.get_node_unchecked(root.right()) }
                .offset_summary
                .size_in();
            // An entire batch on one side shares this descent, with no search
            // needed to partition its input or output.
            if positions[positions.len() - 1] < position {
                self.create_boundaries_under_at_sorted_positions::<U>(root.left(), positions, out);
                self.refresh_node(root);
                return;
            }
            if positions[0] > position {
                self.create_boundaries_under_at_sorted_positions::<U>(root.right(), positions, out);
                self.refresh_node(root);
                return;
            }
            (position, unsafe { node.get_boundary_unchecked() }, false)
        };

        let left_end = positions.partition_point(|&pos| pos < position);
        let right_start = left_end + positions[left_end..].partition_point(|&pos| pos == position);
        let count = right_start - left_end;
        if count != 0 {
            // A new boundary already owns one reference. Existing boundaries
            // acquire one reference for every occurrence in this batch.
            let additional = count - usize::from(created);
            let additional = u8::try_from(additional).expect("boundary reference count overflow");
            // SAFETY: The cut was acquired above or read from an occupied node.
            let entry = unsafe { self.boundaries.get_unchecked_mut(boundary.as_usize()) };
            entry.ref_count = entry
                .ref_count
                .checked_add(additional)
                .expect("boundary reference count overflow");
        }

        let (left_out, rest) = out.split_at_mut(left_end);
        let (mut equal_out, right_out) = rest.split_at_mut(count);
        for i in 0..count {
            equal_out.write(i, boundary);
        }
        self.create_boundaries_under_at_sorted_positions::<U>(
            root.left(),
            &positions[..left_end],
            left_out,
        );
        self.create_boundaries_under_at_sorted_positions::<U>(
            root.right(),
            &positions[right_start..],
            right_out,
        );
        self.refresh_node(root);
    }

    /// Locate an absolute coordinate under root, retaining a cut or splitting its containing leaf.
    fn create_boundary_under_at_local_position<U: TextUnit>(
        &mut self,
        pos: u32,
        root: NodeIndex,
    ) -> BoundaryHandle
    where
        S::Summary: SizeIn<U>,
        S: BytePosition<U>,
    {
        let (idx, at) = self.query_position_under_by::<U>(pos, root);
        if unsafe { self.get_node_unchecked(idx) }.is_internal() {
            let handle = unsafe { self.get_node_unchecked(idx).get_boundary_unchecked() };
            // SAFETY: The occupied internal node owns this cut.
            unsafe { self.boundaries.get_unchecked_mut(handle.as_usize()) }.inc_ref_count();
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
        let split_at = unsafe { &*self.get_node_unchecked(idx).data.leaf }.byte_position(at);
        self.make_boundary_at_byte(idx, split_at)
    }

    /// Create a document-edge cut without requiring a unit-specific capability.
    pub(crate) fn create_endpoint_boundary<B: Branch>(&mut self) -> BoundaryHandle {
        self.assert_usable();
        let position = if B::SIBLING_OFFSET == 0 {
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
                let offset = position - node.offset_summary.size();
                let boundary = self.make_boundary_at_byte(index, offset);
                self.refresh_ancestor_heights(index);
                return boundary;
            }
            let cut = unsafe { self.get_node_unchecked(index.right()) }
                .offset_summary
                .size();
            match position.cmp(&cut) {
                cmp::Ordering::Equal => {
                    let boundary = unsafe { node.get_boundary_unchecked() };
                    // SAFETY: The occupied endpoint node owns this cut.
                    unsafe { self.retain_live_boundary(boundary) };
                    return boundary;
                }
                cmp::Ordering::Less => index = index.left(),
                cmp::Ordering::Greater => index = index.right(),
            }
        }
    }

    /// Split an occupied leaf at a byte offset and allocate its internal boundary.
    ///
    /// The caller supplies a valid storage boundary. Both children receive eager
    /// absolute prefixes; ancestor heights are refreshed by the caller.
    fn make_boundary_at_byte(&mut self, idx: NodeIndex, split_at: u32) -> BoundaryHandle {
        assert!(idx.get() <= u32::MAX / 2, "node index overflow");
        while self.nodes.len() < idx.right().as_usize() {
            self.nodes.grow_with(|_| None);
        }
        self.repair(|tree| {
            let id = tree.boundaries.acquire(BoundaryEntry {
                ref_count: 1,
                node: idx,
            });
            let handle = BoundaryHandle::new(u32::try_from(id).expect("boundary ID overflow"));
            let node = unsafe { tree.get_node_mut_unchecked(idx) };
            let segment = unsafe { node.take_segment_unchecked(handle, 1) };
            let (left_segment, right_segment) = segment.split(split_at);
            let left_node = Node::new_leaf(left_segment, node.offset_summary.clone());
            let right_node = Node::new_leaf(
                right_segment,
                node.offset_summary.combine(&left_node.local_summary),
            );
            *unsafe { tree.nodes.get_mut_unchecked(idx.left().as_usize()) } = Some(left_node);
            *unsafe { tree.nodes.get_mut_unchecked(idx.right().as_usize()) } = Some(right_node);
            handle
        })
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
                unsafe { self.boundaries.release_unchecked(boundary.as_usize()) };
            }
        }
        let src_node = unsafe { self.take_node_unchecked(src) };
        if src_node.is_internal() {
            let boundary = unsafe { src_node.get_boundary_unchecked() };
            // SAFETY: The source node owns a distinct cut from the released destination.
            unsafe { self.boundaries.get_unchecked_mut(boundary.as_usize()) }.node = dst;
            *unsafe { self.nodes.get_mut_unchecked(dst.as_usize()) } = Some(src_node);
            self.move_upwrads_inner::<B>(src.branch::<B::Opposite>(), dst.branch::<B::Opposite>());
            self.move_upwrads_inner::<B>(src.branch::<B>(), dst.branch::<B>())
        } else {
            *unsafe { self.nodes.get_mut_unchecked(dst.as_usize()) } = Some(src_node);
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
            unsafe { self.boundaries.release_unchecked(handle.as_usize()) };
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
            let current_node = unsafe { self.get_node_unchecked(current) };
            let start = i64::from(current_node.offset_summary.size_in());
            let subtree_size = i64::from(current_node.local_summary.size_in());

            if current_node.is_internal() {
                let boundary_pos = i64::from(
                    unsafe { self.get_node_unchecked(current.left()) }
                        .local_summary
                        .size_in(),
                );
                if rem_offset == boundary_pos {
                    return (current, 0);
                }
            }

            if 0 < rem_offset && rem_offset < subtree_size {
                // Descent compares absolute offset summaries, so convert back
                // to an absolute position before entering this subtree.
                return self.query_position_under_by::<U>((start + rem_offset) as u32, current);
            }

            if (rem_offset == 0 || rem_offset == subtree_size) && !current.is_root() {
                // A subtree endpoint can belong to an ancestor boundary. Climb
                // to find it rather than returning a leaf with local offset zero.
                current = unsafe { current.parent_unchecked() };
                rem_offset += start
                    - i64::from(
                        unsafe { self.get_node_unchecked(current) }
                            .offset_summary
                            .size_in(),
                    );
                continue;
            }

            if current.is_root() || (rem_offset < 0) == current.is_left() {
                if let Some(c) = current.cousin() {
                    current = c;
                    // In an uneven tree, the adjacent slot can lie below a
                    // leaf. Its first occupied ancestor covers that interval.
                    while !self.is_occupied(current) {
                        current = unsafe { current.parent_unchecked() };
                    }
                } else {
                    if rem_offset < 0 || rem_offset > subtree_size {
                        panic!("offset target is out of bounds");
                    }
                    panic!("offset target is a text endpoint without an existing boundary");
                }
            } else {
                current = unsafe { current.parent_unchecked() };
            }

            rem_offset += start
                - i64::from(
                    unsafe { self.get_node_unchecked(current) }
                        .offset_summary
                        .size_in(),
                );
        }
    }

    /// Locate an absolute coordinate under root, returning a cut with offset zero or a leaf-local coordinate.
    fn query_position_under_by<U: TextUnit>(&self, pos: u32, root: NodeIndex) -> (NodeIndex, u32)
    where
        S::Summary: SizeIn<U>,
    {
        let mut current = root;
        loop {
            let current_node = unsafe { self.get_node_unchecked(current) };
            if current_node.is_leaf() {
                break (current, pos - current_node.offset_summary.size_in());
            }

            let right = current.right();
            let boundary = unsafe { self.get_node_unchecked(right) }
                .offset_summary
                .size_in();

            current = match pos.cmp(&boundary) {
                cmp::Ordering::Less => current.left(),
                cmp::Ordering::Greater => right,
                cmp::Ordering::Equal => return (current, 0),
            };
        }
    }
}

impl<S: TextSegment> Bst<S> {
    /// Borrow the pool entry for a live boundary owned by this tree.
    #[inline]
    fn get_boundary(&self, handle: BoundaryHandle) -> &BoundaryEntry {
        self.assert_usable();
        &self.boundaries[handle.as_usize()]
    }

    /// Mutably borrow the pool entry for a live boundary owned by this tree.
    #[inline]
    fn get_boundary_mut(&mut self, handle: BoundaryHandle) -> &mut BoundaryEntry {
        self.assert_usable();
        &mut self.boundaries[handle.as_usize()]
    }

    /// Borrow an optional node at an allocated topology index.
    #[inline]
    fn get_node(&self, idx: NodeIndex) -> Option<&Node<S>> {
        unsafe { self.nodes.get_unchecked(idx.as_usize()) }.as_ref()
    }

    /// Borrow an occupied node without checking slab bounds or occupancy.
    ///
    /// # Safety
    /// idx must identify an allocated, occupied slot in this tree.
    #[inline]
    unsafe fn get_node_unchecked(&self, idx: NodeIndex) -> &Node<S> {
        let node = self.get_node(idx);
        unsafe { node.unwrap_unchecked() }
    }

    /// Mutably borrow an optional node at an allocated topology index.
    #[inline]
    fn get_node_mut(&mut self, idx: NodeIndex) -> Option<&mut Node<S>> {
        unsafe { self.nodes.get_mut_unchecked(idx.as_usize()) }.as_mut()
    }

    /// Mutably borrow an occupied node without bounds or occupancy checks.
    ///
    /// # Safety
    /// idx must identify an allocated, occupied slot, and the returned reference must
    /// not overlap any other live reference into that node.
    #[inline]
    unsafe fn get_node_mut_unchecked(&mut self, idx: NodeIndex) -> &mut Node<S> {
        let node = self.get_node_mut(idx);
        unsafe { node.unwrap_unchecked() }
    }

    /// Remove and return a node from an allocated slot, leaving that slot empty.
    #[inline]
    fn take_node(&mut self, idx: NodeIndex) -> Option<Node<S>> {
        unsafe { self.nodes.get_mut_unchecked(idx.as_usize()) }.take()
    }

    /// Move a node out of an occupied slot.
    ///
    /// # Safety
    /// idx must be allocated and occupied. The caller must repair any parent/child
    /// relationships that require the now-empty slot before ordinary traversal.
    #[inline]
    unsafe fn take_node_unchecked(&mut self, idx: NodeIndex) -> Node<S> {
        let node = self.take_node(idx);
        unsafe { node.unwrap_unchecked() }
    }

    /// Check whether an index falls within allocated storage and contains a node.
    #[inline]
    fn is_occupied(&self, idx: NodeIndex) -> bool {
        unsafe { self.nodes.get_unchecked(idx.as_usize()) }.is_some()
    }
}

/// One occupied implicit-tree slot. Height zero selects the leaf union arm; a
/// positive height selects the boundary arm. Internal nodes must have two children.
/// The offset summary covers text before this subtree; the local summary covers it.
struct Node<S: TextSegment> {
    /// Summary of all text preceding this subtree in document order.
    offset_summary: S::Summary,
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
        // transferring the segment; its two summary fields still drop normally.
        self.height = 1;
        unsafe { ManuallyDrop::take(&mut self.data.leaf) }
    }

    /// Construct leaf storage owning the supplied segment and its absolute prefix.
    #[inline]
    fn new_leaf(segment: S, offset: S::Summary) -> Self {
        Self {
            offset_summary: offset,
            local_summary: segment.summary(),
            height: 0,
            data: NodeData::new_leaf(segment),
        }
    }

    /// Construct internal storage for a boundary; the caller establishes both child nodes.
    #[inline]
    fn new_internal(
        local: S::Summary,
        offset: S::Summary,
        height: u8,
        boundary: BoundaryHandle,
    ) -> Self {
        debug_assert_ne!(height, 0);
        Self {
            offset_summary: offset,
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

    /// Take leaf content and replace the union arm with an internal boundary.
    ///
    /// # Safety
    /// The node must currently be a leaf. new_height must be positive, and the caller
    /// must establish both children before traversing the new internal node.
    #[inline]
    unsafe fn take_segment_unchecked(&mut self, boundary: BoundaryHandle, new_height: u8) -> S {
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
        unsafe { *&self.data.internal }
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
        unsafe { Self::new_unchecked(self.get() / 2) }
    }

    /// Compute the left child index; the caller must keep child indices representable in u32.
    #[inline]
    const fn left(self) -> Self {
        unsafe { Self::new_unchecked(self.get() * 2) }
    }

    /// Compute the right child index; the caller must keep child indices representable in u32.
    #[inline]
    const fn right(self) -> Self {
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

    /// Return the legacy contributor encoded by stripping trailing zero bits and
    /// subtracting one, or None if that produces zero. Eager prefix resolution does
    /// not need this helper.
    #[inline]
    fn resolve_contributor(self) -> Option<Self> {
        let n = self.get();
        let c = (n >> n.trailing_zeros()) - 1;
        Self::new(c)
    }

    /// Start the legacy encoded contributor-chain iterator; eager summaries do not require it for ordinary resolution.
    #[inline]
    const fn resolve_chain(self) -> ResolveChain {
        ResolveChain {
            current: self.get() | 1,
        }
    }
}

/// Iterator over the encoded chain beginning at the odd index current | 1.
///
/// Successive indices double until u32 overflow terminates the iterator.
#[derive(Debug, Clone)]
struct ResolveChain {
    /// Raw index to yield next; zero marks iterator completion.
    current: u32,
}

impl Iterator for ResolveChain {
    /// One topology index produced by the encoded chain.
    type Item = NodeIndex;

    /// Yield the current encoded index, doubling it for the next step; overflow ends iteration.
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let result = NodeIndex::new(self.current)?;
        self.current = self.current.checked_mul(2).unwrap_or(0);
        Some(result)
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
    /// the tree to reuse cached summaries and offsets.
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
                self.bst.assert_usable();
                unsafe {
                    self.bst
                        .get_node_unchecked(self.node)
                        .get_boundary_unchecked()
                }
            }

            /// Summary of the entire subtree rooted at the focused boundary.
            #[inline]
            pub fn summary(&self) -> &S::Summary {
                self.bst.assert_usable();
                &unsafe { self.bst.get_node_unchecked(self.node) }.local_summary
            }

            /// Absolute prefix before the focused subtree, rather than before
            /// its boundary. Use resolve_boundary for the boundary position.
            #[inline]
            pub fn offset_summary(&self) -> &S::Summary {
                self.bst.assert_usable();
                &unsafe { self.bst.get_node_unchecked(self.node) }.offset_summary
            }

            /// Return the focused subtree height; leaves have height zero.
            #[inline]
            pub fn height(&self) -> u8 {
                self.bst.assert_usable();
                unsafe { self.bst.get_node_unchecked(self.node) }.height
            }

            /// Return the boundary's absolute position in U from its eager prefix summary.
            #[inline]
            pub fn resolve_boundary<U: TextUnit>(&self) -> u32
            where
                S::Summary: SizeIn<U>,
            {
                self.bst.assert_usable();
                self.bst.resolve_boundary_node::<U>(self.node)
            }

            /// Query exact and strict surrounding boundaries at the retained boundary.
            pub fn query_boundary<U: TextUnit>(&self) -> BoundaryQueryResult
            where
                S::Summary: SizeIn<U>,
            {
                self.bst.assert_usable();
                self.bst.query_boundary_node::<U>(self.node)
            }

            /// Query a displacement in U from the boundary using finger navigation where possible.
            pub fn query_boundary_at_offset<U: TextUnit>(&self, offset: i32) -> BoundaryQueryResult
            where
                S::Summary: SizeIn<U>,
            {
                self.bst.assert_usable();
                self.bst
                    .query_boundary_node_at_offset::<U>(self.node, offset)
            }

            /// Only the other boundary needs a handle-to-node lookup.
            #[inline]
            pub fn compare_boundary(&self, other: BoundaryHandle) -> cmp::Ordering {
                self.bst.assert_usable();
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
        }
    }

    /// Insert on the selected side of the focused boundary. Left moves the
    /// boundary after the inserted segment; Right leaves it before the segment.
    pub fn insert_segment<B: Branch>(&mut self, inserted: S) {
        self.bst.insert_beside_cut::<B>(self.node, inserted);
    }

    /// Create or retain a boundary relative to the current position of the
    /// focus. The session continues to refer to its original boundary.
    pub fn create_boundary_at_offset<U: TextUnit>(&mut self, offset: i32) -> BoundaryHandle
    where
        S: BytePosition<U>,
        S::Summary: SizeIn<U>,
    {
        self.bst
            .create_boundary_at_node_offset::<U>(self.node, offset)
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
            assert_eq!(node.offset_summary, prefix, "wrong prefix at {index:?}");
            if node.is_leaf() {
                let summary = unsafe { &*node.data.leaf }.summary();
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
