//! Byte, Unicode scalar, and UTF-16 code-unit values and coordinate conversion.
//!
//! Character counts are scalar-value counts, not grapheme counts. A UTF-16 unit
//! read can address either surrogate; conversion to a UTF-8 byte boundary cannot
//! represent the middle of a surrogate pair.

/// A unit value with conversion and reading operations over UTF-8 text.
///
/// Native positions count values of this unit. Byte conversion can represent only
/// UTF-8 scalar boundaries; native UTF-16 unit reads can address individual surrogates.
pub trait TextUnit: Copy + Eq {
    /// The underlying byte, scalar, or UTF-16 value representation.
    type Raw: Copy + Eq;

    /// Wrap one raw unit value without changing its representation.
    fn from_raw(raw: Self::Raw) -> Self;

    /// Return the unit's underlying raw value.
    fn to_raw(self) -> Self::Raw;

    /// Convert a native unit position in UTF-8 text to a byte boundary.
    ///
    /// Byte coordinates are returned unchanged; character and UTF-16 conversions
    /// validate their ranges, and UTF-16 rejects the middle of a surrogate pair.
    fn byte_position_in(s: &str, pos: u32) -> u32;

    /// Convert to a valid UTF-8 split, or return None for an invalid position.
    /// Custom units may override this to report errors from their conversion.
    fn try_byte_position_in(s: &str, pos: u32) -> Option<u32> {
        let byte = Self::byte_position_in(s, pos);
        s.is_char_boundary(byte as usize).then_some(byte)
    }

    /// Read one unit at a byte position.
    ///
    /// Byte reads accept any byte; scalar and UTF-16 reads require a scalar boundary.
    /// EOF has no unit, and an astral scalar yields its first UTF-16 surrogate.
    fn new_at_byte_position_in(s: &str, pos: u32) -> Self;

    /// Read one native unit at its unit-count offset; EOF and positions past the text are invalid.
    ///
    /// UTF-16 reads can select either surrogate without converting through UTF-8.
    fn new_at_native_position_in(s: &str, pos: u32) -> Self;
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

    /// Convert a native unit position in UTF-8 text to a byte boundary.
    ///
    /// Byte coordinates are returned unchanged; character and UTF-16 conversions
    /// validate their ranges, and UTF-16 rejects the middle of a surrogate pair.
    #[inline]
    fn byte_position_in(_s: &str, pos: u32) -> u32 {
        pos
    }

    /// Read one unit at a byte position.
    ///
    /// Byte reads accept any byte; scalar and UTF-16 reads require a scalar boundary.
    /// EOF has no unit, and an astral scalar yields its first UTF-16 surrogate.
    #[inline]
    fn new_at_byte_position_in(s: &str, pos: u32) -> Self {
        Self(s.as_bytes()[pos as usize])
    }

    /// Read one native unit at its unit-count offset; EOF and positions past the text are invalid.
    ///
    /// UTF-16 reads can select either surrogate without converting through UTF-8.
    #[inline]
    fn new_at_native_position_in(s: &str, pos: u32) -> Self {
        Self(s.as_bytes()[pos as usize])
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

    /// Convert a native unit position in UTF-8 text to a byte boundary.
    ///
    /// Byte coordinates are returned unchanged; character and UTF-16 conversions
    /// validate their ranges, and UTF-16 rejects the middle of a surrogate pair.
    fn byte_position_in(s: &str, pos: u32) -> u32 {
        Self::try_byte_position_in(s, pos).expect("UTF-16 position is not a valid string boundary")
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

    /// Read one unit at a byte position.
    ///
    /// Byte reads accept any byte; scalar and UTF-16 reads require a scalar boundary.
    /// EOF has no unit, and an astral scalar yields its first UTF-16 surrogate.
    fn new_at_byte_position_in(s: &str, pos: u32) -> Self {
        let byte_pos = pos as usize;

        assert!(byte_pos < s.len(), "byte position points to EOF");
        assert!(
            s.is_char_boundary(byte_pos),
            "byte position is not a character boundary"
        );

        let ch = s[byte_pos..]
            .chars()
            .next()
            .expect("byte position is out of bounds");

        if ch.len_utf16() == 1 {
            Self(ch as u16)
        } else {
            let mut buf = [0u16; 2];
            let encoded = ch.encode_utf16(&mut buf);
            Self(encoded[0])
        }
    }

    /// Read one native unit at its unit-count offset; EOF and positions past the text are invalid.
    ///
    /// UTF-16 reads can select either surrogate without converting through UTF-8.
    fn new_at_native_position_in(s: &str, pos: u32) -> Self {
        let target = pos;
        let mut utf16_pos = 0u32;

        for ch in s.chars() {
            if ch.len_utf16() == 1 {
                if utf16_pos == target {
                    return Self(ch as u16);
                }

                utf16_pos += 1;
            } else {
                let mut buf = [0u16; 2];
                ch.encode_utf16(&mut buf);

                if utf16_pos == target {
                    return Self(buf[0]);
                }

                if utf16_pos + 1 == target {
                    return Self(buf[1]);
                }

                utf16_pos += 2;
            }
        }

        panic!("UTF-16 position out of bounds")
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

    /// Convert a native unit position in UTF-8 text to a byte boundary.
    ///
    /// Byte coordinates are returned unchanged; character and UTF-16 conversions
    /// validate their ranges, and UTF-16 rejects the middle of a surrogate pair.
    #[inline]
    fn byte_position_in(s: &str, pos: u32) -> u32 {
        Self::try_byte_position_in(s, pos).expect("character position out of bounds")
    }

    #[inline]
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

    /// Read one unit at a byte position.
    ///
    /// Byte reads accept any byte; scalar and UTF-16 reads require a scalar boundary.
    /// EOF has no unit, and an astral scalar yields its first UTF-16 surrogate.
    #[inline]
    fn new_at_byte_position_in(s: &str, pos: u32) -> Self {
        let byte_pos = pos as usize;

        assert!(byte_pos < s.len(), "byte position points to EOF");
        assert!(
            s.is_char_boundary(byte_pos),
            "byte position is not a character boundary"
        );

        Self(s[byte_pos..].chars().next().unwrap())
    }

    /// Read one native unit at its unit-count offset; EOF and positions past the text are invalid.
    ///
    /// UTF-16 reads can select either surrogate without converting through UTF-8.
    #[inline]
    fn new_at_native_position_in(s: &str, pos: u32) -> Self {
        Self(
            s.chars()
                .nth(pos as usize)
                .expect("character position out of bounds"),
        )
    }
}
