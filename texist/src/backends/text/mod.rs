//! UTF-8 measurements shared by the rope implementations.

mod counts;

use crate::{
    model::unit::{ByteUnit, CharUnit, TextUnit, Utf16Unit},
    sumtree::{SizeIn, Summary},
};
pub use counts::{ChunkCounts, ChunkDelta, RopeRows};
use unyk::num::AdditiveIdentity;

/// Count LF bytes before a coordinate measured in U. A coordinate inside a
/// multi-unit scalar is treated as preceding that scalar; this cannot change
/// the count because LF is a one-byte ASCII scalar.
pub(crate) fn line_breaks_before<U: TextUnit>(text: &str, position: u32) -> u32 {
    // Fast path for valid split positions. Keep the original fallback for
    // native coordinates inside a scalar and for custom TextUnit semantics.
    if let Some(byte) = U::try_byte_position_in(text, position) {
        return memchr::memchr_iter(b'\n', &text.as_bytes()[..byte as usize]).count() as u32;
    }
    let mut units = 0_u32;
    let mut line_breaks = 0_u32;
    for ch in text.chars() {
        if units >= position {
            break;
        }
        let mut encoded = [0; 4];
        let width = U::try_measure_str(ch.encode_utf8(&mut encoded)).unwrap();
        if units + width > position {
            break;
        }
        units += width;
        if ch == '\n' {
            line_breaks += 1;
        }
    }
    line_breaks
}

/// Lengths of the same text in bytes, UTF-16 code units, and Unicode scalars.
///
/// These are coordinate counts; they do not store character data or grapheme widths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextMetadata {
    /// Number of UTF-8 bytes.
    pub byte_units: u32,
    /// Number of UTF-16 code units; an astral scalar contributes two.
    pub utf16_units: u32,
    /// Number of Unicode scalar values, independent of grapheme clustering.
    pub char_units: u32,
}

impl TextMetadata {
    /// Measure UTF-8 text, rejecting lengths that exceed the u32 coordinate space.
    pub fn from_text(text: &str) -> Self {
        let byte_units = u32::try_from(text.len()).expect("text size overflow");
        let (char_units, astral) = if text.len() >= 64 {
            (
                str_indices::chars::count(text) as u32,
                str_indices::utf16::count_surrogates(text) as u32,
            )
        } else {
            let mut char_units = 0;
            let mut astral = 0;
            for &byte in text.as_bytes() {
                char_units += u32::from(byte & 0xc0 != 0x80);
                astral += u32::from(byte >= 0xf0);
            }
            (char_units, astral)
        };
        let utf16_units = char_units + astral;
        Self {
            byte_units,
            utf16_units,
            char_units,
        }
    }
}

impl AdditiveIdentity for TextMetadata {
    /// Metadata for empty text, the identity of ordered summary composition.
    const ZERO: Self = Self {
        byte_units: 0,
        utf16_units: 0,
        char_units: 0,
    };

    /// Test whether all summary components represent the additive identity.
    fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl Summary for TextMetadata {
    #[inline]
    fn same_summary(&self, other: &Self) -> bool {
        self == other
    }

    /// Return canonical byte length.
    fn size(&self) -> u32 {
        self.byte_units
    }

    /// Compose summaries in left-to-right text order without inspecting the represented text.
    fn combine(&self, other: &Self) -> Self {
        Self {
            byte_units: self
                .byte_units
                .checked_add(other.byte_units)
                .expect("text size overflow"),
            utf16_units: self
                .utf16_units
                .checked_add(other.utf16_units)
                .expect("text size overflow"),
            char_units: self
                .char_units
                .checked_add(other.char_units)
                .expect("text size overflow"),
        }
    }
}

macro_rules! unit_size {
    ($unit:ty, $field:ident) => {
        impl SizeIn<$unit> for TextMetadata {
            fn size_in(&self) -> u32 {
                self.$field
            }
        }
    };
}

unit_size!(ByteUnit, byte_units);
unit_size!(CharUnit, char_units);
unit_size!(Utf16Unit, utf16_units);

pub(super) fn split_at_bytes<T>(
    text: &str,
    cuts: &[u32],
    mut make: impl FnMut(&str) -> T,
) -> Vec<T> {
    let mut pieces = Vec::with_capacity(cuts.len() + 1);
    let mut start = 0;
    for end in cuts
        .iter()
        .map(|&cut| cut as usize)
        .chain(std::iter::once(text.len()))
    {
        pieces.push(make(&text[start..end]));
        start = end;
    }
    pieces
}

pub(in crate::backends) fn split_text(text: String, max_leaf_bytes: usize) -> Vec<String> {
    if text.len() <= max_leaf_bytes {
        return vec![text];
    }
    let cuts = crate::sumtree::split_offsets(text.len() as u32, max_leaf_bytes as u32, |cut| {
        text.floor_char_boundary(cut as usize) as u32
    });
    split_at_bytes(&text, &cuts, str::to_owned)
}
