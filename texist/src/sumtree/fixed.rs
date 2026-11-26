//! Ordered summaries over fixed leaf slots.

use std::ops::Range;

use unyk::{collections::SmallVec, num::AdditiveIdentity};

use super::{Segment, Summary};

struct Leaf<S: Segment, M> {
    segments: SmallVec<S, 1>,
    summary: S::Summary,
    metadata: M,
}

/// An ordered sum tree with a fixed number of leaf slots.
///
/// Each slot stores one segment inline and can grow to hold more segments.
/// Slot indices are zero-based and remain stable through edits. Summaries
/// are combined in document order.
pub struct FixedSumTree<S: Segment, M = ()> {
    branches: Box<[S::Summary]>,
    leaves: Box<[Leaf<S, M>]>,
    leaf_base: usize,
}

impl<S: Segment> FixedSumTree<S> {
    /// Construct one slot per segment. At least one segment is required.
    pub fn new(segments: impl IntoIterator<Item = S>) -> Self {
        Self::with_slots(segments.into_iter().map(|segment| {
            let mut parts = SmallVec::new();
            parts.push(segment);
            (parts, ())
        }))
    }
}

impl<S: Segment, M> FixedSumTree<S, M> {
    pub(crate) fn with_slots(slots: impl IntoIterator<Item = (SmallVec<S, 1>, M)>) -> Self {
        let leaves: Box<[_]> = slots
            .into_iter()
            .map(|(segments, metadata)| {
                let summary = Self::summarize(&segments);
                Leaf {
                    segments,
                    summary,
                    metadata,
                }
            })
            .collect();
        assert!(
            !leaves.is_empty(),
            "a fixed sum tree requires at least one leaf"
        );
        let count = leaves.len();
        let mut tree = Self {
            branches: vec![S::Summary::ZERO; count - 1].into_boxed_slice(),
            leaves,
            leaf_base: count.next_power_of_two(),
        };
        for branch in (1..count).rev() {
            tree.refresh(branch);
        }
        tree
    }

    pub fn slot_count(&self) -> usize {
        self.leaves.len()
    }

    pub fn summary(&self) -> &S::Summary {
        self.node_summary(1)
    }

    pub fn segments(&self, slot: usize) -> &[S] {
        &self.leaves[slot].segments
    }

    pub(crate) fn leaf_summary(&self, slot: usize) -> &S::Summary {
        &self.leaves[slot].summary
    }

    pub(crate) fn metadata(&self, slot: usize) -> Option<&M> {
        self.leaves.get(slot).map(|leaf| &leaf.metadata)
    }

    pub(crate) fn metadata_mut(&mut self, slot: usize) -> &mut M {
        &mut self.leaves[slot].metadata
    }

    /// Return the ordered summary of slots preceding this slot.
    pub fn prefix(&self, slot: usize) -> S::Summary {
        assert!(slot <= self.slot_count(), "slot out of bounds");
        if slot == self.slot_count() {
            return self.summary().clone();
        }
        let mut prefix = S::Summary::ZERO;
        let mut node = self.leaf_node(slot);
        while node > 1 {
            if node % 2 == 1 {
                prefix = self.node_summary(node - 1).combine(&prefix);
            }
            node /= 2;
        }
        prefix
    }

    /// Locate a slot and return its measured prefix using an additive measure.
    /// At a seam, use `prefer_right` to select the following slot.
    pub fn locate(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&S::Summary) -> u32,
    ) -> Option<(usize, u32)> {
        self.locate_inner(position, prefer_right, measure, |_| {})
    }

    pub(crate) fn locate_with_prefix(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&S::Summary) -> u32,
    ) -> Option<(usize, S::Summary)> {
        let mut prefix = S::Summary::ZERO;
        let (slot, _) = self.locate_inner(position, prefer_right, measure, |left| {
            prefix = prefix.combine(left);
        })?;
        Some((slot, prefix))
    }

    fn locate_inner(
        &self,
        position: u32,
        prefer_right: bool,
        measure: impl Fn(&S::Summary) -> u32,
        mut advance: impl FnMut(&S::Summary),
    ) -> Option<(usize, u32)> {
        if position > measure(self.summary()) {
            return None;
        }
        let mut base = 0;
        let mut node = 1;
        while node < self.slot_count() {
            node *= 2;
            let left = self.node_summary(node);
            let seam = base + measure(left);
            if position > seam || (position == seam && prefer_right) {
                advance(left);
                base = seam;
                node += 1;
            }
        }
        Some((self.leaf_slot(node), base))
    }

    /// Split, merge, or mutate segments inside a slot and refresh its summaries.
    ///
    /// Discard the tree if the callback panics after modifying the segments.
    pub fn update<R>(&mut self, slot: usize, edit: impl FnOnce(&mut SmallVec<S, 1>) -> R) -> R {
        self.update_with_summary(slot, |segments, _old_summary| {
            let result = edit(segments);
            (result, Self::summarize(segments))
        })
    }

    // The callback must return the summary of all edited segments in order.
    pub(crate) fn update_with_summary<R>(
        &mut self,
        slot: usize,
        edit: impl FnOnce(&mut SmallVec<S, 1>, &S::Summary) -> (R, S::Summary),
    ) -> R {
        let leaf = &mut self.leaves[slot];
        let (result, summary) = edit(&mut leaf.segments, &leaf.summary);
        if !leaf.summary.same_summary(&summary) {
            leaf.summary = summary;
            let mut parent = self.leaf_node(slot) / 2;
            while parent != 0 {
                self.refresh(parent);
                parent /= 2;
            }
        }
        result
    }

    /// Visit the segments in a range of slots in sequence order.
    pub fn visit(&self, slots: Range<usize>, mut visit: impl FnMut(&S)) {
        for leaf in &self.leaves[slots] {
            for segment in &leaf.segments {
                visit(segment);
            }
        }
    }

    fn summarize(segments: &[S]) -> S::Summary {
        segments.iter().fold(S::Summary::ZERO, |prefix, segment| {
            prefix.combine(&segment.summary())
        })
    }

    // Heap leaves occupy count..2*count. In document order, the deepest
    // leaves come first, followed by those on the preceding level.
    fn leaf_node(&self, slot: usize) -> usize {
        let node = self.leaf_base + slot;
        if node < 2 * self.slot_count() {
            node
        } else {
            node - self.slot_count()
        }
    }

    fn leaf_slot(&self, node: usize) -> usize {
        if node >= self.leaf_base {
            node - self.leaf_base
        } else {
            node + self.slot_count() - self.leaf_base
        }
    }

    fn node_summary(&self, node: usize) -> &S::Summary {
        if node < self.slot_count() {
            &self.branches[node - 1]
        } else {
            self.leaf_summary(self.leaf_slot(node))
        }
    }

    fn refresh(&mut self, branch: usize) {
        self.branches[branch - 1] = self
            .node_summary(2 * branch)
            .combine(self.node_summary(2 * branch + 1));
    }
}
