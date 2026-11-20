//! Packed APL entries and their stable slot lookup.

use super::EditError;
use crate::model::anchor::AnchorAffinity;
use std::num::NonZeroU32;
use unyk::collections::SlabPool;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct LocalAnchor(NonZeroU32);

impl LocalAnchor {
    pub(super) const START_SENTINEL: Self = Self(NonZeroU32::new(u32::MAX - 1).unwrap());
    pub(super) const END_SENTINEL: Self = Self(NonZeroU32::MAX);

    fn slot(self) -> usize {
        self.0.get() as usize
    }
}

pub(super) struct PackedAnchors {
    entries: Vec<Entry>,
    slots: SlabPool<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub(super) position: u32,
    pub(super) anchor: LocalAnchor,
    pub(super) pair: Option<NonZeroU32>,
    pub(super) affinity: AnchorAffinity,
}

impl PackedAnchors {
    pub(super) fn new() -> Self {
        Self {
            entries: Vec::new(),
            slots: SlabPool::new(),
        }
    }

    pub(super) fn set_pair(&mut self, anchor: LocalAnchor, pair: NonZeroU32) {
        self.entries[self.slots[anchor.slot()]].pair = Some(pair);
    }

    pub(super) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(super) fn relocate(
        &mut self,
        mut relocate: impl FnMut(u32, AnchorAffinity) -> Option<u32>,
        mut removed: impl FnMut(Entry),
    ) {
        let mut i = 0;
        while let Some(entry) = self.entries.get_mut(i) {
            if let Some(position) = relocate(entry.position, entry.affinity) {
                entry.position = position;
                i += 1;
            } else {
                let anchor = entry.anchor;
                removed(self.remove(anchor));
            }
        }
    }

    pub(super) fn entry(&self, anchor: LocalAnchor) -> Result<&Entry, EditError> {
        let &index = self
            .slots
            .get(anchor.slot())
            .ok_or(EditError::InvalidHandle)?;
        // SAFETY: Each occupied slot points to its dense entry. Removal repairs
        // the mapping of the entry swapped into the gap before returning.
        Ok(unsafe { self.entries.get_unchecked(index) })
    }

    pub(super) fn allocate(&mut self, position: u32, affinity: AnchorAffinity) -> LocalAnchor {
        // Reserve before publishing the slot-to-entry mapping.
        self.entries.reserve(1);
        let slot = self.slots.acquire(self.entries.len());
        let id = u32::try_from(slot)
            .ok()
            .and_then(NonZeroU32::new)
            .filter(|id| id.get() < LocalAnchor::START_SENTINEL.0.get());
        let Some(id) = id else {
            self.slots.release_strict(slot);
            panic!("anchor ID exceeds the supported range");
        };
        let anchor = LocalAnchor(id);
        self.entries.push(Entry {
            position,
            anchor,
            pair: None,
            affinity,
        });
        anchor
    }

    pub(super) fn remove(&mut self, anchor: LocalAnchor) -> Entry {
        let index = self.slots.take_strict(anchor.slot());
        let removed = self.entries.swap_remove(index);
        if let Some(moved) = self.entries.get(index) {
            // SAFETY: A dense entry owns its occupied handle.
            *unsafe { self.slots.get_unchecked_mut(moved.anchor.slot()) } = index;
        }
        removed
    }
}
