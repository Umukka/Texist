//! A sum tree rope with packed anchors in each text leaf.

use std::{num::NonZeroUsize, ops::Range};

use unyk::collections::SlabPool;

use crate::{
    bst::SizeIn,
    model::{
        AbsolutePosition, BoundsSpan, Point, PositionError, ReadTextPosition, ReadTextSpan,
        TextLength, TextPosition, TextSize, TextSpan, VisitRowStarts,
        anchor::{
            AnchorAffinity, AnchorHandle, CoincidentAnchorsHandle, PairHandle, PositionResolution,
        },
        unit::TextUnit,
    },
    sumtree::{LeafIndex, Segment, SumTree},
};

use super::{
    sumtree_storage::{ChunkCounts, RopeChunk, edit::split_text},
    text::TextMetadata,
};

mod anchors;
mod edit;

/// Maximum text leaf size in bytes.
pub const MAX_LEAF_BYTES: usize = 2048;

/// A rope with packed anchors in each text leaf.
///
/// Each public handle records a stable leaf identity and a dense entry index.
/// Handles survive migration between leaves and may be reused after destruction.
pub struct LeafAplSumTreeRope {
    tree: SumTree<Leaf>,
    slots: SlabPool<LeafAnchors>,
    anchors: SlabPool<AnchorEntry>,
    pairs: SlabPool<BoundsSpan<Anchor>>,
}

struct Leaf {
    text: String,
    slot: usize,
}

#[derive(Default)]
struct LeafAnchors {
    index: Option<LeafIndex>,
    entries: Vec<LeafAnchor>,
}

#[derive(Clone, Copy)]
struct LeafAnchor {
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

impl AsRef<str> for Leaf {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl Segment for Leaf {
    type Summary = ChunkCounts;

    fn summary(&self) -> ChunkCounts {
        ChunkCounts::from_text(&self.text)
    }
}

#[derive(Clone, Copy)]
struct AnchorEntry {
    slot: usize,
    dense: usize,
    pair: Option<Pair>,
}

/// A retained position in a leaf-local APL rope.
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

impl LeafAplSumTreeRope {
    pub fn from_text(text: impl Into<String>) -> Self {
        let text = text.into();
        assert!(u32::try_from(text.len()).is_ok(), "text size overflow");
        let mut slots = SlabPool::new();
        let tree = SumTree::new(
            split_text(text, MAX_LEAF_BYTES)
                .into_iter()
                .map(|RopeChunk { text }| {
                    let slot = slots.acquire(LeafAnchors::default());
                    Leaf { text, slot }
                })
                .collect(),
        );
        tree.visit(0..tree.leaf_count(), |index, leaf| {
            slots[leaf.slot].index = Some(index);
        });
        Self {
            tree,
            slots,
            anchors: SlabPool::new(),
            pairs: SlabPool::new(),
        }
    }

    pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
    where
        TextMetadata: SizeIn<U>,
    {
        TextSize::new(self.tree.size_in::<U>())
    }

    pub fn chunk_count(&self) -> usize {
        self.tree.leaf_count()
    }

    pub fn visit_row_starts<U: TextUnit>(
        &self,
        rows: Range<u32>,
        visit: impl FnMut(AbsolutePosition<U>),
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.tree
            .try_visit_row_starts(rows, visit)
            .expect("invalid row range");
    }
}
impl Default for LeafAplSumTreeRope {
    fn default() -> Self {
        Self::from_text("")
    }
}

impl<U: TextUnit> PositionResolution<Point<U>, U> for LeafAplSumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_resolve_position(&self, point: Point<U>) -> Result<AbsolutePosition<U>, PositionError> {
        Ok(self.tree.try_point_bounds(point)?.end)
    }

    fn resolve_position(&self, point: Point<U>) -> AbsolutePosition<U> {
        self.tree.point_bounds(point).end
    }
}

impl<U: TextUnit> PositionResolution<AbsolutePosition<U>, U> for LeafAplSumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_resolve_position(
        &self,
        position: AbsolutePosition<U>,
    ) -> Result<AbsolutePosition<U>, PositionError> {
        (position.raw <= self.tree.size_in::<U>())
            .then_some(position)
            .ok_or(PositionError::OutOfBounds)
    }

    fn resolve_position(&self, position: AbsolutePosition<U>) -> AbsolutePosition<U> {
        assert!(
            position.raw <= self.tree.size_in::<U>(),
            "position is out of bounds"
        );
        position
    }
}

impl<U: TextUnit> ReadTextPosition<AbsolutePosition<U>, U> for LeafAplSumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_read_position(&self, position: AbsolutePosition<U>) -> Result<U, PositionError> {
        self.tree.try_read_position(position)
    }

    fn read_position(&self, position: AbsolutePosition<U>) -> U {
        self.tree.read_position(position)
    }
}

impl<S: TextSpan> ReadTextSpan<S> for LeafAplSumTreeRope
where
    SumTree<Leaf>: ReadTextSpan<S>,
{
    fn read_span(&self, span: S) -> String {
        self.tree.read_span(span)
    }

    fn try_read_span_into(&self, span: S, out: &mut String) -> Result<(), PositionError> {
        self.tree.try_read_span_into(span, out)
    }

    fn read_span_into(&self, span: S, out: &mut String) {
        self.tree.read_span_into(span, out);
    }
}

impl<U: TextUnit> TextLength<U> for LeafAplSumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn size_in(&self) -> TextSize<U> {
        self.size_in::<U>()
    }
}

impl<U: TextUnit> VisitRowStarts<U> for LeafAplSumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_visit_row_starts(
        &self,
        rows: Range<u32>,
        visit: impl FnMut(AbsolutePosition<U>),
    ) -> Result<(), PositionError> {
        self.tree.try_visit_row_starts(rows, visit)
    }

    fn visit_row_starts(&self, rows: Range<u32>, visit: impl FnMut(AbsolutePosition<U>)) {
        self.visit_row_starts(rows, visit);
    }
}

#[cfg(test)]
mod test;
