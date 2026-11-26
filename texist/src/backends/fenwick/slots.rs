//! Storage for fixed-identity chunks with per-slot metadata.

use std::ops::Range;

use crate::{
    fenwick::{FenwickChunk, FenwickSummary, FenwickTree},
    sumtree::{FixedSumTree, Segment, Summary},
};
use unyk::{collections::SmallVec, num::AdditiveIdentity};

use super::payloads::{FenwickPayload, Payloads, initial_parts, replace_parts};

/// Shared storage operations for the built-in fixed chunk layouts.
#[doc(hidden)]
pub trait SlotStorage<C: FenwickPayload, M>: Sized {
    fn new(chunks: impl IntoIterator<Item = C>, metadata: impl FnMut() -> M) -> Self;
    fn len(&self) -> usize;
    fn parts(&self, index: usize) -> Option<&[C]>;
    fn metadata(&self, index: usize) -> Option<&M>;
    fn metadata_mut(&mut self, index: usize) -> &mut M;
    fn summary(&self, index: usize) -> C::Summary;
    fn prefix(&self, index: usize) -> C::Summary;
    fn locate(&self, at: u32, strict: bool, measure: impl Fn(&C::Summary) -> u32) -> (usize, u32);
    fn locate_with_prefix(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&C::Summary) -> u32,
    ) -> (usize, C::Summary);
    fn update(&mut self, index: usize, edit: impl FnOnce(&mut SmallVec<C, 1>, &mut C::Summary));

    fn replace(&mut self, index: usize, range: Range<u32>, replacement: Option<&C>) {
        self.update(index, |parts, summary| {
            replace_parts(parts, summary, range, replacement)
        });
    }
}

struct FenwickSlot<C: FenwickPayload, M> {
    payloads: Payloads<C>,
    metadata: M,
}

impl<C: FenwickPayload, M> FenwickChunk for FenwickSlot<C, M> {
    type Summary = C::Summary;

    fn summary(&self) -> C::Summary {
        self.payloads.summary()
    }
}

#[doc(hidden)]
pub struct FenwickSlots<C: FenwickPayload, M>(FenwickTree<FenwickSlot<C, M>>);

impl<C: FenwickPayload, M> SlotStorage<C, M> for FenwickSlots<C, M> {
    fn new(chunks: impl IntoIterator<Item = C>, mut metadata: impl FnMut() -> M) -> Self {
        Self(FenwickTree::new(
            chunks
                .into_iter()
                .map(|chunk| FenwickSlot {
                    payloads: Payloads::new(chunk),
                    metadata: metadata(),
                })
                .collect::<Vec<_>>(),
        ))
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn parts(&self, index: usize) -> Option<&[C]> {
        self.0.get(index).map(|slot| slot.payloads.parts())
    }

    fn metadata(&self, index: usize) -> Option<&M> {
        self.0.get(index).map(|slot| &slot.metadata)
    }

    fn metadata_mut(&mut self, index: usize) -> &mut M {
        &mut self.0.chunks_mut()[index - 1].metadata
    }

    fn summary(&self, index: usize) -> C::Summary {
        self.0.get(index).expect("valid chunk").summary()
    }

    fn prefix(&self, index: usize) -> C::Summary {
        self.0.prefix(index)
    }

    fn locate(&self, at: u32, strict: bool, measure: impl Fn(&C::Summary) -> u32) -> (usize, u32) {
        self.0.locate_by(at, strict, measure)
    }

    fn locate_with_prefix(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&C::Summary) -> u32,
    ) -> (usize, C::Summary) {
        self.0.locate_with_prefix(at, strict, measure)
    }

    fn update(&mut self, index: usize, edit: impl FnOnce(&mut SmallVec<C, 1>, &mut C::Summary)) {
        self.0
            .update_prevalidated(index, |slot| slot.payloads.update(edit));
    }
}

/// Adapts a fixed chunk's additive metadata to an ordered SumTree summary.
pub struct SlotSummary<C: FenwickPayload>(pub(super) C::Summary);

impl<C: FenwickPayload> SlotSummary<C> {
    /// Measure a chunk for use as a segment in an anchored fixed SumTree.
    pub fn from_chunk(chunk: &C) -> Self {
        Self(chunk.summary())
    }
}

impl<C: FenwickPayload> Clone for SlotSummary<C> {
    fn clone(&self) -> Self {
        Self(self.0)
    }
}

impl<C: FenwickPayload> AdditiveIdentity for SlotSummary<C> {
    const ZERO: Self = Self(C::Summary::ZERO);

    fn is_zero(&self) -> bool {
        self.0 == C::Summary::ZERO
    }
}

impl<C: FenwickPayload> Summary for SlotSummary<C> {
    fn size(&self) -> u32 {
        C::byte_count(&self.0)
    }

    fn combine(&self, other: &Self) -> Self {
        Self(self.0.checked_add(other.0).expect("chunk summary overflow"))
    }

    fn same_summary(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

#[doc(hidden)]
pub struct SumTreeSlots<C: Segment, M>(FixedSumTree<C, M>);

impl<C, M> SlotStorage<C, M> for SumTreeSlots<C, M>
where
    C: FenwickPayload + Segment<Summary = SlotSummary<C>>,
{
    fn new(chunks: impl IntoIterator<Item = C>, mut metadata: impl FnMut() -> M) -> Self {
        Self(FixedSumTree::with_slots(
            chunks
                .into_iter()
                .map(|chunk| (initial_parts(chunk), metadata())),
        ))
    }

    fn len(&self) -> usize {
        self.0.slot_count()
    }

    fn parts(&self, index: usize) -> Option<&[C]> {
        let slot = index.checked_sub(1)?;
        (slot < self.len()).then(|| self.0.segments(slot))
    }

    fn metadata(&self, index: usize) -> Option<&M> {
        self.0.metadata(index.checked_sub(1)?)
    }

    fn metadata_mut(&mut self, index: usize) -> &mut M {
        self.0.metadata_mut(index - 1)
    }

    fn summary(&self, index: usize) -> <C as FenwickChunk>::Summary {
        self.0.leaf_summary(index - 1).0
    }

    fn prefix(&self, index: usize) -> <C as FenwickChunk>::Summary {
        self.0.prefix(index).0
    }

    fn locate(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&<C as FenwickChunk>::Summary) -> u32,
    ) -> (usize, u32) {
        match self.0.locate(at, strict, |summary| measure(&summary.0)) {
            Some((slot, base)) => (slot + 1, base),
            None => (self.len(), measure(&self.prefix(self.len() - 1))),
        }
    }

    fn locate_with_prefix(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&<C as FenwickChunk>::Summary) -> u32,
    ) -> (usize, <C as FenwickChunk>::Summary) {
        match self
            .0
            .locate_with_prefix(at, strict, |summary| measure(&summary.0))
        {
            Some((slot, prefix)) => (slot + 1, prefix.0),
            None => (self.len(), self.prefix(self.len() - 1)),
        }
    }

    fn update(
        &mut self,
        index: usize,
        edit: impl FnOnce(&mut SmallVec<C, 1>, &mut <C as FenwickChunk>::Summary),
    ) {
        self.0.update_with_summary(index - 1, |parts, previous| {
            let mut summary = previous.0;
            edit(parts, &mut summary);
            ((), SlotSummary(summary))
        });
    }
}
