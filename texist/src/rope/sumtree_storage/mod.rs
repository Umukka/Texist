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
use std::{marker::PhantomData, ops::Range};
use unyk::num::AdditiveIdentity;

/// Owned UTF-8 text in a standalone rope leaf.
pub struct SumTreeSegment<R> {
    text: String,
    rows: PhantomData<R>,
}

impl<R> AsRef<str> for SumTreeSegment<R> {
    fn as_ref(&self) -> &str {
        self.text.as_str()
    }
}

impl<R> From<String> for SumTreeSegment<R> {
    fn from(text: String) -> Self {
        Self {
            text,
            rows: PhantomData,
        }
    }
}

impl<R> AsMut<String> for SumTreeSegment<R> {
    fn as_mut(&mut self) -> &mut String {
        &mut self.text
    }
}

impl<R: RopeRows> Segment for SumTreeSegment<R> {
    type Summary = ChunkCounts<R>;

    fn summary(&self) -> ChunkCounts<R> {
        ChunkCounts::from_text(self.as_ref())
    }
}

/// Additive metadata for sum tree rope chunks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkCounts<R = u32> {
    size: TextMetadata,
    row: R,
}

impl ChunkCounts<u32> {
    pub(in crate::rope) fn line_breaks(&self) -> u32 {
        self.row
    }
}

impl<R: RopeRows> ChunkCounts<R> {
    /// Measure text in bytes, Unicode scalar values, and UTF-16 code units.
    /// The 2D policy also counts LF line breaks.
    pub fn from_text(text: &str) -> Self {
        Self {
            size: TextMetadata::from_text(text),
            row: R::from_text(text),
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
    ) -> ChunkDelta<R> {
        let range = range.start as usize..range.end as usize;
        let old = &text[range.clone()];
        let delta = ChunkDelta(Self::from_text(inserted).wrapping_sub(Self::from_text(old)));
        text.replace_range(range, inserted);
        delta
    }
}

impl<R: RopeRows> AdditiveIdentity for ChunkCounts<R> {
    const ZERO: Self = Self {
        size: TextMetadata::ZERO,
        row: R::ZERO,
    };

    fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl<R: RopeRows> Summary for ChunkCounts<R> {
    fn size(&self) -> u32 {
        self.size.byte_units
    }

    fn combine(&self, other: &Self) -> Self {
        Self {
            size: self.size.combine(&other.size),
            row: self.row.combine(other.row),
        }
    }

    fn same_summary(&self, other: &Self) -> bool {
        self == other
    }
}

// Negative deltas use wrapping u32 components. Edit validation guarantees
// each resulting count is representable.
pub struct ChunkDelta<R>(ChunkCounts<R>);

impl<R: RopeRows> std::ops::AddAssign for ChunkDelta<R> {
    fn add_assign(&mut self, other: Self) {
        self.0 = self.0.wrapping_add(other.0);
    }
}

impl<R: RopeRows> DeltaSummary for ChunkCounts<R> {
    type Delta = ChunkDelta<R>;

    fn delta(&self, other: &Self) -> ChunkDelta<R> {
        ChunkDelta(self.wrapping_sub(*other))
    }

    fn apply_delta(&mut self, delta: &ChunkDelta<R>) {
        *self = self.wrapping_add(delta.0);
    }
}

impl<R: RopeRows, U: TextUnit> SizeIn<U> for ChunkCounts<R>
where
    TextMetadata: SizeIn<U>,
{
    fn size_in(&self) -> u32 {
        self.size.size_in()
    }
}

impl<R: RopeRows, L: Segment<Summary = ChunkCounts<R>> + From<String>> SumTree<L> {
    /// Store the supplied text in balanced, UTF-8-aligned chunks.
    pub(in crate::rope) fn from_text(text: impl Into<String>) -> Self
    where
        Self: Sized,
    {
        let text = text.into();
        assert!(u32::try_from(text.len()).is_ok(), "text size overflow");
        Self::new(
            split_text(text, MAX_LEAF_WEIGHT)
                .into_iter()
                .map(L::from)
                .collect(),
        )
    }
}

impl<R: RopeRows, L: Segment<Summary = ChunkCounts<R>> + AsRef<str>> SumTree<L> {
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

mod sealed {
    pub trait Sealed {}
    impl Sealed for () {}
    impl Sealed for u32 {}
}

/// Line metadata policy for a sum tree rope. Use `()` for 1D or `u32` for 2D.
pub trait RopeRows: sealed::Sealed + Copy + Eq {
    #[doc(hidden)]
    const ZERO: Self;
    #[doc(hidden)]
    fn from_text(text: &str) -> Self;
    #[doc(hidden)]
    fn combine(self, other: Self) -> Self;
    #[doc(hidden)]
    fn wrapping_add(self, other: Self) -> Self;
    #[doc(hidden)]
    fn wrapping_sub(self, other: Self) -> Self;
}

impl RopeRows for () {
    const ZERO: Self = ();
    fn from_text(_: &str) -> Self {}
    fn combine(self, _: Self) -> Self {}
    fn wrapping_add(self, _: Self) -> Self {}
    fn wrapping_sub(self, _: Self) -> Self {}
}

impl RopeRows for u32 {
    const ZERO: Self = 0;
    fn from_text(text: &str) -> Self {
        memchr::memchr_iter(b'\n', text.as_bytes()).count() as u32
    }
    fn combine(self, other: Self) -> Self {
        self.checked_add(other).expect("line-break count overflow")
    }
    fn wrapping_add(self, other: Self) -> Self {
        u32::wrapping_add(self, other)
    }
    fn wrapping_sub(self, other: Self) -> Self {
        u32::wrapping_sub(self, other)
    }
}
