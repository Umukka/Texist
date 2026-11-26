//! UTF-8 segment types and summaries for the BST ropes.

use std::ops::Range;
use unyk::num::AdditiveIdentity;

use crate::{
    backends::text::{TextMetadata, split_at_bytes},
    model::unit::{ByteUnit, CharUnit, TextUnit, Utf16Unit},
    sumtree::{
        LineSummary, Segment, SizeIn, Summary,
        bst::{BytePosition, LineLookup, TextSegment, replacement_byte_len},
    },
};

/// An owned UTF-8 leaf supporting byte, scalar, and UTF-16 coordinates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RopeSegment1D {
    /// Owned valid UTF-8 content of this leaf.
    text: String,
}

/// An owned UTF-8 leaf with LF line lookup in all supported units.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RopeSegment2D {
    /// Owned valid UTF-8 content, using LF as the line terminator.
    text: String,
}

/// Rope lengths, LF count, and trailing-row lengths in all supported units.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RopeSegmentSummary2D {
    /// Total byte, UTF-16 code-unit, and scalar counts.
    pub size: TextMetadata,
    /// Number of LF line breaks.
    pub row: u32,
    /// Unit counts after the last LF, or total counts if there are no breaks.
    pub trailing: TextMetadata,
}

/// Lengths of a rope subtree in bytes, UTF-16 units, and Unicode scalars.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RopeSegmentSummary1D {
    /// Total byte, UTF-16 code-unit, and scalar counts.
    pub size: TextMetadata,
}

impl AdditiveIdentity for RopeSegmentSummary1D {
    /// Metadata for empty text, the identity of ordered summary composition.
    const ZERO: Self = Self {
        size: TextMetadata::ZERO,
    };

    /// Test whether all summary components represent the additive identity.
    fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl Summary for RopeSegmentSummary1D {
    #[inline]
    fn same_summary(&self, other: &Self) -> bool {
        self == other
    }

    /// Return canonical byte length.
    fn size(&self) -> u32 {
        self.size.byte_units
    }

    /// Compose summaries in left-to-right text order without inspecting the represented text.
    fn combine(&self, other: &Self) -> Self {
        Self {
            size: self.size.combine(&other.size),
        }
    }
}

impl AdditiveIdentity for RopeSegmentSummary2D {
    /// Metadata for empty text, the identity of ordered summary composition.
    const ZERO: Self = Self {
        size: TextMetadata::ZERO,
        row: 0,
        trailing: TextMetadata::ZERO,
    };

    /// Test whether all summary components represent the additive identity.
    fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl Summary for RopeSegmentSummary2D {
    #[inline]
    fn same_summary(&self, other: &Self) -> bool {
        self == other
    }

    /// Return canonical byte length.
    fn size(&self) -> u32 {
        self.size.byte_units
    }

    /// Compose summaries in left-to-right text order without inspecting the represented text.
    fn combine(&self, other: &Self) -> Self {
        Self {
            size: self.size.combine(&other.size),
            row: self
                .row
                .checked_add(other.row)
                .expect("line-break count overflow"),
            trailing: if other.row == 0 {
                self.trailing.combine(&other.size)
            } else {
                other.trailing
            },
        }
    }
}

impl LineSummary for RopeSegmentSummary2D {
    /// Return the number of line breaks, excluding the implicit first row.
    fn line_breaks(&self) -> u32 {
        self.row
    }
}

/// Map supported unit markers to their stored metadata counters.
macro_rules! unit_sizes {
    ($unit:ty, $field:ident) => {
        impl SizeIn<$unit> for RopeSegmentSummary1D {
            /// Return the represented length in U.
            fn size_in(&self) -> u32 {
                self.size.$field
            }
        }
        impl SizeIn<$unit> for RopeSegmentSummary2D {
            /// Return the represented length in U.
            fn size_in(&self) -> u32 {
                self.size.$field
            }
        }
    };
}

unit_sizes!(ByteUnit, byte_units);
unit_sizes!(CharUnit, char_units);
unit_sizes!(Utf16Unit, utf16_units);

/// Implement common owned-string construction, mutation, splitting, and unit conversion for rope leaves.
macro_rules! rope_segment {
    ($segment:ty, $summary:ty) => {
        impl $segment {
            /// Borrow the complete UTF-8 content of this leaf.
            pub fn as_str(&self) -> &str {
                &self.text
            }

            /// Consume the leaf and return its owned UTF-8 storage.
            pub fn into_string(self) -> String {
                self.text
            }

            fn visit_sorted_split_bytes<U: TextUnit>(
                &self,
                positions: impl Iterator<Item = u32>,
                mut visit: impl FnMut(u32),
            ) -> Option<()> {
                let mut text = self.text.as_str();
                let mut previous = 0;
                let mut bytes = 0;
                for position in positions {
                    let distance = position.checked_sub(previous)?;
                    if distance != 0 {
                        let width = U::try_byte_position_in(text, distance)?;
                        text = text.get(width as usize..)?;
                        bytes += width;
                        previous = position;
                    }
                    visit(bytes);
                }
                Some(())
            }

            pub(crate) fn replace_text(&mut self, range: Range<u32>, replacement: &str) {
                assert!(
                    range.start <= range.end && range.end as usize <= self.text.len(),
                    "mutation is out of bounds"
                );
                let size = (self.text.len() - (range.end - range.start) as usize)
                    .checked_add(replacement.len())
                    .expect("text size overflow");
                u32::try_from(size).expect("text size overflow");
                self.text
                    .replace_range(range.start as usize..range.end as usize, replacement);
            }
        }

        impl From<String> for $segment {
            /// Construct owned UTF-8 leaf storage, checking the u32 length limit.
            fn from(text: String) -> Self {
                u32::try_from(text.len()).expect("text size overflow");
                Self { text }
            }
        }

        impl From<&str> for $segment {
            /// Construct owned UTF-8 leaf storage, checking the u32 length limit.
            fn from(text: &str) -> Self {
                Self::from(text.to_owned())
            }
        }

        impl Segment for $segment {
            /// Composable metadata representing this segment's content.
            type Summary = $summary;
            /// Return the segment's current composable metadata.
            fn summary(&self) -> Self::Summary {
                <$summary>::from_text(&self.text)
            }
        }

        impl TextSegment for $segment {
            const MIN_LEAF_WEIGHT: u32 = 4;

            /// A segment-local byte range and its replacement text. Endpoints
            /// must be UTF-8 character boundaries, as with String::replace_range.
            type Mutation = (Range<u32>, String);

            /// Apply the segment-specific mutation and keep its summary consistent with its new content.
            fn mutate(&mut self, (range, replacement): Self::Mutation) {
                self.replace_text(range, &replacement);
            }

            /// Consume a segment and split it at a valid byte boundary, preserving order and allowing empty halves.
            fn split(mut self, at: u32) -> (Self, Self) {
                let right = self.text.split_off(at as usize);
                (self, Self { text: right })
            }

            fn split_before(&self, at: u32) -> u32 {
                self.text.floor_char_boundary(at as usize) as u32
            }

            /// Consume adjacent left and right segments and concatenate them in that order.
            fn merge(mut left: Self, right: Self) -> Self {
                let size = left
                    .text
                    .len()
                    .checked_add(right.text.len())
                    .expect("text size overflow");
                u32::try_from(size).expect("text size overflow");
                left.text.push_str(&right.text);
                left
            }

            fn split_at_sorted_bytes(self, bytes: &[u32]) -> Vec<Self> {
                split_at_bytes(&self.text, bytes, |part| Self {
                    text: part.to_owned(),
                })
            }

            fn replace_byte_range(mut self, range: Range<u32>, replacement: Option<Self>) -> Self {
                self.replace_text(range, replacement.as_ref().map_or("", Self::as_str));
                self
            }

            fn replace_byte_ranges(
                self,
                ranges: impl DoubleEndedIterator<Item = Range<u32>> + ExactSizeIterator + Clone,
                replacement: Option<&Self>,
            ) -> Self {
                let inserted = replacement.map_or("", Self::as_str);
                let len = replacement_byte_len(
                    self.text.len() as u32,
                    ranges.clone(),
                    inserted.len() as u32,
                );
                let mut text = String::with_capacity(len as usize);
                let mut start = 0;
                for range in ranges.rev() {
                    text.push_str(&self.text[start..range.start as usize]);
                    text.push_str(inserted);
                    start = range.end as usize;
                }
                text.push_str(&self.text[start..]);
                Self { text }
            }
        }

        impl<U: TextUnit> BytePosition<U> for $segment {
            /// Convert a segment-local coordinate in U to its canonical byte offset, accepting the end boundary.
            fn byte_position(&self, pos: u32) -> u32 {
                let byte = U::byte_position_in(&self.text, pos);
                assert!(
                    self.text.is_char_boundary(byte as usize),
                    "position is not a UTF-8 character boundary"
                );
                byte
            }

            fn try_byte_position(&self, pos: u32) -> Option<u32> {
                U::try_byte_position_in(&self.text, pos)
            }

            fn append_sorted_byte_positions(
                &self,
                positions: impl Iterator<Item = u32>,
                output: &mut Vec<u32>,
            ) -> Option<()> {
                self.visit_sorted_split_bytes::<U>(positions, |offset| output.push(offset))
            }

            fn split_positions_are_valid(&self, positions: impl Iterator<Item = u32>) -> bool {
                self.visit_sorted_split_bytes::<U>(positions, |_| {})
                    .is_some()
            }
        }
    };
}

rope_segment!(RopeSegment1D, RopeSegmentSummary1D);
rope_segment!(RopeSegment2D, RopeSegmentSummary2D);

impl RopeSegmentSummary1D {
    /// Measure all supported unit lengths for one UTF-8 segment.
    fn from_text(text: &str) -> Self {
        Self {
            size: TextMetadata::from_text(text),
        }
    }
}

impl RopeSegmentSummary2D {
    /// Scan UTF-8 text for total unit counts, LF count, and the trailing row's unit counts.
    fn from_text(text: &str) -> Self {
        let size = TextMetadata::from_text(text);
        let row = memchr::memchr_iter(b'\n', text.as_bytes()).count() as u32;
        let trailing = if row == 0 {
            size
        } else {
            let last_lf = memchr::memrchr(b'\n', text.as_bytes()).expect("nonzero LF count");
            TextMetadata::from_text(&text[last_lf + 1..])
        };
        Self {
            size,
            row,
            trailing,
        }
    }
}

// LF is the terminator in every unit; CR remains ordinary content. Locating a
// row uses byte offsets first, then counts the selected unit in its prefix.
/// Find the byte start of a zero-based local LF row; panic if that row does not exist.
fn line_start_byte(text: &str, row: u32) -> usize {
    if row == 0 {
        return 0;
    }
    text.match_indices('\n')
        .nth(row as usize - 1)
        .map(|(offset, _)| offset + 1)
        .expect("row is out of bounds")
}

/// Implement LF row lookup by finding byte boundaries and counting the chosen unit in their prefixes.
macro_rules! line_lookup {
    ($unit:ty, $count:expr) => {
        impl LineLookup<$unit> for RopeSegment2D {
            /// Return the segment-local start of zero-based row in the selected unit.
            fn line_start(&self, row: u32) -> u32 {
                let start = line_start_byte(&self.text, row);
                ($count)(&self.text[..start]) as u32
            }

            /// Return the segment-local content end of row, excluding its LF terminator.
            fn line_end(&self, row: u32) -> u32 {
                let start = line_start_byte(&self.text, row);
                let end = self.text[start..]
                    .find('\n')
                    .map_or(self.text.len(), |offset| start + offset);
                ($count)(&self.text[..end]) as u32
            }

            /// Find and count the row prefix once when both endpoints are needed.
            fn line_bounds(&self, row: u32) -> (u32, u32) {
                let start = line_start_byte(&self.text, row);
                let content = self.text[start..]
                    .split_once('\n')
                    .map_or(&self.text[start..], |(content, _)| content);
                let start = ($count)(&self.text[..start]) as u32;
                (start, start + ($count)(content) as u32)
            }

            fn visit_line_starts(&self, rows: Range<u32>, mut visit: impl FnMut(u32)) {
                if rows.is_empty() {
                    return;
                }
                let byte = line_start_byte(&self.text, rows.start);
                let mut start = ($count)(&self.text[..byte]) as u32;
                visit(start);
                let mut text = &self.text[byte..];
                for _ in rows.start + 1..rows.end {
                    let break_byte = text.find('\n').expect("row is out of bounds") + 1;
                    start += ($count)(&text[..break_byte]) as u32;
                    visit(start);
                    text = &text[break_byte..];
                }
            }
        }
    };
}

line_lookup!(ByteUnit, |text: &str| text.len());
line_lookup!(CharUnit, |text: &str| text.chars().count());
line_lookup!(Utf16Unit, |text: &str| text.encode_utf16().count());
