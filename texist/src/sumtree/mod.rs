//! Ordered segment summaries and an adaptive tree with movable leaf seams.

mod segment;

pub(crate) use segment::split_offsets;
pub use segment::{DeltaSummary, Segment, Summary};

use crate::bst::{Branch, Left, NodeIndex, Right, complete_left_len};
use std::{mem::MaybeUninit, ops::Range};
use unyk::{collections::SlabArray, num::AdditiveIdentity};

/// A leaf slot in the current tree topology. Structural edits can move leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LeafIndex(NodeIndex);

/// A sequence of leaves in the BST's implicit heap layout.
///
/// Callers choose when to split or merge leaves. Discard the tree after a
/// panic from a segment or edit callback during mutation.
pub struct SumTree<T: Segment> {
    nodes: SlabArray<Option<Node<T>>>,
}

/// A moving coordinate lookup in a sum tree.
///
/// Nearby or ordered lookups reuse the current leaf and walk across adjacent
/// leaves instead of descending from the root for every position.
pub struct SumTreeCursor<'a, T: Segment, M> {
    tree: &'a SumTree<T>,
    leaf: LeafIndex,
    base: u32,
    rank: usize,
    prefix: T::Summary,
    measure: M,
}

impl<T: Segment, M: Fn(&T::Summary) -> u32> SumTreeCursor<'_, T, M> {
    /// Move to a coordinate and return its leaf and local measured offset.
    /// At a seam, `prefer_right` selects the leaf on the right.
    #[inline]
    pub fn seek(&mut self, position: u32, prefer_right: bool) -> Option<(LeafIndex, u32)> {
        self.seek_with_rank(position, prefer_right)
            .map(|(leaf, local, _)| (leaf, local))
    }

    pub(crate) fn seek_with_rank(
        &mut self,
        position: u32,
        prefer_right: bool,
    ) -> Option<(LeafIndex, u32, usize)> {
        if position > (self.measure)(self.tree.summary()) {
            return None;
        }
        let mut prefix_dirty = false;
        loop {
            let weight = (self.measure)(self.tree.leaf_summary(self.leaf));
            if position < self.base || (position == self.base && !prefer_right) {
                let Some(previous) = self.previous_leaf() else {
                    if prefix_dirty {
                        self.prefix = self.tree.prefix(self.leaf).1;
                    }
                    return Some((self.leaf, position - self.base, self.rank));
                };
                self.leaf = previous;
                self.rank -= 1;
                self.base -= (self.measure)(self.tree.leaf_summary(previous));
                prefix_dirty = true;
            } else if position > self.base + weight
                || (position == self.base + weight && prefer_right)
            {
                let Some(next) = self.next_leaf() else {
                    if prefix_dirty {
                        self.prefix = self.tree.prefix(self.leaf).1;
                    }
                    return Some((self.leaf, position - self.base, self.rank));
                };
                if !prefix_dirty {
                    self.prefix = self.prefix.combine(self.tree.leaf_summary(self.leaf));
                }
                self.base += weight;
                self.rank += 1;
                self.leaf = next;
            } else {
                if prefix_dirty {
                    self.prefix = self.tree.prefix(self.leaf).1;
                }
                return Some((self.leaf, position - self.base, self.rank));
            }
        }
    }

    /// Current leaf after the last successful seek.
    pub fn get(&self) -> &T {
        self.tree.get(self.leaf)
    }

    /// Measured coordinate at the start of the current leaf.
    pub fn leaf_start(&self) -> u32 {
        self.base
    }

    /// Ordered summary of all leaves preceding the current leaf.
    pub fn prefix_summary(&self) -> &T::Summary {
        &self.prefix
    }

    fn next_leaf(&self) -> Option<LeafIndex> {
        let mut node = self.leaf.0;
        while !node.is_left() {
            node = node.parent()?;
        }
        node = node.parent()?.right();
        while self.tree.node(node).count != 1 {
            node = node.left();
        }
        Some(LeafIndex(node))
    }

    fn previous_leaf(&self) -> Option<LeafIndex> {
        let mut node = self.leaf.0;
        while node.is_left() {
            node = node.parent()?;
        }
        node = node.parent()?.left();
        while self.tree.node(node).count != 1 {
            node = node.right();
        }
        Some(LeafIndex(node))
    }
}

struct Node<T: Segment> {
    count: usize,
    summary: T::Summary,
    data: MaybeUninit<T>,
}

impl<T: Segment> Node<T> {
    fn leaf(&self) -> Option<&T> {
        // A count of one selects the initialized leaf arm.
        (self.count == 1).then(|| unsafe { self.data.assume_init_ref() })
    }

    fn into_leaf(mut self) -> T {
        assert_eq!(self.count, 1, "expected a leaf");
        self.count = 0;
        // The old tag established that the arm was initialized; clearing it
        // transfers ownership without dropping the payload twice.
        unsafe { self.data.assume_init_read() }
    }
}

impl<T: Segment> Drop for Node<T> {
    fn drop(&mut self) {
        if self.count == 1 {
            // This is the only tag that owns a leaf payload.
            unsafe { self.data.assume_init_drop() };
        }
    }
}

impl<T: Segment> SumTree<T> {
    /// Build an ordered tree from a nonempty sequence of leaves.
    pub fn new(values: Vec<T>) -> Self {
        assert!(!values.is_empty(), "a sum tree requires at least one leaf");
        let mut tree = Self {
            nodes: SlabArray::with_first(None),
        };
        tree.install(NodeIndex::ROOT, values, &mut |_, _| {});
        tree
    }

    #[inline]
    pub fn leaf_count(&self) -> usize {
        self.node(NodeIndex::ROOT).count
    }

    pub fn summary(&self) -> &T::Summary {
        &self.node(NodeIndex::ROOT).summary
    }

    #[inline]
    pub fn get(&self, id: LeafIndex) -> &T {
        self.node(id.0).leaf().expect("leaf")
    }

    pub(crate) fn leaf_summary(&self, id: LeafIndex) -> &T::Summary {
        &self.node(id.0).summary
    }

    /// Edit a leaf in place and refresh summaries up to the root.
    pub fn update<R>(&mut self, id: LeafIndex, edit: impl FnOnce(&mut T) -> R) -> R {
        let index = id.0;
        let node = self.nodes[index.as_usize()].as_mut().expect("leaf");
        assert_eq!(node.count, 1, "expected a leaf");
        // The count selects the initialized leaf arm. The summary is separate.
        let value = unsafe { node.data.assume_init_mut() };
        let result = edit(value);
        let summary = value.summary();
        if !node.summary.same_summary(&summary) {
            node.summary = summary;
            self.refresh_ancestors(index);
        }
        result
    }

    /// Apply an in-place leaf edit and propagate its additive summary change.
    pub(crate) fn update_delta(
        &mut self,
        id: LeafIndex,
        edit: impl FnOnce(&mut T) -> <T::Summary as DeltaSummary>::Delta,
    ) where
        T::Summary: DeltaSummary,
    {
        let mut index = id.0;
        let node = self.nodes[index.as_usize()].as_mut().expect("leaf");
        assert_eq!(node.count, 1, "expected a leaf");
        // The count selects the initialized leaf arm.
        let delta = edit(unsafe { node.data.assume_init_mut() });
        let mut summary = node.summary.clone();
        summary.apply_delta(&delta);
        if node.summary.same_summary(&summary) {
            return;
        }
        node.summary = summary;
        while let Some(parent) = index.parent() {
            index = parent;
            let node = self.nodes[index.as_usize()].as_mut().expect("branch");
            node.summary.apply_delta(&delta);
        }
    }

    /// Locate a coordinate using an additive measure of the summary.
    /// At a seam, prefer the right leaf when requested. Also return the measured
    /// prefix before the leaf.
    pub fn locate(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&T::Summary) -> u32,
    ) -> Option<(LeafIndex, u32)> {
        if position > measure(self.summary()) {
            return None;
        }
        let (leaf, measured, _, _) =
            self.locate_inner_in_bounds::<false>(position, prefer_right, measure);
        Some((leaf, measured))
    }

    /// Create a moving coordinate cursor at a position measured by `measure`.
    pub fn cursor_at<M>(
        &self,
        position: u32,
        prefer_right: bool,
        measure: M,
    ) -> Option<SumTreeCursor<'_, T, M>>
    where
        M: Fn(&T::Summary) -> u32,
    {
        let (leaf, base, rank, prefix) =
            self.locate_with_prefix(position, prefer_right, &measure)?;
        Some(SumTreeCursor {
            tree: self,
            leaf,
            base,
            rank,
            prefix,
            measure,
        })
    }

    pub(crate) fn cursor_from_leaf<M>(
        &self,
        leaf: LeafIndex,
        base: u32,
        rank: usize,
        prefix: T::Summary,
        measure: M,
    ) -> SumTreeCursor<'_, T, M>
    where
        M: Fn(&T::Summary) -> u32,
    {
        SumTreeCursor {
            tree: self,
            leaf,
            base,
            rank,
            prefix,
            measure,
        }
    }

    pub(crate) fn locate_with_prefix(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&T::Summary) -> u32,
    ) -> Option<(LeafIndex, u32, usize, T::Summary)> {
        if position > measure(self.summary()) {
            return None;
        }
        Some(self.locate_inner_in_bounds::<true>(position, prefer_right, measure))
    }

    pub(crate) fn locate_with_prefix_in_bounds(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&T::Summary) -> u32,
    ) -> (LeafIndex, u32, usize, T::Summary) {
        self.locate_inner_in_bounds::<true>(position, prefer_right, measure)
    }

    /// Locate a coordinate already validated against the selected summary measure.
    pub(crate) fn locate_in_bounds(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&T::Summary) -> u32,
    ) -> (LeafIndex, u32) {
        let (leaf, measured, _, _) =
            self.locate_inner_in_bounds::<false>(position, prefer_right, measure);
        (leaf, measured)
    }

    fn locate_inner_in_bounds<const WITH_PREFIX: bool>(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&T::Summary) -> u32,
    ) -> (LeafIndex, u32, usize, T::Summary) {
        let mut index = NodeIndex::ROOT;
        let mut measured = 0;
        let mut rank = 0;
        let mut prefix = T::Summary::ZERO;
        loop {
            if self.node(index).count == 1 {
                return (LeafIndex(index), measured, rank, prefix);
            }
            let left = index.left();
            let left_node = self.node(left);
            let seam = measured + measure(&left_node.summary);
            if position < seam || (position == seam && !prefer_right) {
                index = left;
            } else {
                measured = seam;
                if WITH_PREFIX {
                    rank += left_node.count;
                    prefix = prefix.combine(&left_node.summary);
                }
                index = index.right();
            }
        }
    }

    /// Get a leaf by its ordinal in sequence order.
    pub fn leaf_at(&self, mut ordinal: usize) -> LeafIndex {
        assert!(ordinal < self.leaf_count(), "leaf ordinal out of bounds");
        let mut index = NodeIndex::ROOT;
        loop {
            if self.node(index).count == 1 {
                return LeafIndex(index);
            }
            let left = index.left();
            let count = self.node(left).count;
            if ordinal < count {
                index = left;
            } else {
                index = index.right();
                ordinal -= count;
            }
        }
    }

    /// Return a leaf's ordinal and the ordered summary of preceding leaves.
    pub fn prefix(&self, id: LeafIndex) -> (usize, T::Summary) {
        let mut index = id.0;
        let mut ordinal = 0;
        let mut summary = T::Summary::ZERO;
        while let Some(parent) = index.parent() {
            if !index.is_left() {
                let preceding = self.node(parent.left());
                ordinal += preceding.count;
                summary = preceding.summary.combine(&summary);
            }
            index = parent;
        }
        (ordinal, summary)
    }

    /// Visit a range of leaves in sequence order.
    #[inline(always)]
    pub fn visit(&self, range: Range<usize>, mut visit: impl FnMut(LeafIndex, &T)) {
        self.visit_while(range, |id, value| {
            visit(id, value);
            true
        });
    }

    pub(crate) fn visit_while(
        &self,
        range: Range<usize>,
        mut visit: impl FnMut(LeafIndex, &T) -> bool,
    ) {
        assert!(range.start <= range.end && range.end <= self.leaf_count());
        if !range.is_empty() {
            self.visit_under(NodeIndex::ROOT, range, &mut visit);
        }
    }

    fn visit_under(
        &self,
        index: NodeIndex,
        range: Range<usize>,
        visit: &mut impl FnMut(LeafIndex, &T) -> bool,
    ) -> bool {
        if let Some(value) = self.node(index).leaf() {
            return visit(LeafIndex(index), value);
        }
        let middle = self.node(index.left()).count;
        if range.start < middle
            && !self.visit_under(index.left(), range.start..range.end.min(middle), visit)
        {
            return false;
        }
        range.end <= middle
            || self.visit_under(
                index.right(),
                range.start.saturating_sub(middle)..range.end - middle,
                visit,
            )
    }

    /// Replace a nonempty leaf range with a nonempty sequence.
    #[inline(always)]
    pub fn replace(&mut self, range: Range<usize>, values: Vec<T>) {
        self.replace_tracking(range, values, |_, _| {});
    }

    pub(crate) fn replace_tracking(
        &mut self,
        range: Range<usize>,
        values: Vec<T>,
        mut placed: impl FnMut(LeafIndex, &T),
    ) {
        assert!(range.start < range.end && range.end <= self.leaf_count());
        assert!(!values.is_empty());
        let final_count = self.leaf_count() - range.len() + values.len();
        let compact = NodeIndex::ROOT
            .complete_highest_slot(final_count - 1)
            .expect("node index overflow");
        if range.len() > 1 {
            self.remove_under(NodeIndex::ROOT, range.start + 1..range.end, &mut placed);
        }
        let index = self.leaf_at(range.start).0;
        let budget = compact.saturating_mul(8).max(63);
        if index
            .complete_highest_slot(values.len() - 1)
            .is_ok_and(|highest| highest <= budget)
        {
            self.install(index, values, &mut placed);
            self.refresh_ancestors(index);
            return;
        }

        // Rebuild directly into the compact shape when a local split would
        // address disproportionately many empty heap slots.
        let mut old = Vec::with_capacity(self.leaf_count());
        self.take_leaves(NodeIndex::ROOT, &mut old);
        old.splice(range.start..range.start + 1, values);
        self.reserve(compact);
        self.build(
            NodeIndex::ROOT,
            final_count,
            &mut old.into_iter(),
            &mut placed,
        );
    }

    fn node(&self, index: NodeIndex) -> &Node<T> {
        self.nodes[index.as_usize()]
            .as_ref()
            .expect("occupied sum tree node")
    }

    fn take(&mut self, index: NodeIndex) -> Node<T> {
        self.nodes[index.as_usize()]
            .take()
            .expect("occupied sum tree node")
    }

    fn reserve(&mut self, highest: usize) {
        while self.nodes.len() < highest {
            self.nodes.grow_with(|_| None);
        }
    }

    fn install(
        &mut self,
        index: NodeIndex,
        values: Vec<T>,
        placed: &mut impl FnMut(LeafIndex, &T),
    ) {
        let count = values.len();
        self.reserve(
            index
                .complete_highest_slot(count - 1)
                .expect("node index overflow"),
        );
        self.build(index, count, &mut values.into_iter(), placed);
    }

    fn build(
        &mut self,
        index: NodeIndex,
        count: usize,
        entries: &mut impl Iterator<Item = T>,
        placed: &mut impl FnMut(LeafIndex, &T),
    ) {
        if count == 1 {
            let value = entries.next().expect("leaf");
            placed(LeafIndex(index), &value);
            self.nodes[index.as_usize()] = Some(Node {
                count,
                summary: value.summary(),
                data: MaybeUninit::new(value),
            });
        } else {
            let left = complete_left_len(2 * count - 1).div_ceil(2);
            self.build(index.left(), left, entries, placed);
            self.build(index.right(), count - left, entries, placed);
            self.refresh(index);
        }
    }

    fn refresh(&mut self, index: NodeIndex) {
        let a = self.node(index.left());
        let b = self.node(index.right());
        self.nodes[index.as_usize()] = Some(Node {
            count: a.count + b.count,
            summary: a.summary.combine(&b.summary),
            data: MaybeUninit::uninit(),
        });
    }

    fn refresh_ancestors(&mut self, mut index: NodeIndex) {
        while let Some(parent) = index.parent() {
            self.refresh(parent);
            index = parent;
        }
    }

    fn take_leaves(&mut self, index: NodeIndex, values: &mut Vec<T>) {
        let node = self.take(index);
        if node.count == 1 {
            values.push(node.into_leaf());
        } else {
            self.take_leaves(index.left(), values);
            self.take_leaves(index.right(), values);
        }
    }

    fn remove_under(
        &mut self,
        index: NodeIndex,
        range: Range<usize>,
        placed: &mut impl FnMut(LeafIndex, &T),
    ) -> bool {
        if range.is_empty() {
            return true;
        }
        if range.len() == self.node(index).count {
            self.free_under(index);
            return false;
        }
        let middle = self.node(index.left()).count;
        let left = self.remove_under(
            index.left(),
            range.start.min(middle)..range.end.min(middle),
            placed,
        );
        let right = self.remove_under(
            index.right(),
            range.start.saturating_sub(middle)..range.end.saturating_sub(middle),
            placed,
        );
        match (left, right) {
            (true, true) => self.refresh(index),
            (true, false) => self.promote::<Left>(index.left(), index, placed),
            (false, true) => self.promote::<Right>(index.right(), index, placed),
            (false, false) => unreachable!("an uncovered leaf must survive"),
        }
        true
    }

    fn free_under(&mut self, index: NodeIndex) {
        let node = self.take(index);
        if node.count != 1 {
            self.free_under(index.left());
            self.free_under(index.right());
        }
    }

    /// BST subtree promotion order: move the opposite side first so the source
    /// of the second recursive move remains available.
    fn promote<B: Branch>(
        &mut self,
        source: NodeIndex,
        dest: NodeIndex,
        placed: &mut impl FnMut(LeafIndex, &T),
    ) {
        let node = self.take(source);
        if let Some(value) = node.leaf() {
            placed(LeafIndex(dest), value);
        } else {
            self.promote::<B>(
                source.branch::<B::Opposite>(),
                dest.branch::<B::Opposite>(),
                placed,
            );
            self.promote::<B>(source.branch::<B>(), dest.branch::<B>(), placed);
        }
        self.nodes[dest.as_usize()] = Some(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rope::text::TextMetadata;
    use std::{cell::RefCell, rc::Rc};

    struct Tracked {
        id: usize,
        drops: Rc<RefCell<Vec<usize>>>,
    }

    impl Segment for Tracked {
        type Summary = TextMetadata;

        fn summary(&self) -> Self::Summary {
            TextMetadata::from_text("x")
        }
    }

    impl Drop for Tracked {
        fn drop(&mut self) {
            self.drops.borrow_mut()[self.id] += 1;
        }
    }

    #[test]
    fn range_replacement_preserves_order_slots_and_leaf_ownership() {
        let drops = Rc::new(RefCell::new(Vec::new()));
        let make = |count| -> Vec<_> {
            (0..count)
                .map(|_| {
                    let id = drops.borrow().len();
                    drops.borrow_mut().push(0);
                    Tracked {
                        id,
                        drops: Rc::clone(&drops),
                    }
                })
                .collect()
        };
        let initial = make(64);
        let mut expected: Vec<_> = initial.iter().map(|value| value.id).collect();
        let mut tree = SumTree::new(initial);
        for step in 0..300 {
            let first = if step < 75 {
                expected.len() - 1
            } else {
                (step * 73 + 12) % expected.len()
            };
            let removed = if step < 75 {
                1
            } else {
                1 + (step * 3) % (expected.len() - first)
            };
            let added = 1 + (step * 7) % 6;
            let values = make(added);
            expected.splice(first..first + removed, values.iter().map(|value| value.id));
            tree.replace(first..first + removed, values);

            assert_eq!(tree.leaf_count(), expected.len());
            assert_eq!(tree.summary().size() as usize, expected.len());
            for (ord, id) in expected.iter().enumerate() {
                let index = tree.leaf_at(ord);
                assert_eq!(tree.get(index).id, *id);
                assert_eq!(tree.prefix(index).0, ord);
            }
        }

        drop(tree);
        assert!(drops.borrow().iter().all(|&drops| drops == 1));
    }
}
