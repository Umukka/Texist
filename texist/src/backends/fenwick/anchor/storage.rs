//! Packed APL entries and their stable slot lookup.

use super::EditError;
use crate::model::anchor::{AnchorAffinity, AnchorDeleteBehaviour};
use std::num::NonZeroU32;
use unyk::collections::{SlabPool, SmallVec};

const ANCHORS_PER_PAGE: usize = 256;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct LocalAnchor(NonZeroU32);

impl LocalAnchor {
    pub(super) const START_SENTINEL: Self = Self(NonZeroU32::new(u32::MAX - 1).unwrap());
    pub(super) const END_SENTINEL: Self = Self(NonZeroU32::MAX);

    fn slot(self) -> usize {
        self.0.get() as usize
    }
}

#[doc(hidden)]
pub struct PackedAnchors {
    pages: SmallVec<Vec<Entry>, 1>,
    slots: SlabPool<usize>,
    len: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub(super) position: u32,
    pub(super) anchor: LocalAnchor,
    pub(super) pair: Option<NonZeroU32>,
    pub(super) affinity: AnchorAffinity,
    pub(super) delete_behaviour: AnchorDeleteBehaviour,
}

impl PackedAnchors {
    pub(super) fn new() -> Self {
        Self {
            pages: SmallVec::new(),
            slots: SlabPool::new(),
            len: 0,
        }
    }

    pub(super) fn set_pair(&mut self, anchor: LocalAnchor, pair: NonZeroU32) {
        let index = self.slots[anchor.slot()];
        self.pages[index / ANCHORS_PER_PAGE][index % ANCHORS_PER_PAGE].pair = Some(pair);
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.pages[..self.len.div_ceil(ANCHORS_PER_PAGE)]
            .iter()
            .flatten()
    }

    fn entry_at(&self, index: usize) -> Option<&Entry> {
        self.pages
            .get(index / ANCHORS_PER_PAGE)?
            .get(index % ANCHORS_PER_PAGE)
    }

    pub(super) fn relocate(
        &mut self,
        mut relocate: impl FnMut(&Entry) -> Option<u32>,
        mut removed: impl FnMut(Entry) -> bool,
    ) {
        let mut page = 0;
        let mut local = 0;
        while page * ANCHORS_PER_PAGE < self.len {
            let entries = &mut self.pages[page];
            let mut covered = None;
            for entry in &mut entries[local..] {
                let Some(position) = relocate(entry) else {
                    covered = Some(*entry);
                    break;
                };
                if position != entry.position {
                    entry.position = position;
                }
                local += 1;
            }
            if let Some(entry) = covered {
                let reserve = removed(entry);
                self.remove_entry(entry.anchor, reserve);
            } else {
                page += 1;
                local = 0;
            }
        }
    }

    pub(super) fn entry(&self, anchor: LocalAnchor) -> Result<&Entry, EditError> {
        let &index = self
            .slots
            .get(anchor.slot())
            .ok_or(EditError::InvalidHandle)?;
        self.entry_at(index).ok_or(EditError::InvalidHandle)
    }

    pub(super) fn entry_mut(&mut self, anchor: LocalAnchor) -> Result<&mut Entry, EditError> {
        let &index = self
            .slots
            .get(anchor.slot())
            .ok_or(EditError::InvalidHandle)?;
        self.pages
            .get_mut(index / ANCHORS_PER_PAGE)
            .and_then(|page| page.get_mut(index % ANCHORS_PER_PAGE))
            .ok_or(EditError::InvalidHandle)
    }

    pub(super) fn release_reserved(&mut self, anchor: LocalAnchor) {
        debug_assert_eq!(self.slots[anchor.slot()], usize::MAX);
        self.slots.release_strict(anchor.slot());
    }

    pub(super) fn allocate(
        &mut self,
        position: u32,
        affinity: AnchorAffinity,
        delete_behaviour: AnchorDeleteBehaviour,
    ) -> LocalAnchor {
        let index = self.len;
        let page_index = index / ANCHORS_PER_PAGE;
        if page_index == self.pages.len() {
            self.pages.push(Vec::new());
        }
        let page = &mut self.pages[page_index];
        // Reserve before publishing the slot-to-entry mapping.
        page.reserve(1);
        let slot = self.slots.acquire(index);
        let id = u32::try_from(slot)
            .ok()
            .and_then(NonZeroU32::new)
            .filter(|id| id.get() < LocalAnchor::START_SENTINEL.0.get());
        let Some(id) = id else {
            self.slots.release_strict(slot);
            panic!("anchor ID exceeds the supported range");
        };
        let anchor = LocalAnchor(id);
        page.push(Entry {
            position,
            anchor,
            pair: None,
            affinity,
            delete_behaviour,
        });
        self.len += 1;
        anchor
    }

    pub(super) fn remove(&mut self, anchor: LocalAnchor) -> Entry {
        self.remove_entry(anchor, false)
    }

    // Keep a moved anchor's original ID reserved until its public handle is destroyed.
    fn remove_entry(&mut self, anchor: LocalAnchor, reserve: bool) -> Entry {
        let index = if reserve {
            std::mem::replace(&mut self.slots[anchor.slot()], usize::MAX)
        } else {
            self.slots.take_strict(anchor.slot())
        };
        let page = index / ANCHORS_PER_PAGE;
        let local = index % ANCHORS_PER_PAGE;
        self.len -= 1;
        let last_page = self.len / ANCHORS_PER_PAGE;
        if page == last_page {
            let removed = self.pages[page].swap_remove(local);
            if let Some(moved) = self.pages[page].get(local) {
                self.slots[moved.anchor.slot()] = index;
            }
            removed
        } else {
            // Keep every page before the last full. The moved anchor keeps
            // its slot ID even when its dense entry moves across pages.
            let moved = self.pages[last_page].pop().unwrap();
            self.slots[moved.anchor.slot()] = index;
            std::mem::replace(&mut self.pages[page][local], moved)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_coincident_anchors_spill_into_bounded_pages_and_keep_handles() {
        let mut anchors = PackedAnchors::new();
        let handles: Vec<_> = (0..(ANCHORS_PER_PAGE * 2 + 1))
            .map(|_| anchors.allocate(3, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy))
            .collect();

        assert_eq!(
            anchors.pages.iter().map(Vec::len).collect::<Vec<_>>(),
            [ANCHORS_PER_PAGE, ANCHORS_PER_PAGE, 1]
        );

        assert_eq!(anchors.remove(handles[0]).anchor, handles[0]);
        assert_eq!(anchors.pages[2].len(), 0);
        let last = *handles.last().unwrap();
        assert_eq!(anchors.entry(last).unwrap().position, 3);
        anchors.relocate(|entry| Some(entry.position + 2), |_| unreachable!());
        assert_eq!(anchors.entry(last).unwrap().position, 5);

        for &handle in &handles[1..] {
            assert_eq!(anchors.remove(handle).anchor, handle);
        }
        assert_eq!(anchors.pages.len(), 3);
        assert!(anchors.pages.iter().all(Vec::is_empty));
    }
}
