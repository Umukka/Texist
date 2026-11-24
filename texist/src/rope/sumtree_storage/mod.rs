//! UTF-8 storage, edit planning, and coordinate lookup shared by sum tree ropes.

pub(in crate::rope) mod edit;
mod read;

use super::{sumtree_rope::MAX_LEAF_WEIGHT, text::TextMetadata};
use crate::{
    bst::SizeIn,
    model::unit::TextUnit,
    sumtree::{DeltaSummary, Segment, SumTree, Summary},
};
use edit::split_text;
use std::ops::Range;
use unyk::num::AdditiveIdentity;

/// Owned UTF-8 text in a standalone rope leaf.
pub(in crate::rope) struct RopeChunk {
    pub(in crate::rope) text: String,
}

impl AsRef<str> for RopeChunk {
    fn as_ref(&self) -> &str {
        self.text.as_str()
    }
}

impl Segment for RopeChunk {
    type Summary = ChunkCounts;

    fn summary(&self) -> ChunkCounts {
        ChunkCounts::from_text(self.as_ref())
    }
}

/// Additive metadata for sum tree rope chunks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkCounts {
    size: TextMetadata,
    row: u32,
}

impl ChunkCounts {
    pub(in crate::rope) fn line_breaks(&self) -> u32 {
        self.row
    }

    pub(in crate::rope) fn from_text(text: &str) -> Self {
        Self {
            size: TextMetadata::from_text(text),
            row: lf_count(text),
        }
    }

    fn wrapping_add(self, other: Self) -> Self {
        Self {
            size: TextMetadata {
                byte_units: self.size.byte_units.wrapping_add(other.size.byte_units),
                char_units: self.size.char_units.wrapping_add(other.size.char_units),
                utf16_units: self.size.utf16_units.wrapping_add(other.size.utf16_units),
            },
            row: self.row.wrapping_add(other.row),
        }
    }

    fn wrapping_sub(self, other: Self) -> Self {
        Self {
            size: TextMetadata {
                byte_units: self.size.byte_units.wrapping_sub(other.size.byte_units),
                char_units: self.size.char_units.wrapping_sub(other.size.char_units),
                utf16_units: self.size.utf16_units.wrapping_sub(other.size.utf16_units),
            },
            row: self.row.wrapping_sub(other.row),
        }
    }

    pub(in crate::rope) fn replace_text(
        text: &mut String,
        range: Range<u32>,
        inserted: &str,
    ) -> ChunkDelta {
        let range = range.start as usize..range.end as usize;
        let old = &text[range.clone()];
        let delta = ChunkDelta(Self::from_text(inserted).wrapping_sub(Self::from_text(old)));
        text.replace_range(range, inserted);
        delta
    }
}

impl AdditiveIdentity for ChunkCounts {
    const ZERO: Self = Self {
        size: TextMetadata::ZERO,
        row: 0,
    };

    fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl Summary for ChunkCounts {
    fn size(&self) -> u32 {
        self.size.byte_units
    }

    fn combine(&self, other: &Self) -> Self {
        Self {
            size: self.size.combine(&other.size),
            row: self
                .row
                .checked_add(other.row)
                .expect("line-break count overflow"),
        }
    }

    fn same_summary(&self, other: &Self) -> bool {
        self == other
    }
}

// Negative deltas use wrapping u32 components. Edit validation guarantees
// each resulting count is representable.
pub struct ChunkDelta(ChunkCounts);

impl std::ops::AddAssign for ChunkDelta {
    fn add_assign(&mut self, other: Self) {
        self.0 = self.0.wrapping_add(other.0);
    }
}

impl DeltaSummary for ChunkCounts {
    type Delta = ChunkDelta;

    fn delta(&self, other: &Self) -> ChunkDelta {
        ChunkDelta(self.wrapping_sub(*other))
    }

    fn apply_delta(&mut self, delta: &ChunkDelta) {
        *self = self.wrapping_add(delta.0);
    }
}

impl<U: TextUnit> SizeIn<U> for ChunkCounts
where
    TextMetadata: SizeIn<U>,
{
    fn size_in(&self) -> u32 {
        self.size.size_in()
    }
}

impl SumTree<RopeChunk> {
    /// Store the supplied text in balanced, UTF-8-aligned chunks.
    pub(in crate::rope) fn from_text(text: impl Into<String>) -> Self
    where
        Self: Sized,
    {
        let text = text.into();
        assert!(u32::try_from(text.len()).is_ok(), "text size overflow");
        Self::new(split_text(text, MAX_LEAF_WEIGHT))
    }
}

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>> SumTree<L> {
    #[inline(always)]
    pub(in crate::rope) fn chunk_count(&self) -> usize {
        self.leaf_count()
    }

    pub(in crate::rope) fn size_in<U: TextUnit>(&self) -> u32
    where
        TextMetadata: SizeIn<U>,
    {
        self.summary().size_in()
    }
}

fn lf_count(text: &str) -> u32 {
    memchr::memchr_iter(b'\n', text.as_bytes()).count() as u32
}
