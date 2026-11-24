//! Byte-only anchor models that retain structure without retaining text.
//!
//! The 1D segment stores length. The 2D segment additionally stores sorted LF byte
//! offsets; CR is ordinary content and a trailing LF creates a final empty row.
//! 2D replacements supply metadata so line summaries remain correct.

use std::ops::Range;
use unyk::num::AdditiveIdentity;

use super::{AnchorBst, LeafEdit, preserves_start_cut};

use crate::{
    bst::{
        BytePosition, EditError, LineLookup, LineSummary, SizeIn, TextSegment, replacement_byte_len,
    },
    model::{
        BatchStructuralOffsetEditError, PositionError, StructuralOffsetEditError, TextOffset,
        TextPosition, TextPositionBatch, TextSize, TextSpan, TextSpanBatch,
        anchor::{PositionResolution, SpanResolution, StructuralEditModel},
        unit::ByteUnit,
    },
    sumtree::{Segment, Summary},
};

/// A byte-based anchor model retaining LF positions but no text.
pub type StructuralAnchorBst2D = AnchorBst<StructuralSegment2D>;
/// A byte-length-only anchor model with no stored text.
pub type StructuralAnchorBst1D = AnchorBst<StructuralSegment1D>;

/// A structural leaf storing only its byte length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralSegment1D {
    /// Byte length of the structural segment; no text is retained.
    summary: StructuralSegmentSummary1D,
}

/// Canonical byte length for a 1D structural subtree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralSegmentSummary1D {
    /// Canonical byte length.
    pub size: u32,
}

/// Byte-based structure with LF line breaks, without retaining text. CR bytes
/// have ordinary width; each stored offset identifies one LF byte.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructuralSegment2D {
    /// Byte length, LF count, and trailing-row width maintained with the offsets.
    summary: StructuralSegmentSummary2D,
    /// Strictly increasing segment-local LF byte offsets, each smaller than byte length.
    line_breaks: Vec<u32>,
}

/// Byte length, LF count, and trailing-row byte width for a structural subtree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructuralSegmentSummary2D {
    /// Canonical byte length.
    pub size: u32,
    /// Number of line breaks, not number of lines.
    pub row: u32,
    /// Bytes following the last LF, or the whole size when there are no breaks.
    pub trailing: u32,
}

impl StructuralSegment2D {
    /// Offsets must be strictly increasing and smaller than size.
    pub fn new(size: u32, line_breaks: Vec<u32>) -> Self {
        assert!(
            line_breaks.windows(2).all(|pair| pair[0] < pair[1]),
            "line-break offsets must be strictly increasing"
        );
        assert!(
            line_breaks.last().is_none_or(|&offset| offset < size),
            "line break is out of bounds"
        );
        Self::from_validated_offsets(size, line_breaks)
    }

    /// Borrow the strictly increasing, segment-local LF byte offsets.
    pub fn line_break_offsets(&self) -> &[u32] {
        &self.line_breaks
    }

    /// Build the structural summary from already sorted, in-bounds LF offsets.
    fn from_validated_offsets(size: u32, line_breaks: Vec<u32>) -> Self {
        let summary = StructuralSegmentSummary2D {
            size,
            row: u32::try_from(line_breaks.len()).expect("line-break count overflow"),
            trailing: line_breaks.last().map_or(size, |&offset| size - offset - 1),
        };
        Self {
            summary,
            line_breaks,
        }
    }
}

impl From<&str> for StructuralSegment2D {
    /// Measure bytes and LF offsets from text without retaining its contents.
    fn from(text: &str) -> Self {
        let size = u32::try_from(text.len()).expect("text size overflow");
        let line_breaks = text
            .bytes()
            .enumerate()
            .filter_map(|(offset, byte)| (byte == b'\n').then_some(offset as u32))
            .collect();
        Self::from_validated_offsets(size, line_breaks)
    }
}

impl Segment for StructuralSegment2D {
    /// Composable metadata representing this segment's content.
    type Summary = StructuralSegmentSummary2D;

    /// Return the segment's current composable metadata.
    fn summary(&self) -> Self::Summary {
        self.summary.clone()
    }
}

impl TextSegment for StructuralSegment2D {
    /// A segment-local byte range and the structural segment replacing it.
    type Mutation = (Range<u32>, Self);

    /// Consume adjacent left and right segments and concatenate them in that order.
    fn merge(mut left: Self, right: Self) -> Self {
        let offset = left.summary.size;
        let summary = left.summary.combine(&right.summary);
        left.line_breaks.extend(
            right
                .line_breaks
                .into_iter()
                .map(|position| offset + position),
        );
        left.summary = summary;
        left
    }

    /// Apply the segment-specific mutation and keep its summary consistent with its new content.
    fn mutate(&mut self, (range, replacement): Self::Mutation) {
        assert!(
            range.start <= range.end && range.end <= self.summary.size,
            "mutation is out of bounds"
        );
        let size = (self.summary.size - (range.end - range.start))
            .checked_add(replacement.summary.size)
            .expect("text size overflow");
        let replacement_end = range.start + replacement.summary.size;
        let first = self
            .line_breaks
            .partition_point(|&offset| offset < range.start);
        let last = self
            .line_breaks
            .partition_point(|&offset| offset < range.end);
        for offset in &mut self.line_breaks[last..] {
            *offset = replacement_end + (*offset - range.end);
        }
        drop(
            self.line_breaks.splice(
                first..last,
                replacement
                    .line_breaks
                    .into_iter()
                    .map(|offset| range.start + offset),
            ),
        );
        self.summary = StructuralSegmentSummary2D {
            size,
            row: u32::try_from(self.line_breaks.len()).expect("line-break count overflow"),
            trailing: self
                .line_breaks
                .last()
                .map_or(size, |&offset| size - offset - 1),
        };
    }

    /// Consume a segment and split it at a valid byte boundary, preserving order and allowing empty halves.
    fn split(self, at: u32) -> (Self, Self) {
        assert!(at <= self.summary.size, "split position is out of bounds");
        let index = self.line_breaks.partition_point(|&offset| offset < at);
        let mut left = self.line_breaks;
        let mut right = left.split_off(index);
        for offset in &mut right {
            *offset -= at;
        }
        (
            Self::from_validated_offsets(at, left),
            Self::from_validated_offsets(self.summary.size - at, right),
        )
    }

    fn replace_byte_range(mut self, range: Range<u32>, replacement: Option<Self>) -> Self {
        self.mutate((range, replacement.unwrap_or_default()));
        self
    }

    fn split_at_sorted_bytes(self, bytes: &[u32]) -> Vec<Self> {
        let mut pieces = Vec::with_capacity(bytes.len() + 1);
        let size = self.summary.size;
        let mut offsets = self.line_breaks.into_iter().peekable();
        let mut start = 0;
        for end in bytes.iter().copied().chain(std::iter::once(size)) {
            assert!(
                start <= end && end <= size,
                "split position is out of bounds"
            );
            let breaks = std::iter::from_fn(|| {
                let &offset = offsets.peek()?;
                if offset >= end {
                    return None;
                }
                offsets.next();
                Some(offset - start)
            })
            .collect();
            pieces.push(Self::from_validated_offsets(end - start, breaks));
            start = end;
        }
        pieces
    }
}

impl AdditiveIdentity for StructuralSegmentSummary2D {
    /// Metadata for empty text, the identity of ordered summary composition.
    const ZERO: Self = Self {
        size: 0,
        row: 0,
        trailing: 0,
    };

    /// Test whether all summary components represent the additive identity.
    fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl Summary for StructuralSegmentSummary2D {
    #[inline]
    fn same_summary(&self, other: &Self) -> bool {
        self == other
    }

    /// Return canonical byte length.
    fn size(&self) -> u32 {
        self.size
    }

    /// Compose summaries in left-to-right text order without inspecting the represented text.
    fn combine(&self, other: &Self) -> Self {
        Self {
            size: self
                .size
                .checked_add(other.size)
                .expect("text size overflow"),
            row: self
                .row
                .checked_add(other.row)
                .expect("line-break count overflow"),
            trailing: if other.row == 0 {
                self.trailing
                    .checked_add(other.size)
                    .expect("text size overflow")
            } else {
                other.trailing
            },
        }
    }
}

impl SizeIn<ByteUnit> for StructuralSegmentSummary2D {
    /// Return the represented length in U.
    fn size_in(&self) -> u32 {
        self.size
    }
}

impl LineSummary for StructuralSegmentSummary2D {
    /// Return the number of line breaks, excluding the implicit first row.
    fn line_breaks(&self) -> u32 {
        self.row
    }
}

impl BytePosition<ByteUnit> for StructuralSegment2D {
    /// Convert a segment-local coordinate in U to its canonical byte offset, accepting the end boundary.
    fn byte_position(&self, pos: u32) -> u32 {
        assert!(pos <= self.summary.size, "position is out of bounds");
        pos
    }
}

impl LineLookup<ByteUnit> for StructuralSegment2D {
    /// Return the segment-local start of zero-based row in the selected unit.
    fn line_start(&self, row: u32) -> u32 {
        assert!(row <= self.summary.row, "row is out of bounds");
        if row == 0 {
            0
        } else {
            self.line_breaks[row as usize - 1] + 1
        }
    }

    /// Return the segment-local content end of row, excluding its LF terminator.
    fn line_end(&self, row: u32) -> u32 {
        assert!(row <= self.summary.row, "row is out of bounds");
        self.line_breaks
            .get(row as usize)
            .copied()
            .unwrap_or(self.summary.size)
    }
}

impl AdditiveIdentity for StructuralSegmentSummary1D {
    /// Metadata for empty text, the identity of ordered summary composition.
    const ZERO: Self = Self { size: 0 };

    /// Test whether all summary components represent the additive identity.
    fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl Summary for StructuralSegmentSummary1D {
    #[inline]
    fn same_summary(&self, other: &Self) -> bool {
        self == other
    }

    /// Compose summaries in left-to-right text order without inspecting the represented text.
    #[inline]
    fn combine(&self, other: &Self) -> Self {
        Self {
            size: self.size + other.size,
        }
    }

    /// Return canonical byte length.
    #[inline]
    fn size(&self) -> u32 {
        self.size
    }
}

impl Segment for StructuralSegment1D {
    /// Composable metadata representing this segment's content.
    type Summary = StructuralSegmentSummary1D;

    /// Return the segment's current composable metadata.
    #[inline]
    fn summary(&self) -> Self::Summary {
        self.summary.clone()
    }
}

impl TextSegment for StructuralSegment1D {
    /// The segment-specific mutation payload; its offsets and replacement data are defined by the implementation.
    type Mutation = i32;

    /// Consume adjacent left and right segments and concatenate them in that order.
    #[inline]
    fn merge(left: Self, right: Self) -> Self {
        Self {
            summary: left.summary.combine(&right.summary),
        }
    }

    /// Apply the segment-specific mutation and keep its summary consistent with its new content.
    #[inline]
    fn mutate(&mut self, mutation: Self::Mutation) -> () {
        self.summary.size = self.summary.size.saturating_add_signed(mutation);
    }

    /// Consume a segment and split it at a valid byte boundary, preserving order and allowing empty halves.
    #[inline]
    fn split(self, at: u32) -> (Self, Self) {
        (
            Self {
                summary: Self::Summary { size: at },
            },
            Self {
                summary: Self::Summary {
                    size: self.summary.size - at,
                },
            },
        )
    }

    fn replace_byte_range(mut self, range: Range<u32>, replacement: Option<Self>) -> Self {
        let size = self.summary.size;
        assert!(
            range.start <= range.end && range.end <= size,
            "mutation is out of bounds"
        );
        let inserted = replacement.map_or(0, |segment| segment.summary.size);
        let new_size = (size - (range.end - range.start))
            .checked_add(inserted)
            .expect("text size overflow");
        self.summary.size = new_size;
        self
    }

    fn replace_byte_ranges(
        self,
        ranges: impl DoubleEndedIterator<Item = Range<u32>> + ExactSizeIterator + Clone,
        replacement: Option<&Self>,
    ) -> Self {
        let inserted = replacement.map_or(0, |segment| segment.summary.size);
        Self::new(replacement_byte_len(self.summary.size, ranges, inserted))
    }

    fn split_at_sorted_bytes(self, bytes: &[u32]) -> Vec<Self> {
        let size = self.summary.size;
        let mut start = 0;
        bytes
            .iter()
            .copied()
            .chain(std::iter::once(size))
            .map(|end| {
                assert!(
                    start <= end && end <= size,
                    "split position is out of bounds"
                );
                let segment = Self::new(end - start);
                start = end;
                segment
            })
            .collect()
    }
}

impl SizeIn<ByteUnit> for StructuralSegmentSummary1D {
    /// Return the represented length in U.
    fn size_in(&self) -> u32 {
        self.size
    }
}

impl BytePosition<ByteUnit> for StructuralSegment1D {
    /// Convert a segment-local coordinate in U to its canonical byte offset, accepting the end boundary.
    fn byte_position(&self, pos: u32) -> u32 {
        assert!(pos <= self.summary.size, "position is out of bounds");
        pos
    }
}

impl StructuralSegment1D {
    /// Construct a structural segment of the supplied byte length.
    pub fn new(size: u32) -> Self {
        Self {
            summary: StructuralSegmentSummary1D { size },
        }
    }
}

impl StructuralAnchorBst2D {
    /// Return canonical byte length.
    pub fn size(&self) -> TextSize<ByteUnit> {
        self.size_in::<ByteUnit>()
    }

    /// Insert structural metadata, preserving independent anchor stickiness.
    pub fn insert<P: TextPosition>(&mut self, pos: P, inserted: StructuralSegment2D)
    where
        Self: PositionResolution<P, ByteUnit>,
    {
        let position = self.resolve_position(pos).raw;
        self.insert_segment_at::<ByteUnit>(position, inserted);
    }

    /// Delete the normalized span using shared anchor-destruction and topology-repair rules.
    pub fn delete<T: TextSpan>(&mut self, span: T)
    where
        Self: SpanResolution<T, ByteUnit>,
    {
        self.delete_span_content::<T, ByteUnit>(span, StructuralSegment2D::default);
    }

    /// Resolve both endpoints before mutation and replace normalized bounds using the shared edit implementation.
    pub fn replace<T: TextSpan>(&mut self, span: T, replacement: StructuralSegment2D)
    where
        Self: SpanResolution<T, ByteUnit>,
    {
        self.replace_span_with_segment::<T, ByteUnit>(
            span,
            replacement,
            StructuralSegment2D::default,
        );
    }

    /// Replace each span with the same structural metadata. Spans refer to the
    /// original document and must not overlap, though they may touch.
    pub fn batch_replace<B: TextSpanBatch>(&mut self, spans: &B, replacement: StructuralSegment2D)
    where
        Self: SpanResolution<B::Member, ByteUnit>,
    {
        self.batch_replace_spans_with_segment::<B, ByteUnit>(
            spans,
            replacement,
            StructuralSegment2D::default,
        );
    }

    /// Replace the selection between pos and pos + selection_offset.
    pub fn apply_edit<P: TextPosition>(
        &mut self,
        pos: P,
        selection_offset: TextOffset<ByteUnit>,
        replacement: StructuralSegment2D,
    ) where
        Self: PositionResolution<P, ByteUnit>,
    {
        self.apply_segment_edit::<P, ByteUnit>(
            pos,
            selection_offset,
            replacement,
            StructuralSegment2D::default,
        );
    }

    /// Resolve all positions before editing. Selections must not overlap;
    /// repeated insertions at the same position are allowed.
    pub fn batch_apply_edit<B: TextPositionBatch>(
        &mut self,
        positions: &B,
        selection_offset: TextOffset<ByteUnit>,
        replacement: StructuralSegment2D,
    ) where
        Self: PositionResolution<B::Member, ByteUnit>,
    {
        self.batch_apply_segment_edit::<B, ByteUnit>(
            positions,
            selection_offset,
            replacement,
            StructuralSegment2D::default,
        );
    }
}

impl StructuralAnchorBst1D {
    /// Construct an empty-anchor model containing the supplied structural byte length.
    #[inline]
    pub fn with_size(size: TextSize<ByteUnit>) -> Self {
        Self::with_root(StructuralSegment1D::new(size.raw))
    }

    /// Return canonical byte length.
    #[inline]
    pub fn size(&self) -> TextSize<ByteUnit> {
        self.size_in::<ByteUnit>()
    }

    /// Inserts structural length, independently keeping Before anchors before
    /// the insertion and After anchors after it. Anchor handles and pair
    /// ownership are preserved; coincident group membership can change.
    pub fn insert<P: TextPosition>(&mut self, pos: P, new_size: TextSize<ByteUnit>)
    where
        Self: PositionResolution<P, ByteUnit>,
    {
        let position = self.resolve_position(pos).raw;
        self.insert_segment_at::<ByteUnit>(position, StructuralSegment1D::new(new_size.raw));
    }

    /// Replaces normalized bounds using deletion followed by insertion. Both
    /// endpoints are resolved before deletion can destroy their anchor handles.
    pub fn replace_span<T: TextSpan>(&mut self, span: T, new_size: TextSize<ByteUnit>)
    where
        Self: SpanResolution<T, ByteUnit>,
    {
        self.replace_span_with_segment::<T, ByteUnit>(
            span,
            StructuralSegment1D::new(new_size.raw),
            || StructuralSegment1D::new(0),
        );
    }

    /// Replace each span with the same length. Spans refer to the original
    /// document and must not overlap, though they may touch.
    ///
    /// Panics on invalid input or if a storage limit prevents the edit.
    pub fn batch_replace<B: TextSpanBatch>(&mut self, spans: &B, new_size: TextSize<ByteUnit>)
    where
        Self: SpanResolution<B::Member, ByteUnit>,
    {
        self.batch_replace_spans_with_segment::<B, ByteUnit>(
            spans,
            StructuralSegment1D::new(new_size.raw),
            || StructuralSegment1D::new(0),
        );
    }

    /// Deletes normalized bounds. Interior anchors are destroyed, as are After
    /// anchors at the start and Before anchors at the end. A pair is destroyed
    /// if either endpoint is selected, including its other endpoint. Surviving
    /// edge anchors share one boundary after deletion. Empty deletion is a no-op.
    pub fn delete_span<T: TextSpan>(&mut self, span: T)
    where
        Self: SpanResolution<T, ByteUnit>,
    {
        self.delete_span_content::<T, ByteUnit>(span, || StructuralSegment1D::new(0));
    }
}

// Check the normalized upper endpoint before handing the range to edit planning.
fn structural_offset_bounds(
    base: u32,
    offset: TextOffset<ByteUnit>,
    size: u32,
) -> Result<(u32, u32), PositionError> {
    let end = base
        .checked_add_signed(offset.raw)
        .ok_or(PositionError::OutOfBounds)?;
    let upper = base.max(end);
    if upper > size {
        return Err(PositionError::OutOfBounds);
    }
    Ok((base.min(end), upper))
}

impl<P: TextPosition> StructuralEditModel<P, ByteUnit> for StructuralAnchorBst1D
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_apply_edit(
        &mut self,
        pos: P,
        offset: TextOffset<ByteUnit>,
        new_size: TextSize<ByteUnit>,
    ) -> Result<(), StructuralOffsetEditError> {
        let base = self.try_resolve_position(pos)?.raw;
        let size = self.bst.byte_len();
        let (start, end) = structural_offset_bounds(base, offset, size)?;
        let replacement = StructuralSegment1D::new(new_size.raw);
        if start == end {
            return self
                .try_insert_segment_in_bounds::<ByteUnit, false>(start, replacement, size)
                .map_err(Into::into);
        }
        (size - (end - start))
            .checked_add(new_size.raw)
            .ok_or(EditError::SizeOverflow)?;
        let keep_start = preserves_start_cut(&self.anchors, &self.coincident_anchors);
        if let Some((leaf, prefix)) =
            self.bst
                .leaf_for_replacement::<ByteUnit>(start, end, &keep_start)
        {
            // Structural positions are byte offsets and every byte is a split point.
            let edit = LeafEdit {
                leaf,
                bytes: start - prefix..end - prefix,
            };
            let mut oversized = Vec::new();
            self.bst.replace_leaf_bytes(
                edit,
                (new_size.raw != 0).then_some(replacement),
                &mut oversized,
            );
            return self
                .bst
                .normalize_storage(&mut oversized)
                .map_err(Into::into);
        }
        self.try_delete_segment_in_bounds::<ByteUnit, true>(start, end, size, || {
            StructuralSegment1D::new(0)
        })?;
        self.try_insert_segment_in_bounds::<ByteUnit, true>(
            start,
            replacement,
            size - (end - start),
        )
        .map_err(Into::into)
    }

    fn try_batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        offset: TextOffset<ByteUnit>,
        new_size: TextSize<ByteUnit>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        let original_size = self.bst.byte_len();
        let mut ranges = Vec::with_capacity(positions.len() as usize);
        for i in 0..positions.len() {
            let base = self.try_resolve_position(positions.get(i))?.raw;
            ranges.push(structural_offset_bounds(base, offset, original_size)?);
        }
        ranges.sort_unstable();
        let mut size = original_size;
        let mut after = original_size;
        for &(start, end) in ranges.iter().rev() {
            if end > after {
                return Err(EditError::OverlappingEdits.into());
            }
            after = start;
            size = (size - (end - start))
                .checked_add(new_size.raw)
                .ok_or(EditError::SizeOverflow)?;
        }
        self.apply_segment_ranges::<ByteUnit, true>(
            &ranges,
            StructuralSegment1D::new(new_size.raw),
            new_size.raw != 0,
            new_size.raw,
            || StructuralSegment1D::new(0),
        )
        .map_err(Into::into)
    }

    unsafe fn try_apply_structural_batch_unchecked<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: crate::model::StructuralEditBatch<'_, B, ByteUnit>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        let original_size = self.bst.byte_len();
        let mut ranges = Vec::with_capacity(edit.positions.len() as usize);
        for i in 0..edit.positions.len() {
            let base = self.try_resolve_position(edit.positions.get(i))?.raw;
            ranges.push(structural_offset_bounds(base, edit.offset, original_size)?);
        }
        let mut size = original_size;
        for &(start, end) in ranges.iter().rev() {
            size = (size - (end - start))
                .checked_add(edit.new_size.raw)
                .ok_or(EditError::SizeOverflow)?;
        }
        self.apply_segment_ranges::<ByteUnit, true>(
            &ranges,
            StructuralSegment1D::new(edit.new_size.raw),
            edit.new_size.raw != 0,
            edit.new_size.raw,
            || StructuralSegment1D::new(0),
        )
        .map_err(Into::into)
    }

    /// Replace the selection between pos and pos + selection_offset, inserting at its lower endpoint.
    fn apply_edit(
        &mut self,
        pos: P,
        selection_offset: TextOffset<ByteUnit>,
        new_size: TextSize<ByteUnit>,
    ) {
        self.apply_segment_edit::<P, ByteUnit>(
            pos,
            selection_offset,
            StructuralSegment1D::new(new_size.raw),
            || StructuralSegment1D::new(0),
        );
    }

    /// Positions are resolved against the original document. Nonempty selections
    /// may touch but must not overlap; repeated insertions at one position are allowed.
    fn batch_apply_edit(
        &mut self,
        positions: &impl TextPositionBatch<Member = P>,
        selection_offset: TextOffset<ByteUnit>,
        new_size: TextSize<ByteUnit>,
    ) {
        self.batch_apply_segment_edit::<_, ByteUnit>(
            positions,
            selection_offset,
            StructuralSegment1D::new(new_size.raw),
            || StructuralSegment1D::new(0),
        );
    }
}
