//! An adaptive binary sum tree with movable leaf seams.

use super::{
    Branch, DeltaSummary, Left, NodeIndex, Right, Segment, Summary, topology::complete_left_len,
};
use std::{mem::MaybeUninit, ops::Range};
use unyk::{collections::SlabArray, num::AdditiveIdentity};

/// A leaf slot in the current tree topology. Structural edits can move leaves.
/// Reacquire indices after replacement unless their placement is tracked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LeafIndex(NodeIndex);

/// A sequence of leaves in the BST's implicit heap layout.
///
/// Callers choose when to split or merge leaves. Discard the tree after a
/// panic from a segment or edit callback during mutation.
pub struct AdaptiveSumTree<T: Segment> {
    nodes: SlabArray<Option<Node<T>>>,
}

/// A moving coordinate lookup in a sum tree.
///
/// Nearby or ordered lookups reuse the current leaf and walk across adjacent
/// leaves instead of descending from the root for every position.
pub struct SumTreeCursor<'a, T: Segment, M> {
    tree: &'a AdaptiveSumTree<T>,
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
        const MAX_STEPS: usize = 8;
        let mut steps = 0;
        let mut prefix_dirty = false;
        loop {
            if steps == MAX_STEPS {
                let (leaf, base, rank, prefix) =
                    self.tree
                        .locate_with_prefix(position, prefer_right, &self.measure)?;
                self.leaf = leaf;
                self.base = base;
                self.rank = rank;
                self.prefix = prefix;
                return Some((leaf, position - base, rank));
            }
            steps += 1;
            let weight = (self.measure)(self.tree.leaf_summary(self.leaf));
            if position < self.base || (position == self.base && !prefer_right) {
                let Some(previous) = self.tree.previous_leaf(self.leaf) else {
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
                let Some(next) = self.tree.next_leaf(self.leaf) else {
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
}

struct Leaves<'a, T: Segment> {
    tree: &'a AdaptiveSumTree<T>,
    front: LeafIndex,
    back: LeafIndex,
    remaining: usize,
}

impl<'a, T: Segment> Iterator for Leaves<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let leaf = self.front;
        self.remaining -= 1;
        if self.remaining != 0 {
            self.front = self.tree.next_leaf(leaf).expect("next leaf");
        }
        Some(self.tree.get(leaf))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl<T: Segment> DoubleEndedIterator for Leaves<'_, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let leaf = self.back;
        self.remaining -= 1;
        if self.remaining != 0 {
            self.back = self.tree.previous_leaf(leaf).expect("previous leaf");
        }
        Some(self.tree.get(leaf))
    }
}

impl<T: Segment> ExactSizeIterator for Leaves<'_, T> {}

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

    fn new_leaf(value: T) -> Self {
        let summary = value.summary();
        Self {
            count: 1,
            summary,
            data: MaybeUninit::new(value),
        }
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

impl<T: Segment> AdaptiveSumTree<T> {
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

    /// Borrow the leaves in sequence order by walking the tree topology.
    pub fn leaves(&self) -> impl ExactSizeIterator<Item = &T> + DoubleEndedIterator {
        let count = self.leaf_count();
        Leaves {
            tree: self,
            front: self.leaf_at(0),
            back: self.leaf_at(count - 1),
            remaining: count,
        }
    }

    /// Borrow leaves starting at the leaf selected by an in-bounds coordinate.
    pub(crate) fn leaves_from(
        &self,
        position: u32,
        measure: impl Fn(&T::Summary) -> u32,
    ) -> (u32, impl Iterator<Item = &T>) {
        let (leaf, base) = self.locate_in_bounds(position, true, measure);
        let leaves = std::iter::successors(Some(leaf), |&leaf| self.next_leaf(leaf))
            .map(|leaf| self.get(leaf));
        (base, leaves)
    }

    fn next_leaf(&self, leaf: LeafIndex) -> Option<LeafIndex> {
        let mut node = leaf.0;
        while !node.is_left() {
            node = node.parent()?;
        }
        node = node.parent()?.right();
        while self.node(node).count != 1 {
            node = node.left();
        }
        Some(LeafIndex(node))
    }

    fn previous_leaf(&self, leaf: LeafIndex) -> Option<LeafIndex> {
        let mut node = leaf.0;
        while node.is_left() {
            node = node.parent()?;
        }
        node = node.parent()?.left();
        while self.node(node).count != 1 {
            node = node.right();
        }
        Some(LeafIndex(node))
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
    /// The measure must be additive, nonnegative, and fit in u32.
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
        let mut current = self.node(index);
        loop {
            if current.count == 1 {
                return (LeafIndex(index), measured, rank, prefix);
            }
            let left = index.left();
            let left_node = self.node(left);
            let seam = measured + measure(&left_node.summary);
            if position < seam || (position == seam && !prefer_right) {
                index = left;
                current = left_node;
            } else {
                measured = seam;
                if WITH_PREFIX {
                    rank += left_node.count;
                    prefix = prefix.combine(&left_node.summary);
                }
                index = index.right();
                current = self.node(index);
            }
        }
    }

    /// Get a leaf by its ordinal in sequence order.
    pub fn leaf_at(&self, mut ordinal: usize) -> LeafIndex {
        let mut index = NodeIndex::ROOT;
        let mut current = self.node(index);
        assert!(ordinal < current.count, "leaf ordinal out of bounds");
        while current.count != 1 {
            let left = index.left();
            let left_node = self.node(left);
            if ordinal < left_node.count {
                index = left;
                current = left_node;
            } else {
                ordinal -= left_node.count;
                index = index.right();
                current = self.node(index);
            }
        }
        LeafIndex(index)
    }

    /// Return a leaf's ordinal and the ordered summary of preceding leaves.
    pub fn prefix(&self, id: LeafIndex) -> (usize, T::Summary) {
        let mut index = id.0;
        let mut ordinal = 0;
        let mut summary = T::Summary::ZERO;
        while let Some(contributor) = index.resolve_contributor() {
            let preceding = self.node(contributor);
            ordinal += preceding.count;
            summary = preceding.summary.combine(&summary);
            index = contributor;
        }
        (ordinal, summary)
    }

    /// Visit a range of leaves in sequence order.
    #[inline(always)]
    pub fn visit<'a>(&'a self, range: Range<usize>, mut visit: impl FnMut(LeafIndex, &'a T)) {
        self.visit_while(range, |id, value| {
            visit(id, value);
            true
        });
    }

    pub(crate) fn visit_while<'a>(
        &'a self,
        range: Range<usize>,
        mut visit: impl FnMut(LeafIndex, &'a T) -> bool,
    ) {
        assert!(range.start <= range.end && range.end <= self.leaf_count());
        if !range.is_empty() {
            self.visit_under(NodeIndex::ROOT, range, &mut visit);
        }
    }

    fn visit_under<'a>(
        &'a self,
        index: NodeIndex,
        range: Range<usize>,
        visit: &mut impl FnMut(LeafIndex, &'a T) -> bool,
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
        if range.len() == values.len() {
            self.replace_equal_under(NodeIndex::ROOT, range, &mut values.into_iter(), &mut placed);
            return;
        }
        let final_count = (self.leaf_count() - range.len())
            .checked_add(values.len())
            .expect("leaf count overflow");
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
            .is_some_and(|highest| highest <= budget)
        {
            self.install(index, values, &mut placed);
            self.refresh_ancestors(index);
            return;
        }

        // Find the smallest ancestor whose compact replacement fits the budget.
        // Track the original leaf's ordinal within that ancestor as we ascend.
        let mut ancestor = index;
        let mut local_rank = 0;
        let added = values.len() - 1;
        let (count, highest) = loop {
            let count = self
                .node(ancestor)
                .count
                .checked_add(added)
                .expect("leaf count overflow");
            if let Some(highest) = ancestor.complete_highest_slot(count - 1) {
                if highest <= budget {
                    break (count, highest);
                }
            }
            let parent = ancestor.parent().expect("compact root fits budget");
            if !ancestor.is_left() {
                local_rank += self.node(parent.left()).count;
            }
            ancestor = parent;
        };
        let mut old = Vec::with_capacity(count);
        self.take_leaf_nodes(ancestor, &mut old);
        drop(old.splice(
            local_rank..local_rank + 1,
            values.into_iter().map(Node::new_leaf),
        ));
        self.reserve(highest);
        self.build_nodes(ancestor, count, &mut old.into_iter(), &mut placed);
        self.refresh_ancestors(ancestor);
    }

    // Visit the affected range once; keep every existing leaf slot unchanged.
    fn replace_equal_under(
        &mut self,
        index: NodeIndex,
        range: Range<usize>,
        values: &mut impl Iterator<Item = T>,
        placed: &mut impl FnMut(LeafIndex, &T),
    ) -> bool {
        if range.is_empty() {
            return false;
        }
        if self.node(index).count == 1 {
            let value = values.next().expect("replacement leaf");
            placed(LeafIndex(index), &value);
            let replacement = Node::new_leaf(value);
            let changed = !self.node(index).summary.same_summary(&replacement.summary);
            self.nodes[index.as_usize()] = Some(replacement);
            return changed;
        }
        let middle = self.node(index.left()).count;
        let left = self.replace_equal_under(
            index.left(),
            range.start.min(middle)..range.end.min(middle),
            values,
            placed,
        );
        let right = self.replace_equal_under(
            index.right(),
            range.start.saturating_sub(middle)..range.end.saturating_sub(middle),
            values,
            placed,
        );
        if left || right {
            self.refresh(index)
        } else {
            false
        }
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
        self.build_nodes(
            index,
            count,
            &mut values.into_iter().map(Node::new_leaf),
            placed,
        );
    }

    fn build_nodes(
        &mut self,
        index: NodeIndex,
        count: usize,
        entries: &mut impl Iterator<Item = Node<T>>,
        placed: &mut impl FnMut(LeafIndex, &T),
    ) {
        if count == 1 {
            let node = entries.next().expect("leaf");
            placed(LeafIndex(index), node.leaf().expect("leaf"));
            self.nodes[index.as_usize()] = Some(node);
        } else {
            let left = complete_left_len(2 * count - 1).div_ceil(2);
            self.build_nodes(index.left(), left, entries, placed);
            self.build_nodes(index.right(), count - left, entries, placed);
            self.refresh(index);
        }
    }

    // Returns whether the aggregate visible to the parent changed.
    fn refresh(&mut self, index: NodeIndex) -> bool {
        let a = self.node(index.left());
        let b = self.node(index.right());
        let count = a.count + b.count;
        let summary = a.summary.combine(&b.summary);
        let slot = &mut self.nodes[index.as_usize()];
        if let Some(node) = slot.as_mut() {
            if node.count > 1 {
                if node.count == count && node.summary.same_summary(&summary) {
                    return false;
                }
                node.count = count;
                node.summary = summary;
                return true;
            }
        }
        *slot = Some(Node {
            count,
            summary,
            data: MaybeUninit::uninit(),
        });
        true
    }

    fn refresh_ancestors(&mut self, mut index: NodeIndex) {
        while let Some(parent) = index.parent() {
            if !self.refresh(parent) {
                break;
            }
            index = parent;
        }
    }

    fn take_leaf_nodes(&mut self, index: NodeIndex, values: &mut Vec<Node<T>>) {
        let node = self.take(index);
        if node.count == 1 {
            values.push(node);
        } else {
            self.take_leaf_nodes(index.left(), values);
            self.take_leaf_nodes(index.right(), values);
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
            (true, true) => {
                self.refresh(index);
            }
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
    use crate::backends::TextMetadata;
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
        let mut tree = AdaptiveSumTree::new(initial);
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

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Ordered([u32; 2]);

    // Polynomial rolling summary: concatenation is associative but not commutative.
    impl AdditiveIdentity for Ordered {
        const ZERO: Self = Self([0, 0]);
        fn is_zero(&self) -> bool {
            *self == Self::ZERO
        }
    }
    impl Summary for Ordered {
        fn size(&self) -> u32 {
            self.0[1]
        }
        fn combine(&self, other: &Self) -> Self {
            Self([
                self.0[0]
                    .wrapping_mul(31u32.wrapping_pow(other.0[1]))
                    .wrapping_add(other.0[0]),
                self.0[1] + other.0[1],
            ])
        }
        fn same_summary(&self, _other: &Self) -> bool {
            // The hash can collide; do not use it to claim semantic equivalence.
            false
        }
    }
    struct Item(u32, Rc<std::cell::Cell<usize>>);
    impl Segment for Item {
        type Summary = Ordered;
        fn summary(&self) -> Ordered {
            self.1.set(self.1.get() + 1);
            Ordered([self.0, 1])
        }
    }

    #[test]
    fn cached_summaries_and_order_survive_replacement() {
        let calls = Rc::new(std::cell::Cell::new(0));
        let mut expected: Vec<u32> = (1..65).collect();
        let mut tree =
            AdaptiveSumTree::new(expected.iter().map(|&n| Item(n, calls.clone())).collect());
        for step in 0..160 {
            let start = if step < 80 {
                expected.len() - 1
            } else {
                step * 17 % expected.len()
            };
            let removed = if step < 80 {
                1
            } else {
                (expected.len() - start).min(3)
            };
            let added = if step % 3 == 0 { removed } else { 4 };
            let new: Vec<u32> = (0..added).map(|n| (1000 + step * 10 + n) as u32).collect();
            let before = calls.get();
            tree.replace(
                start..start + removed,
                new.iter().map(|&n| Item(n, calls.clone())).collect(),
            );
            assert_eq!(calls.get() - before, added);
            expected.splice(start..start + removed, new);
            let mut prefix = Ordered::ZERO;
            for (rank, &n) in expected.iter().enumerate() {
                let id = tree.leaf_at(rank);
                assert_eq!(tree.get(id).0, n);
                assert_eq!(tree.prefix(id), (rank, prefix.clone()));
                prefix = prefix.combine(&Ordered([n, 1]));
            }
            assert_eq!(tree.summary(), &prefix);
            let mut cursor = tree.cursor_at(0, true, Summary::size).unwrap();
            for at in [expected.len() as u32, 0, (expected.len() / 2) as u32, 1] {
                for right in [false, true] {
                    let (id, base, rank, summary) =
                        tree.locate_with_prefix(at, right, Summary::size).unwrap();
                    assert_eq!(
                        cursor.seek_with_rank(at, right),
                        Some((id, at - base, rank))
                    );
                    assert_eq!(cursor.prefix_summary(), &summary);
                }
            }
        }
    }
}
