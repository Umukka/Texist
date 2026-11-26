use std::ops::Range;

use unyk::num::AdditiveIdentity;

use super::TextMetadata;
use crate::{
    fenwick::FenwickSummary,
    model::unit::TextUnit,
    sumtree::{DeltaSummary, SizeIn, Summary},
};

/// Additive coordinate metadata for rope chunks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkCounts<R = u32> {
    size: TextMetadata,
    row: R,
}

impl ChunkCounts<u32> {
    pub(in crate::backends) fn line_breaks(&self) -> u32 {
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

    pub(in crate::backends) fn replace_text(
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
        *self == <Self as AdditiveIdentity>::ZERO
    }
}

impl<R: RopeRows> FenwickSummary for ChunkCounts<R> {
    const ZERO: Self = <Self as AdditiveIdentity>::ZERO;

    fn checked_add(self, other: Self) -> Option<Self> {
        // Every component is bounded by the byte length.
        self.size.byte_units.checked_add(other.size.byte_units)?;
        Some(self.wrapping_add(other))
    }

    fn checked_sub(self, other: Self) -> Option<Self> {
        Some(Self {
            size: TextMetadata {
                byte_units: self.size.byte_units.checked_sub(other.size.byte_units)?,
                char_units: self.size.char_units.checked_sub(other.size.char_units)?,
                utf16_units: self.size.utf16_units.checked_sub(other.size.utf16_units)?,
            },
            row: self.row.checked_sub(other.row)?,
        })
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

mod sealed {
    pub trait Sealed {}
    impl Sealed for () {}
    impl Sealed for u32 {}
}

/// Line metadata policy for a rope. Use `()` for 1D or `u32` for 2D.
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
    #[doc(hidden)]
    fn checked_sub(self, other: Self) -> Option<Self>;
}

impl RopeRows for () {
    const ZERO: Self = ();
    fn from_text(_: &str) -> Self {}
    fn combine(self, _: Self) -> Self {}
    fn wrapping_add(self, _: Self) -> Self {}
    fn wrapping_sub(self, _: Self) -> Self {}
    fn checked_sub(self, _: Self) -> Option<Self> {
        Some(())
    }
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
    fn checked_sub(self, other: Self) -> Option<Self> {
        u32::checked_sub(self, other)
    }
}
