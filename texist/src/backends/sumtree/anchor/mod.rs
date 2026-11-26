//! An anchored sum tree with structural and UTF-8 leaf payloads.

use std::num::NonZeroUsize;

use unyk::collections::SlabPool;

use crate::{
    model::{
        AbsolutePosition, BoundsSpan, PositionError, TextLength, TextPosition, TextSize, TextSpan,
        anchor::{
            AnchorAffinity, AnchorHandle, CoincidentAnchorsHandle, PairHandle, PositionResolution,
        },
        unit::TextUnit,
    },
    sumtree::{AdaptiveSumTree, LeafIndex, Segment, SizeIn},
};

mod anchors;
mod edit;
mod rope;
mod structural;

pub use rope::{
    AnchoredAdaptiveSumTreeRope, AnchoredAdaptiveSumTreeRope1D, AnchoredAdaptiveSumTreeRope2D,
    MAX_LEAF_BYTES,
};
pub use structural::AdaptiveSumTreeAnchor1D;

/// An adaptive sum tree with stable anchors attached to its segments.
///
/// Segment summaries provide canonical byte lengths. Implement
/// [SumTreeAnchorSegment] to expose coordinates for a segment.
pub struct AnchoredAdaptiveSumTree<S: Segment> {
    tree: AdaptiveSumTree<Leaf<S>>,
    slots: SlabPool<LeafAnchors>,
    anchors: SlabPool<AnchorEntry>,
    pairs: SlabPool<BoundsSpan<Anchor>>,
    has_collapsing_anchors: bool,
}

/// Convert between one segment's local coordinates and canonical byte offsets.
pub trait SumTreeAnchorSegment<U: TextUnit>: Segment {
    /// Convert the local coordinate to a byte boundary, if it is valid.
    fn byte_at(&self, position: u32) -> Option<u32>;
    /// Measure the prefix ending at a valid local byte boundary.
    fn units_at_byte(&self, byte: u32) -> Option<u32>;
}

struct Leaf<S> {
    segment: S,
    slot: usize,
}

#[derive(Default)]
struct LeafAnchors {
    index: Option<LeafIndex>,
    entries: Vec<LeafAnchor>,
}

#[derive(Clone, Copy)]
struct LeafAnchor {
    delete_behaviour: crate::model::anchor::AnchorDeleteBehaviour,
    anchor: Anchor,
    position: u32,
    affinity: AnchorAffinity,
}

impl LeafAnchors {
    fn swap_remove(&mut self, dense: usize, anchors: &mut SlabPool<AnchorEntry>) -> LeafAnchor {
        let removed = self.entries.swap_remove(dense);
        if let Some(moved) = self.entries.get(dense) {
            anchors[moved.anchor.0.get()].dense = dense;
        }
        removed
    }
}

impl<S: Segment> Segment for Leaf<S> {
    type Summary = S::Summary;

    fn summary(&self) -> Self::Summary {
        self.segment.summary()
    }
}

#[derive(Clone, Copy)]
struct AnchorEntry {
    slot: usize,
    dense: usize,
    pair: Option<Pair>,
}

/// A retained position in an anchored sum tree.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Anchor(NonZeroUsize);

impl TextPosition for Anchor {}

impl AnchorHandle for Anchor {
    const START_SENTINEL: Self = Self(NonZeroUsize::new(usize::MAX - 1).unwrap());
    const END_SENTINEL: Self = Self(NonZeroUsize::MAX);
}

/// A document-wide pair, which may span leaves.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Pair(NonZeroUsize);

impl TextSpan for Pair {}

impl PairHandle for Pair {}

/// A byte boundary with coincident anchors. Reacquire after edits.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CoincidentAnchors(u32);

impl CoincidentAnchorsHandle for CoincidentAnchors {}

impl<S: Segment> AnchoredAdaptiveSumTree<S> {
    /// Build an anchored tree from segments in document order.
    ///
    /// Supply one empty segment for an empty document. Panics on an empty
    /// sequence, a zero-length segment in a longer sequence, or byte overflow.
    pub fn from_segments(segments: impl IntoIterator<Item = S>) -> Self {
        let segments: Vec<_> = segments.into_iter().collect();
        assert!(
            Self::valid_segments(&segments).is_some(),
            "invalid anchored sum tree segments"
        );
        Self::from_valid_segments(segments)
    }

    fn from_valid_segments(segments: impl IntoIterator<Item = S>) -> Self {
        let mut slots = SlabPool::new();
        let leaves = segments
            .into_iter()
            .map(|segment| {
                let slot = slots.acquire(LeafAnchors::default());
                Leaf { segment, slot }
            })
            .collect();
        let tree = AdaptiveSumTree::new(leaves);
        tree.visit(0..tree.leaf_count(), |index, leaf| {
            slots[leaf.slot].index = Some(index);
        });
        Self {
            tree,
            slots,
            anchors: SlabPool::new(),
            pairs: SlabPool::new(),
            has_collapsing_anchors: false,
        }
    }

    /// Return the combined summary in document order.
    pub fn summary(&self) -> &S::Summary {
        self.tree.summary()
    }

    /// Return the length in the selected coordinate unit.
    pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
    where
        S::Summary: SizeIn<U>,
    {
        TextSize::new(self.summary().size_in())
    }

    /// Return the number of segments.
    pub fn chunk_count(&self) -> usize {
        self.tree.leaf_count()
    }

    /// Borrow the segments in document order.
    pub fn segments(&self) -> impl ExactSizeIterator<Item = &S> + DoubleEndedIterator {
        self.tree.leaves().map(|leaf| &leaf.segment)
    }

    fn valid_segments<'a>(segments: impl IntoIterator<Item = &'a S>) -> Option<u32>
    where
        S: 'a,
    {
        use crate::sumtree::Summary;
        let mut sizes = segments.into_iter().map(|segment| segment.summary().size());
        let first = sizes.next()?;
        sizes.try_fold(first, |total, size| {
            if total == 0 || size == 0 {
                return None;
            }
            total.checked_add(size)
        })
    }
}

impl<S: Segment, U: TextUnit> PositionResolution<AbsolutePosition<U>, U>
    for AnchoredAdaptiveSumTree<S>
where
    S::Summary: SizeIn<U>,
{
    fn try_resolve_position(
        &self,
        position: AbsolutePosition<U>,
    ) -> Result<AbsolutePosition<U>, PositionError> {
        (position.raw <= self.size_in::<U>().raw)
            .then_some(position)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, position: AbsolutePosition<U>) -> AbsolutePosition<U> {
        assert!(
            position.raw <= self.size_in::<U>().raw,
            "position is out of bounds"
        );
        position
    }
}

impl<S: Segment, U: TextUnit> TextLength<U> for AnchoredAdaptiveSumTree<S>
where
    S::Summary: SizeIn<U>,
{
    fn size_in(&self) -> TextSize<U> {
        self.size_in::<U>()
    }
}

#[cfg(test)]
mod test;
