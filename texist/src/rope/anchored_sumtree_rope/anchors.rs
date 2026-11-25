//! Anchor handles, pair ownership, and coordinate lookup.

use super::{
    Anchor, AnchorEntry, AnchoredSumTreeRope, CoincidentAnchors, LeafAnchor, Pair, RopeRows,
};
use crate::{
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, AnchorCreationError, BoundsSpan, DestroyAnchorError, InvalidHandle,
        PositionError,
        anchor::{
            AnchorAffinity, AnchorHandle, AnchorModel, BatchCreateAnchors, CoincidentAnchorAccess,
            CreateAnchor, CreatePair, DestroyAnchor, DestroyPair, PairAffinity, PairAnchors,
            PositionResolution, SpanResolution,
        },
        unit::{ByteUnit, TextUnit},
    },
    rope::text::TextMetadata,
    sumtree::{LeafIndex, Summary},
};
use std::num::NonZeroUsize;

impl<R: RopeRows> AnchoredSumTreeRope<R> {
    pub fn try_create_anchor<U: TextUnit>(
        &mut self,
        at: AbsolutePosition<U>,
        affinity: AnchorAffinity,
    ) -> Result<Anchor, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let at = self
            .tree
            .leaf_byte_position(at, affinity == AnchorAffinity::After)?;
        Ok(self.create_in_leaf(at, affinity))
    }

    fn create_in_leaf(
        &mut self,
        (index, byte): (LeafIndex, u32),
        affinity: AnchorAffinity,
    ) -> Anchor {
        let slot = self.tree.get(index).slot;
        let entries = &mut self.slots[slot].entries;
        entries.reserve(1);
        let id = self.anchors.acquire(AnchorEntry {
            slot,
            dense: entries.len(),
            pair: None,
        });
        let anchor = Anchor(NonZeroUsize::new(id).expect("public anchor slot"));
        entries.push(LeafAnchor {
            anchor,
            position: byte,
            affinity,
        });
        anchor
    }

    pub fn try_resolve_anchor<U: TextUnit>(
        &self,
        anchor: Anchor,
    ) -> Result<AbsolutePosition<U>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        match anchor {
            Anchor::START_SENTINEL => Ok(AbsolutePosition::new(0)),
            Anchor::END_SENTINEL => Ok(AbsolutePosition::new(self.size_in::<U>().raw)),
            _ => {
                let entry = self
                    .anchors
                    .get(anchor.0.get())
                    .ok_or(EditError::InvalidHandle)?;
                let leaf = &self.slots[entry.slot];
                let index = leaf.index.expect("live leaf");
                let local = leaf.entries[entry.dense].position;
                let prefix = SizeIn::<U>::size_in(&self.tree.prefix(index).1);
                Ok(AbsolutePosition::new(
                    prefix + self.tree.units_in_chunk::<U>(index, local),
                ))
            }
        }
    }

    pub fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), EditError> {
        let entry = self
            .anchors
            .get(anchor.0.get())
            .ok_or(EditError::InvalidHandle)?;
        if entry.pair.is_some() {
            return Err(EditError::PairOwnedAnchor);
        }
        self.remove_anchor(anchor);
        Ok(())
    }

    pub(super) fn remove_anchor(&mut self, anchor: Anchor) {
        if let Some(entry) = self.anchors.take(anchor.0.get()) {
            let leaf = &mut self.slots[entry.slot];
            let removed = leaf.swap_remove(entry.dense, &mut self.anchors);
            debug_assert_eq!(removed.anchor, anchor);
        }
    }

    pub fn try_create_pair<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
    ) -> Result<Pair, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (start_affinity, end_affinity) = affinity.anchors();
        let start = self
            .tree
            .leaf_byte_position(span.start, start_affinity == AnchorAffinity::After)?;
        let end = self
            .tree
            .leaf_byte_position(span.end, end_affinity == AnchorAffinity::After)?;
        let start = self.create_in_leaf(start, start_affinity);
        let end = self.create_in_leaf(end, end_affinity);
        let id = self.pairs.acquire(BoundsSpan::new(start, end));
        let pair = Pair(NonZeroUsize::new(id).expect("public pair slot"));
        self.anchors[start.0.get()].pair = Some(pair);
        self.anchors[end.0.get()].pair = Some(pair);
        Ok(pair)
    }

    pub fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), EditError> {
        let span = self
            .pairs
            .take(pair.0.get())
            .ok_or(EditError::InvalidHandle)?;
        self.remove_anchor(span.start);
        self.remove_anchor(span.end);
        Ok(())
    }
}

impl<R: RopeRows> AnchorModel for AnchoredSumTreeRope<R> {
    type Anchor = Anchor;
    type Pair = Pair;
    type CoincidentAnchors = CoincidentAnchors;
}

impl<R: RopeRows, U: TextUnit> CreateAnchor<AbsolutePosition<U>> for AnchoredSumTreeRope<R>
where
    TextMetadata: SizeIn<U>,
{
    fn try_create_anchor(
        &mut self,
        at: AbsolutePosition<U>,
        affinity: AnchorAffinity,
    ) -> Result<Anchor, AnchorCreationError> {
        self.try_create_anchor(at, affinity).map_err(Into::into)
    }

    fn create_anchor(&mut self, at: AbsolutePosition<U>, affinity: AnchorAffinity) -> Anchor {
        self.try_create_anchor(at, affinity)
            .expect("valid anchor position")
    }
}

impl<R: RopeRows, B: crate::model::TextPositionBatch> BatchCreateAnchors<B>
    for AnchoredSumTreeRope<R>
where
    Self: CreateAnchor<B::Member>,
{
}

impl<R: RopeRows, U: TextUnit> CreatePair<BoundsSpan<AbsolutePosition<U>>>
    for AnchoredSumTreeRope<R>
where
    TextMetadata: SizeIn<U>,
{
    fn try_create_pair(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
    ) -> Result<Pair, AnchorCreationError> {
        self.try_create_pair(span, affinity).map_err(Into::into)
    }

    fn create_pair(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
    ) -> Pair {
        self.try_create_pair(span, affinity)
            .expect("valid pair bounds")
    }
}

impl<R: RopeRows> DestroyAnchor for AnchoredSumTreeRope<R> {
    fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), DestroyAnchorError> {
        self.try_destroy_anchor(anchor).map_err(Into::into)
    }

    fn destroy_anchor(&mut self, anchor: Anchor) {
        self.try_destroy_anchor(anchor)
            .expect("live standalone anchor");
    }
}

impl<R: RopeRows> DestroyPair for AnchoredSumTreeRope<R> {
    fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), InvalidHandle> {
        self.try_destroy_pair(pair).map_err(|_| InvalidHandle)
    }

    fn destroy_pair(&mut self, pair: Pair) {
        self.try_destroy_pair(pair).expect("live pair");
    }
}

impl<R: RopeRows> PairAnchors for AnchoredSumTreeRope<R> {
    fn try_pair_anchors(&self, pair: Pair) -> Result<BoundsSpan<Anchor>, InvalidHandle> {
        self.pairs.get(pair.0.get()).cloned().ok_or(InvalidHandle)
    }

    fn pair_anchors(&self, pair: Pair) -> BoundsSpan<Anchor> {
        self.pairs[pair.0.get()].clone()
    }
}

impl<R: RopeRows> CoincidentAnchorAccess for AnchoredSumTreeRope<R> {
    fn try_coincident_anchors_of(
        &self,
        anchor: Anchor,
    ) -> Result<CoincidentAnchors, InvalidHandle> {
        Ok(CoincidentAnchors(
            self.try_resolve_anchor::<ByteUnit>(anchor)
                .map_err(|_| InvalidHandle)?
                .raw,
        ))
    }

    fn coincident_anchors_of(&self, anchor: Anchor) -> CoincidentAnchors {
        CoincidentAnchors(
            self.try_resolve_anchor::<ByteUnit>(anchor)
                .expect("live anchor")
                .raw,
        )
    }

    fn try_coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> Result<impl ExactSizeIterator<Item = Anchor> + '_, InvalidHandle> {
        if group.0 > self.size_in::<ByteUnit>().raw {
            return Err(InvalidHandle);
        }
        Ok(self.coincident_anchors(group))
    }

    fn coincident_anchors(
        &self,
        group: CoincidentAnchors,
    ) -> impl ExactSizeIterator<Item = Anchor> + '_ {
        let byte = group.0;
        let mut anchors = Vec::new();
        let mut prior = None;
        for right in [false, true] {
            if let Some((index, base)) = self.tree.locate(byte, right, Summary::size)
                && prior != Some(index)
            {
                let leaf = &self.slots[self.tree.get(index).slot];
                for entry in &leaf.entries {
                    if entry.position == byte - base {
                        anchors.push(entry.anchor);
                    }
                }
                prior = Some(index);
            }
        }
        anchors.into_iter()
    }

    fn try_anchor_pair(&self, anchor: Anchor) -> Result<Option<Pair>, InvalidHandle> {
        Ok(self.anchors.get(anchor.0.get()).ok_or(InvalidHandle)?.pair)
    }

    fn anchor_pair(&self, anchor: Anchor) -> Option<Pair> {
        self.anchors
            .get(anchor.0.get())
            .and_then(|entry| entry.pair)
    }
}

impl<R: RopeRows, U: TextUnit> PositionResolution<Anchor, U> for AnchoredSumTreeRope<R>
where
    TextMetadata: SizeIn<U>,
{
    fn try_resolve_position(&self, anchor: Anchor) -> Result<AbsolutePosition<U>, PositionError> {
        self.try_resolve_anchor(anchor).map_err(Into::into)
    }

    fn resolve_position(&self, anchor: Anchor) -> AbsolutePosition<U> {
        self.try_resolve_anchor(anchor).expect("live anchor")
    }
}

impl<R: RopeRows, U: TextUnit> SpanResolution<Pair, U> for AnchoredSumTreeRope<R>
where
    TextMetadata: SizeIn<U>,
{
    fn try_resolve_span(
        &self,
        pair: Pair,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let span = self.try_pair_anchors(pair)?;
        self.try_resolve_position_pair(span.start, span.end)
    }

    fn resolve_span(&self, pair: Pair) -> BoundsSpan<AbsolutePosition<U>> {
        let span = self.pair_anchors(pair);
        self.resolve_position_pair(span.start, span.end)
    }
}
