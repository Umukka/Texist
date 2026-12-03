//! Anchor handles and coordinate lookup.

use super::{
    Anchor, AnchorEntry, AnchoredAdaptiveSumTree, CoincidentAnchors, LeafAnchor,
    SumTreeAnchorSegment,
};
use crate::{
    backends::BackendEditError as EditError,
    model::{
        AbsolutePosition, AnchorCreationError, BoundsSpan, DestroyAnchorError, Extent,
        InvalidHandle, PositionError, TextLength, TextOffset, TextPosition,
        anchor::{
            AnchorAffinity, AnchorDeleteBehaviour, AnchorHandle, AnchorModel, BatchCreateAnchors,
            CoincidentAnchorAccess, CreateAnchor, DestroyAnchor, MoveAnchorBy, MoveAnchorByError,
            MoveAnchorTo, MoveAnchorToError, PositionResolution, SpanResolution,
        },
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{LeafIndex, Segment, SizeIn, Summary},
};
use std::num::NonZeroUsize;

impl<S: Segment> AnchoredAdaptiveSumTree<S> {
    pub fn try_create_anchor<U: TextUnit>(
        &mut self,
        at: AbsolutePosition<U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, EditError>
    where
        S: SumTreeAnchorSegment<U>,
        S::Summary: SizeIn<U>,
    {
        let at = self.leaf_byte_position(at, affinity == AnchorAffinity::After)?;
        Ok(self.create_in_leaf(at, affinity, delete_behaviour))
    }

    fn leaf_byte_position<U: TextUnit>(
        &self,
        at: AbsolutePosition<U>,
        prefer_right: bool,
    ) -> Result<(LeafIndex, u32), EditError>
    where
        S: SumTreeAnchorSegment<U>,
        S::Summary: SizeIn<U>,
    {
        let (leaf, prefix) = self
            .tree
            .locate(at.raw, prefer_right, SizeIn::<U>::size_in)
            .ok_or(EditError::OutOfBounds)?;
        let byte = self
            .tree
            .get(leaf)
            .segment
            .byte_at(at.raw - prefix)
            .ok_or(EditError::InvalidSplit)?;
        Ok((leaf, byte))
    }

    fn create_in_leaf(
        &mut self,
        (index, byte): (LeafIndex, u32),
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        self.has_collapsing_anchors |= delete_behaviour == AnchorDeleteBehaviour::Collapse;
        let slot = self.tree.get(index).slot;
        let entries = &mut self.slots[slot].entries;
        entries.reserve(1);
        let id = self.anchors.acquire(AnchorEntry {
            slot,
            dense: entries.len(),
        });
        let anchor = Anchor(NonZeroUsize::new(id).expect("public anchor slot"));
        entries.push(LeafAnchor {
            delete_behaviour,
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
        S: SumTreeAnchorSegment<U>,
        S::Summary: SizeIn<U>,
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
                    prefix
                        + self
                            .tree
                            .get(index)
                            .segment
                            .units_at_byte(local)
                            .ok_or(EditError::InvalidSplit)?,
                ))
            }
        }
    }

    pub fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), EditError> {
        self.anchors
            .get(anchor.0.get())
            .ok_or(EditError::InvalidHandle)?;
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
}

impl<S: Segment> AnchorModel for AnchoredAdaptiveSumTree<S> {
    type Anchor = Anchor;
    type CoincidentAnchors = CoincidentAnchors;
}

impl<S: Segment, U: TextUnit> MoveAnchorTo<AbsolutePosition<U>> for AnchoredAdaptiveSumTree<S>
where
    S: SumTreeAnchorSegment<U>,
    S::Summary: SizeIn<U>,
{
    fn try_move_anchor_to(
        &mut self,
        handle: Anchor,
        target: AbsolutePosition<U>,
    ) -> Result<(), MoveAnchorToError> {
        if matches!(handle, Anchor::START_SENTINEL | Anchor::END_SENTINEL) {
            return Err(MoveAnchorToError::Sentinel);
        }
        let location = self
            .anchors
            .get(handle.0.get())
            .ok_or(MoveAnchorToError::InvalidHandle)?;
        let (source, dense) = (location.slot, location.dense);
        let affinity = self.slots[source].entries[dense].affinity;
        let (index, byte) = self
            .leaf_byte_position(target, affinity == AnchorAffinity::After)
            .map_err(|error| MoveAnchorToError::Target(error.into()))?;
        let destination = self.tree.get(index).slot;
        if source == destination {
            self.slots[source].entries[dense].position = byte;
            return Ok(());
        }

        self.slots[destination].entries.reserve(1);
        let mut entry = self.slots[source].swap_remove(dense, &mut self.anchors);
        entry.position = byte;
        let entries = &mut self.slots[destination].entries;
        self.anchors[handle.0.get()] = AnchorEntry {
            slot: destination,
            dense: entries.len(),
        };
        entries.push(entry);
        Ok(())
    }
}

impl<S: SumTreeAnchorSegment<ByteUnit>> MoveAnchorTo<Anchor> for AnchoredAdaptiveSumTree<S>
where
    S::Summary: SizeIn<ByteUnit>,
{
    fn try_move_anchor_to(
        &mut self,
        handle: Anchor,
        target: Anchor,
    ) -> Result<(), MoveAnchorToError> {
        let target = self
            .try_resolve_position(target)
            .map_err(MoveAnchorToError::Target)?;
        self.try_move_anchor_to(handle, target)
    }
}

impl<S: Segment, P: TextPosition, U: TextUnit> MoveAnchorTo<Extent<P, U>>
    for AnchoredAdaptiveSumTree<S>
where
    Self: AnchorModel<Anchor = Anchor> + PositionResolution<P, U> + MoveAnchorTo<AbsolutePosition<U>>,
{
    fn try_move_anchor_to(
        &mut self,
        handle: Anchor,
        target: Extent<P, U>,
    ) -> Result<(), MoveAnchorToError> {
        let base = self
            .try_resolve_position(target.base)
            .map_err(MoveAnchorToError::Target)?;
        let target = base
            .checked_shift(target.offset)
            .ok_or(MoveAnchorToError::Target(PositionError::OutOfBounds))?;
        self.try_move_anchor_to(handle, target)
    }
}

impl<S: Segment, U: TextUnit> MoveAnchorBy<U> for AnchoredAdaptiveSumTree<S>
where
    Self: AnchorModel<Anchor = Anchor>
        + PositionResolution<Anchor, U>
        + TextLength<U>
        + MoveAnchorTo<AbsolutePosition<U>>,
{
    fn try_move_anchor_by(
        &mut self,
        handle: Anchor,
        offset: TextOffset<U>,
    ) -> Result<(), MoveAnchorByError> {
        if matches!(handle, Anchor::START_SENTINEL | Anchor::END_SENTINEL) {
            return Err(MoveAnchorByError::Sentinel);
        }
        let at = self.try_resolve_position(handle)?;
        let size = TextLength::<U>::size_in(self).raw;
        let target = AbsolutePosition::<U>::new(at.raw.saturating_add_signed(offset.raw).min(size));
        Ok(self.try_move_anchor_to(handle, target)?)
    }
}

impl<S: Segment, U: TextUnit> CreateAnchor<AbsolutePosition<U>> for AnchoredAdaptiveSumTree<S>
where
    S: SumTreeAnchorSegment<U>,
    S::Summary: SizeIn<U>,
{
    fn try_create_anchor(
        &mut self,
        at: AbsolutePosition<U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Result<Anchor, AnchorCreationError> {
        self.try_create_anchor(at, affinity, delete_behaviour)
            .map_err(Into::into)
    }

    fn create_anchor(
        &mut self,
        at: AbsolutePosition<U>,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> Anchor {
        self.try_create_anchor(at, affinity, delete_behaviour)
            .expect("valid anchor position")
    }
}

impl<S: Segment, B: crate::model::TextPositionBatch> BatchCreateAnchors<B>
    for AnchoredAdaptiveSumTree<S>
where
    Self: CreateAnchor<B::Member>,
{
}

impl<S: Segment> DestroyAnchor for AnchoredAdaptiveSumTree<S> {
    fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), DestroyAnchorError> {
        self.try_destroy_anchor(anchor).map_err(Into::into)
    }

    fn destroy_anchor(&mut self, anchor: Anchor) {
        self.try_destroy_anchor(anchor)
            .expect("live standalone anchor");
    }
}

impl<S: SumTreeAnchorSegment<ByteUnit>> CoincidentAnchorAccess for AnchoredAdaptiveSumTree<S>
where
    S::Summary: SizeIn<ByteUnit>,
{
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
}

impl<S: Segment, U: TextUnit> PositionResolution<Anchor, U> for AnchoredAdaptiveSumTree<S>
where
    S: SumTreeAnchorSegment<U>,
    S::Summary: SizeIn<U>,
{
    fn try_resolve_position(&self, anchor: Anchor) -> Result<AbsolutePosition<U>, PositionError> {
        self.try_resolve_anchor(anchor).map_err(Into::into)
    }

    fn resolve_position(&self, anchor: Anchor) -> AbsolutePosition<U> {
        self.try_resolve_anchor(anchor).expect("live anchor")
    }
}

impl<S: Segment, P: TextPosition, U: TextUnit> SpanResolution<BoundsSpan<P>, U>
    for AnchoredAdaptiveSumTree<S>
where
    Self: PositionResolution<P, U>,
{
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
