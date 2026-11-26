//! Anchor relocation rules shared by chunked and leaf-local storage.

use crate::model::anchor::{AnchorAffinity, AnchorDeleteBehaviour};

/// One chunk's part of a document edit, in its original local coordinates.
///
/// An endpoint inside the document selection can coincide with a physical
/// chunk seam. On that seam both affinities are covered. At a selection's
/// actual start only After is covered, and at its actual end only Before.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChunkEdit {
    pub(crate) start: u32,
    pub(crate) end: u32,
    pub(crate) inserted: u32,
    pub(crate) deleting: bool,
    pub(crate) starts_here: bool,
    pub(crate) ends_here: bool,
}

impl ChunkEdit {
    pub(crate) fn within(range: std::ops::Range<u32>, inserted: u32) -> Self {
        Self {
            start: range.start,
            end: range.end,
            inserted,
            deleting: !range.is_empty(),
            starts_here: true,
            ends_here: true,
        }
    }

    pub(crate) fn covers(self, position: u32, affinity: AnchorAffinity) -> bool {
        let before = affinity == AnchorAffinity::Before;
        self.deleting
            && (self.start..=self.end).contains(&position)
            && !(self.starts_here && position == self.start && before)
            && !(self.ends_here && position == self.end && !before)
    }

    /// New position of a retained anchor, or None if it must be destroyed.
    #[inline]
    pub(crate) fn relocate(
        self,
        position: u32,
        affinity: AnchorAffinity,
        behaviour: AnchorDeleteBehaviour,
    ) -> Option<u32> {
        let before = affinity == AnchorAffinity::Before;
        if self.covers(position, affinity) {
            return match behaviour {
                AnchorDeleteBehaviour::Destroy => None,
                AnchorDeleteBehaviour::Collapse => {
                    Some(self.start + if before { 0 } else { self.inserted })
                }
            };
        }
        if position < self.start || (position == self.start && before) {
            Some(position)
        } else {
            Some(position - (self.end - self.start) + self.inserted)
        }
    }
}
