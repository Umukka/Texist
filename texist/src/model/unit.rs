//! Byte, Unicode scalar, UTF-16 code-unit, and extended grapheme coordinates.

use unicode_segmentation::UnicodeSegmentation;

/// A unit value with conversion and reading operations over UTF-8 text.
///
/// Native positions count values of this unit. A UTF-16 read can select either
/// surrogate of a scalar, but that split cannot be represented as a UTF-8 byte
/// position. Grapheme positions require extended grapheme cluster boundaries.
pub trait TextUnit: Clone + Eq {
    /// The underlying value representation.
    type Raw: Clone + Eq;

    /// Wrap one raw unit value without changing its representation.
    fn from_raw(raw: Self::Raw) -> Self;

    /// Return the unit's underlying raw value.
    fn to_raw(self) -> Self::Raw;

    /// Convert to a valid UTF-8 split, including EOF.
    fn try_byte_position_in(s: &str, pos: u32) -> Option<u32>;

    /// Convert to a UTF-8 split, panicking on an invalid position.
    #[inline(always)]
    fn byte_position_in(s: &str, pos: u32) -> u32 {
        Self::try_byte_position_in(s, pos).expect("invalid text split position")
    }

    /// Read one unit at a byte position. Bytes may be read inside a scalar.
    fn try_new_at_byte_position_in(s: &str, pos: u32) -> Option<Self>;

    #[inline(always)]
    fn new_at_byte_position_in(s: &str, pos: u32) -> Self {
        Self::try_new_at_byte_position_in(s, pos).expect("invalid byte read position")
    }

    /// Read one native unit, including either half of a UTF-16 surrogate pair.
    fn try_new_at_native_position_in(s: &str, pos: u32) -> Option<Self>;

    /// Measure UTF-8 text in this coordinate unit, returning `None` on overflow.
    /// Custom units must implement this to convert between text and structural edits.
    fn try_measure_str(s: &str) -> Option<u32>;

    #[inline(always)]
    fn new_at_native_position_in(s: &str, pos: u32) -> Self {
        Self::try_new_at_native_position_in(s, pos).expect("invalid native read position")
    }
}

/// One byte value, with coordinates measured in UTF-8 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct ByteUnit(u8);

/// One UTF-16 code unit, which may be one half of a surrogate pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Utf16Unit(u16);

/// One Unicode scalar value, with coordinates measured in scalar counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct CharUnit(char);

macro_rules! impl_coordinate_constructors {
    ($unit:ty) => {
        impl $unit {
            /// Construct an absolute coordinate in this unit.
            #[inline(always)]
            pub const fn position(raw: u32) -> super::AbsolutePosition<Self> {
                super::AbsolutePosition::new(raw)
            }

            /// Construct a signed displacement in this unit.
            #[inline(always)]
            pub const fn offset(raw: i32) -> super::TextOffset<Self> {
                super::TextOffset::new(raw)
            }

            /// Construct an unsigned length in this unit.
            #[inline(always)]
            pub const fn size(raw: u32) -> super::TextSize<Self> {
                super::TextSize::new(raw)
            }
        }
    };
}

impl_coordinate_constructors!(ByteUnit);
impl_coordinate_constructors!(Utf16Unit);
impl_coordinate_constructors!(CharUnit);
impl_coordinate_constructors!(GraphemeUnit);

impl TextUnit for ByteUnit {
    /// The underlying byte, scalar, or UTF-16 value representation.
    type Raw = u8;

    /// Wrap one raw unit value without changing its representation.
    #[inline]
    fn from_raw(raw: Self::Raw) -> Self {
        Self(raw)
    }

    /// Return the unit's underlying raw value.
    #[inline]
    fn to_raw(self) -> Self::Raw {
        self.0
    }

    #[inline]
    fn try_byte_position_in(s: &str, pos: u32) -> Option<u32> {
        s.is_char_boundary(pos as usize).then_some(pos)
    }

    #[inline]
    fn try_new_at_byte_position_in(s: &str, pos: u32) -> Option<Self> {
        s.as_bytes().get(pos as usize).copied().map(Self)
    }

    #[inline]
    fn try_new_at_native_position_in(s: &str, pos: u32) -> Option<Self> {
        Self::try_new_at_byte_position_in(s, pos)
    }

    #[inline]
    fn try_measure_str(s: &str) -> Option<u32> {
        u32::try_from(s.len()).ok()
    }
}

impl TextUnit for Utf16Unit {
    /// The underlying byte, scalar, or UTF-16 value representation.
    type Raw = u16;

    /// Wrap one raw unit value without changing its representation.
    #[inline]
    fn from_raw(raw: Self::Raw) -> Self {
        Self(raw)
    }

    /// Return the unit's underlying raw value.
    #[inline]
    fn to_raw(self) -> Self::Raw {
        self.0
    }

    fn try_byte_position_in(s: &str, pos: u32) -> Option<u32> {
        let mut remaining = pos;
        for (byte, ch) in s.char_indices() {
            if remaining == 0 {
                return u32::try_from(byte).ok();
            }
            remaining = remaining.checked_sub(ch.len_utf16() as u32)?;
        }
        if remaining == 0 {
            u32::try_from(s.len()).ok()
        } else {
            None
        }
    }

    fn try_new_at_byte_position_in(s: &str, pos: u32) -> Option<Self> {
        let ch = s.get(pos as usize..)?.chars().next()?;
        let mut buf = [0; 2];
        Some(Self(ch.encode_utf16(&mut buf)[0]))
    }

    fn try_new_at_native_position_in(s: &str, mut pos: u32) -> Option<Self> {
        for ch in s.chars() {
            let width = ch.len_utf16() as u32;
            if pos < width {
                let mut buf = [0; 2];
                return Some(Self(ch.encode_utf16(&mut buf)[pos as usize]));
            }
            pos -= width;
        }
        None
    }

    fn try_measure_str(s: &str) -> Option<u32> {
        let scalars = str_indices::chars::count(s);
        let astral = str_indices::utf16::count_surrogates(s);
        u32::try_from(scalars.checked_add(astral)?).ok()
    }
}

impl TextUnit for CharUnit {
    /// The underlying byte, scalar, or UTF-16 value representation.
    type Raw = char;

    /// Wrap one raw unit value without changing its representation.
    #[inline]
    fn from_raw(raw: Self::Raw) -> Self {
        Self(raw)
    }

    /// Return the unit's underlying raw value.
    #[inline]
    fn to_raw(self) -> Self::Raw {
        self.0
    }

    fn try_byte_position_in(s: &str, pos: u32) -> Option<u32> {
        if pos == 0 {
            return Some(0);
        }
        let pos = pos as usize;
        if pos > s.len() {
            return None;
        }
        let byte = str_indices::chars::to_byte_idx(s, pos);
        // The helper clamps overflowing indices to EOF. Distinguish those
        // indices from the exact end boundary.
        if byte == s.len() && pos != s.chars().count() {
            return None;
        }
        u32::try_from(byte).ok()
    }

    #[inline]
    fn try_new_at_byte_position_in(s: &str, pos: u32) -> Option<Self> {
        s.get(pos as usize..)?.chars().next().map(Self)
    }

    #[inline]
    fn try_new_at_native_position_in(s: &str, pos: u32) -> Option<Self> {
        s.chars().nth(pos as usize).map(Self)
    }

    fn try_measure_str(s: &str) -> Option<u32> {
        u32::try_from(str_indices::chars::count(s)).ok()
    }
}

/// One extended grapheme cluster, with coordinates measured in cluster counts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct GraphemeUnit(Box<str>);

impl GraphemeUnit {
    /// Borrow the cluster's UTF-8 text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Own a string containing exactly one extended grapheme cluster.
    pub fn try_from_str(text: &str) -> Option<Self> {
        let mut clusters = text.graphemes(true);
        let cluster = clusters.next()?;
        (cluster.len() == text.len()).then(|| Self(cluster.into()))
    }

    pub(crate) fn from_cluster(cluster: Box<str>) -> Self {
        Self(cluster)
    }
}

impl AsRef<str> for GraphemeUnit {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl TextUnit for GraphemeUnit {
    type Raw = Box<str>;

    /// Wrap one cluster. Panics if the string is empty or contains multiple clusters.
    fn from_raw(raw: Self::Raw) -> Self {
        assert_eq!(
            raw.graphemes(true).next().map(str::len),
            Some(raw.len()),
            "expected one extended grapheme cluster",
        );
        Self(raw)
    }

    fn to_raw(self) -> Self::Raw {
        self.0
    }

    fn try_byte_position_in(s: &str, pos: u32) -> Option<u32> {
        s.grapheme_indices(true)
            .map(|(byte, _)| byte)
            .chain(std::iter::once(s.len()))
            .nth(pos as usize)
            .and_then(|byte| u32::try_from(byte).ok())
    }

    fn try_new_at_byte_position_in(s: &str, pos: u32) -> Option<Self> {
        let (byte, cluster) = s
            .grapheme_indices(true)
            .find(|(byte, _)| *byte >= pos as usize)?;
        (byte == pos as usize).then(|| Self(cluster.into()))
    }

    fn try_new_at_native_position_in(s: &str, pos: u32) -> Option<Self> {
        s.graphemes(true)
            .nth(pos as usize)
            .map(|cluster| Self(cluster.into()))
    }

    fn try_measure_str(s: &str) -> Option<u32> {
        u32::try_from(s.graphemes(true).count()).ok()
    }
}
