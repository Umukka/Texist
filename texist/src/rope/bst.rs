//! BST-backed rope segments, summaries, text reads, and edit adapters.
//!
//! Leaves own UTF-8 text and compose byte, scalar, and UTF-16 metadata. 2D
//! segments additionally summarize LF rows; CR remains ordinary content.
//! Both rope dimensions reuse AnchorBst ownership and editing semantics.
//! Splits use byte boundaries; typed positions select their resolution units.

use std::ops::Range;
use unyk::num::AdditiveIdentity;

use crate::{
    anchor::bst::{Anchor, AnchorBst, Pair},
    bst::{
        BytePosition, EditError, LineLookup, LineSummary, SizeIn, TextSegment, TextSummary,
        replacement_byte_len,
    },
    model::{
        AbsolutePosition, BoundsSpan, Extent, LineEnd, LineStart, OffsetSpan, Point,
        ReadTextPosition, ReadTextSpan, Row, TextOffset, TextPosition, TextPositionBatch, TextSpan,
        TextSpanBatch,
        anchor::{PositionResolution, SpanResolution},
        unit::{ByteUnit, CharUnit, TextUnit, Utf16Unit},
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
        let mut char_units = 0;
        let mut utf16_units = 0;
        for ch in text.chars() {
            char_units += 1;
            utf16_units += ch.len_utf16() as u32;
        }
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

impl TextSummary for TextMetadata {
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

impl TextSummary for RopeSegmentSummary1D {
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

impl TextSummary for RopeSegmentSummary2D {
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
        impl SizeIn<$unit> for TextMetadata {
            /// Return the represented length in U.
            fn size_in(&self) -> u32 {
                self.$field
            }
        }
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

            fn replace_text(&mut self, range: Range<u32>, replacement: &str) {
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

        impl TextSegment for $segment {
            const MIN_LEAF_WEIGHT: u32 = 4;

            /// Composable metadata representing this segment's content.
            type Summary = $summary;
            /// A segment-local byte range and its replacement text. Endpoints
            /// must be UTF-8 character boundaries, as with String::replace_range.
            type Mutation = (Range<u32>, String);

            /// Return the segment's current composable metadata.
            fn summary(&self) -> Self::Summary {
                <$summary>::from_text(&self.text)
            }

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
                let mut at = at as usize;
                while !self.text.is_char_boundary(at) {
                    at -= 1;
                }
                at as u32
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
                let mut pieces = Vec::with_capacity(bytes.len() + 1);
                let mut start = 0;
                for end in bytes
                    .iter()
                    .map(|&byte| byte as usize)
                    .chain(std::iter::once(self.text.len()))
                {
                    pieces.push(Self {
                        text: self.text[start..end].to_owned(),
                    });
                    start = end;
                }
                pieces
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
        let byte_units = u32::try_from(text.len()).expect("text size overflow");
        let mut char_units = 0;
        let mut utf16_units = 0;
        let mut row = 0;
        let mut row_start = TextMetadata::default();
        for (index, byte) in text.bytes().enumerate() {
            // In valid UTF-8, every non-continuation byte starts one scalar,
            // and a four-byte lead contributes one additional UTF-16 unit.
            let scalar = u32::from(byte & 0xc0 != 0x80);
            char_units += scalar;
            utf16_units += scalar + u32::from(byte >= 0xf0);
            if byte == b'\n' {
                row += 1;
                row_start = TextMetadata {
                    byte_units: index as u32 + 1,
                    char_units,
                    utf16_units,
                };
            }
        }
        Self {
            size: TextMetadata {
                byte_units,
                char_units,
                utf16_units,
            },
            row,
            trailing: TextMetadata {
                byte_units: byte_units - row_start.byte_units,
                char_units: char_units - row_start.char_units,
                utf16_units: utf16_units - row_start.utf16_units,
            },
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

/// An anchor-aware BST rope with byte, scalar, and UTF-16 summaries and 1,024-byte leaves.
pub type RopeBst1D = AnchorBst<RopeSegment1D, 1024>;
/// An anchor-aware BST rope with LF row/column lookup and 1,024-byte leaves.
pub type RopeBst2D = AnchorBst<RopeSegment2D, 1024>;

// Text supplies all unit and line metadata. Each adapter resolves its inputs
// and delegates ownership, affinity, and topology changes to the shared edits.
/// Generate text-edit adapters for the 1D and 2D rope aliases.
macro_rules! rope_edits {
    ($segment:ty) => {
        impl<const MAX_WEIGHT: u32> AnchorBst<$segment, MAX_WEIGHT> {
            /// Construct an anchor-empty rope owning the supplied UTF-8 text.
            pub fn from_text(text: impl Into<String>) -> Self {
                Self::with_root(<$segment>::from(text.into()))
            }

            /// Insert at an absolute coordinate, returning input errors before editing.
            pub fn try_insert<U: TextUnit>(
                &mut self,
                pos: AbsolutePosition<U>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                <$segment as TextSegment>::Summary: SizeIn<U>,
            {
                let text = Self::checked_edit_segment(text.into())?;
                self.try_insert_segment_at::<U>(pos.raw, text)
            }

            /// Delete checked absolute bounds. A seam with too many retained
            /// anchors is rejected before removing text or changing ownership.
            pub fn try_delete<U: TextUnit>(
                &mut self,
                bounds: BoundsSpan<AbsolutePosition<U>>,
            ) -> Result<(), EditError>
            where
                <$segment as TextSegment>::Summary: SizeIn<U>,
            {
                let (start, end) = (bounds.start.raw, bounds.end.raw);
                self.try_delete_segment_range::<U>(
                    start.min(end),
                    start.max(end),
                    <$segment>::default,
                )
            }

            /// Replace checked absolute bounds. If the deletion succeeds but
            /// making the new cut hits a topology or reference limit, the deletion
            /// remains applied.
            pub fn try_replace<U: TextUnit>(
                &mut self,
                bounds: BoundsSpan<AbsolutePosition<U>>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                <$segment as TextSegment>::Summary: SizeIn<U>,
            {
                let (start, end) = (bounds.start.raw, bounds.end.raw);
                let text = Self::checked_edit_segment(text.into())?;
                self.try_replace_segment_range::<U>(
                    start.min(end),
                    start.max(end),
                    text,
                    <$segment>::default,
                )
            }

            /// Replace positions from a checked snapshot batch. All coordinates,
            /// overlaps and sizes are validated up front. If a cut-changing edit
            /// later hits a topology or reference limit, edits applied on its right
            /// remain in the document.
            pub fn try_batch_replace<U: TextUnit, B>(
                &mut self,
                spans: &B,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                B: TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
                <$segment as TextSegment>::Summary: SizeIn<U>,
            {
                let text = Self::checked_edit_segment(text.into())?;
                let ranges = (0..spans.len())
                    .map(|i| {
                        let bounds = spans.get(i);
                        let (start, end) = (bounds.start.raw, bounds.end.raw);
                        (start.min(end), start.max(end))
                    })
                    .collect();
                self.try_replace_segment_ranges::<U>(ranges, text, <$segment>::default)
            }

            /// Replace the selection at an absolute coordinate and a checked signed displacement.
            pub fn try_apply_edit<U: TextUnit>(
                &mut self,
                pos: AbsolutePosition<U>,
                selection: TextOffset<U>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                <$segment as TextSegment>::Summary: SizeIn<U>,
            {
                let end = pos
                    .raw
                    .checked_add_signed(selection.raw)
                    .ok_or(EditError::OutOfBounds)?;
                self.try_replace(BoundsSpan::new(pos, AbsolutePosition::new(end)), text)
            }

            /// Replace selections from snapshot coordinates. As with
            /// `try_batch_replace`, a structural error can leave edits to its right applied.
            pub fn try_batch_apply_edit<U: TextUnit, B>(
                &mut self,
                positions: &B,
                selection: TextOffset<U>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                B: TextPositionBatch<Member = AbsolutePosition<U>>,
                <$segment as TextSegment>::Summary: SizeIn<U>,
            {
                let text = Self::checked_edit_segment(text.into())?;
                let ranges = (0..positions.len())
                    .map(|i| {
                        let start = positions.get(i).raw;
                        let end = start
                            .checked_add_signed(selection.raw)
                            .ok_or(EditError::OutOfBounds)?;
                        Ok((start.min(end), start.max(end)))
                    })
                    .collect::<Result<_, EditError>>()?;
                self.try_replace_segment_ranges::<U>(ranges, text, <$segment>::default)
            }

            fn checked_edit_segment(text: String) -> Result<$segment, EditError> {
                u32::try_from(text.len()).map_err(|_| EditError::SizeOverflow)?;
                Ok(<$segment>::from(text))
            }

            /// Insert text at a position measured in U. When the position is
            /// an anchor, select U explicitly, e.g. insert::<ByteUnit, _>.
            pub fn insert<U: TextUnit, P: TextPosition>(&mut self, pos: P, text: impl Into<String>)
            where
                Self: PositionResolution<P, U>,
                <$segment as crate::bst::TextSegment>::Summary: SizeIn<U>,
            {
                let position = self.resolve_position(pos).raw;
                self.insert_segment_at::<U>(position, <$segment>::from(text.into()));
            }

            /// Delete normalized bounds, destroying included anchors and their
            /// owning pairs according to the shared deletion semantics.
            pub fn delete<U: TextUnit, T: TextSpan>(&mut self, span: T)
            where
                Self: SpanResolution<T, U>,
                <$segment as crate::bst::TextSegment>::Summary: SizeIn<U>,
            {
                self.delete_span_content::<T, U>(span, <$segment>::default);
            }

            /// Resolve both endpoints before mutation and replace normalized bounds using the shared edit implementation.
            pub fn replace<U: TextUnit, T: TextSpan>(&mut self, span: T, text: impl Into<String>)
            where
                Self: SpanResolution<T, U>,
                <$segment as crate::bst::TextSegment>::Summary: SizeIn<U>,
            {
                self.replace_span_with_segment::<T, U>(
                    span,
                    <$segment>::from(text.into()),
                    <$segment>::default,
                );
            }

            /// Replace each snapshot span with the same text. Nonempty spans
            /// may touch but cannot overlap; duplicate insertions are allowed.
            pub fn batch_replace<U: TextUnit, B: TextSpanBatch>(
                &mut self,
                spans: &B,
                text: impl Into<String>,
            ) where
                Self: SpanResolution<B::Member, U>,
                <$segment as crate::bst::TextSegment>::Summary: SizeIn<U>,
            {
                self.batch_replace_spans_with_segment::<B, U>(
                    spans,
                    <$segment>::from(text.into()),
                    <$segment>::default,
                );
            }

            /// Replace the selection between pos and pos + selection_offset.
            /// The offset and the input position use U.
            pub fn apply_edit<U: TextUnit, P: TextPosition>(
                &mut self,
                pos: P,
                selection_offset: TextOffset<U>,
                text: impl Into<String>,
            ) where
                Self: PositionResolution<P, U>,
                <$segment as crate::bst::TextSegment>::Summary: SizeIn<U>,
            {
                self.apply_segment_edit::<P, U>(
                    pos,
                    selection_offset,
                    <$segment>::from(text.into()),
                    <$segment>::default,
                );
            }

            /// Resolve every position against the original document. Selections
            /// must not overlap; edits are applied from right to left.
            pub fn batch_apply_edit<U: TextUnit, B: TextPositionBatch>(
                &mut self,
                positions: &B,
                selection_offset: TextOffset<U>,
                text: impl Into<String>,
            ) where
                Self: PositionResolution<B::Member, U>,
                <$segment as crate::bst::TextSegment>::Summary: SizeIn<U>,
            {
                self.batch_apply_segment_edit::<B, U>(
                    positions,
                    selection_offset,
                    <$segment>::from(text.into()),
                    <$segment>::default,
                );
            }
        }
    };
}

rope_edits!(RopeSegment1D);
rope_edits!(RopeSegment2D);

// Select traversal coordinates only for UTF-8 span reads. This does not
// impose a unit requirement on anchor or pair creation.
/// Traversal-coordinate selection for UTF-8 rope span reads only.
///
/// Typed spans preserve their coordinate unit. Unitless spans are traversed using
/// canonical byte positions; this is not a bound on creation of anchor identities.
trait SpanUnit: TextSpan {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit: TextUnit;
}

impl<P: TextPosition + Into<Anchor>> SpanUnit for BoundsSpan<P> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = ByteUnit;
}
impl<U: TextUnit> SpanUnit for BoundsSpan<AbsolutePosition<U>> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = U;
}
impl<U: TextUnit> SpanUnit for BoundsSpan<Point<U>> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = U;
}
impl<P: TextPosition, U: TextUnit> SpanUnit for BoundsSpan<Extent<P, U>> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = U;
}
impl SpanUnit for BoundsSpan<LineStart> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = ByteUnit;
}
impl SpanUnit for BoundsSpan<LineEnd> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = ByteUnit;
}

impl<P: TextPosition, U: TextUnit> SpanUnit for OffsetSpan<P, U> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = U;
}

impl<P: TextPosition, U: TextUnit> SpanUnit for Extent<P, U> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = U;
}

impl<U: TextUnit> SpanUnit for Point<U> {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = U;
}

impl SpanUnit for Row {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = ByteUnit;
}

impl SpanUnit for Pair {
    /// The coordinate unit used internally when resolving this span for a UTF-8 read.
    type Unit = ByteUnit;
}

/// Generate UTF-8 span and native-unit reads for each concrete rope segment type.
macro_rules! rope_reads {
    ($segment:ty) => {
        impl<T: SpanUnit, const MAX_WEIGHT: u32> ReadTextSpan<T> for AnchorBst<$segment, MAX_WEIGHT>
        where
            Self: SpanResolution<T, T::Unit>,
            <$segment as TextSegment>::Summary: SizeIn<T::Unit>,
        {
            /// Allocate a string containing the normalized span's UTF-8 text, visiting only intersecting leaves.
            fn read_span(&self, span: T) -> String {
                let mut out = String::new();
                self.read_span_into(span, &mut out);
                out
            }

            /// Append the normalized span's UTF-8 text to out, preserving its existing contents.
            fn read_span_into(&self, span: T, out: &mut String) {
                let bounds = self.resolve_span(span);
                let (start, end) = (
                    bounds.start.raw.min(bounds.end.raw),
                    bounds.start.raw.max(bounds.end.raw),
                );
                assert!(
                    end <= self.bst().size_in::<T::Unit>(),
                    "span is out of bounds"
                );
                // Unit count is a byte-capacity lower bound for all supported
                // units, and is exact for byte-coordinate spans.
                out.reserve((end - start) as usize);
                self.bst()
                    .visit_segments_in_span::<T::Unit>(start, end, |segment, range| {
                        out.push_str(&segment.as_str()[range.start as usize..range.end as usize]);
                    });
            }
        }

        impl<P: TextPosition, U: TextUnit, const MAX_WEIGHT: u32> ReadTextPosition<P, U>
            for AnchorBst<$segment, MAX_WEIGHT>
        where
            Self: PositionResolution<P, U>,
            <$segment as TextSegment>::Summary: SizeIn<U>,
        {
            /// Resolve pos in U and read one native unit from its containing leaf without allocating a string.
            fn read_position(&self, pos: P) -> U {
                let position = self.resolve_position(pos).raw;
                let (segment, offset) = self.bst().segment_at_position::<U>(position);
                U::new_at_native_position_in(segment.as_str(), offset)
            }
        }
    };
}

rope_reads!(RopeSegment1D);
rope_reads!(RopeSegment2D);
