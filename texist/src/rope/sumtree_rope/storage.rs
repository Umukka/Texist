//! UTF-8 chunk storage, editing, and coordinate handling for the sum tree rope.

use std::ops::Range;

use crate::{
    bst::{EditError, SizeIn, TextSegment},
    model::{
        AbsolutePosition, BoundsSpan, Point, ReadTextPosition, ReadTextSpan, Row, TextSpanBatch,
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{DeltaSummary, LeafIndex, Segment, SumTree, Summary},
};

use crate::rope::{RopeSegment2D, TextMetadata};
use unyk::num::AdditiveIdentity;

/// Text storage for a sum tree rope leaf.
#[doc(hidden)]
pub(in crate::rope) struct RopeChunk(RopeSegment2D);

impl RopeChunk {
    fn as_str(&self) -> &str {
        self.0.as_str()
    }

    fn replace_text(&mut self, range: Range<u32>, inserted: &str) {
        self.0.replace_text(range, inserted);
    }
}

impl Segment for RopeChunk {
    type Summary = ChunkCounts;

    fn summary(&self) -> ChunkCounts {
        ChunkCounts::from_text(self.as_str())
    }
}

/// Additive metadata for sum tree rope chunks.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::rope) struct ChunkCounts {
    size: TextMetadata,
    row: u32,
}

impl ChunkCounts {
    fn from_text(text: &str) -> Self {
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

    fn replacement_delta(removed: &str, inserted: &str) -> Self {
        Self::from_text(inserted).wrapping_sub(Self::from_text(removed))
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
#[doc(hidden)]
pub(in crate::rope) struct ChunkDelta(ChunkCounts);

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

/// A chunk larger than this many bytes is split.
pub const MAX_LEAF_WEIGHT: usize = 4096;
/// A chunk smaller than this many bytes is eligible to merge.
pub const MIN_LEAF_WEIGHT: usize = 1024;

impl SumTree<RopeChunk> {
    /// Store the supplied text in balanced, UTF-8-aligned chunks.
    pub(in crate::rope) fn from_text(text: impl Into<String>) -> Self
    where
        Self: Sized,
    {
        let text = text.into();
        assert!(u32::try_from(text.len()).is_ok(), "text size overflow");
        Self::new(split_text(text))
    }

    pub(in crate::rope) fn chunk_count(&self) -> usize {
        self.leaf_count()
    }

    pub(in crate::rope) fn size_in<U: TextUnit>(&self) -> u32
    where
        TextMetadata: SizeIn<U>,
    {
        self.summary().size_in()
    }

    /// Insert UTF-8 text at an absolute coordinate.
    pub(in crate::rope) fn insert<U: TextUnit>(
        &mut self,
        position: AbsolutePosition<U>,
        text: impl AsRef<str>,
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.try_insert(position, text)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Delete the text and covered anchors in normalized bounds.
    pub(in crate::rope) fn delete<U: TextUnit>(&mut self, span: BoundsSpan<AbsolutePosition<U>>)
    where
        TextMetadata: SizeIn<U>,
    {
        self.try_delete(span)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Replace the text and update anchors in normalized bounds.
    pub(in crate::rope) fn replace_text<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.try_replace(span, text)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub(in crate::rope) fn try_insert<U: TextUnit>(
        &mut self,
        position: AbsolutePosition<U>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.try_replace(BoundsSpan::new(position, position), text)
    }

    pub(in crate::rope) fn try_delete<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.try_replace(span, "")
    }

    /// Replace normalized bounds and maintain the chunk size thresholds.
    pub(in crate::rope) fn try_replace<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        if let Some(edit) = self.prepare_edit(span, text.as_ref())? {
            self.apply_edit(edit);
        }
        Ok(())
    }

    /// Replace disjoint spans expressed in the original document coordinates.
    ///
    /// Spans may touch and may be supplied in any order. The replacement text is
    /// inserted once at every span. Text chunks are updated from right to left so
    /// earlier original coordinates remain valid during the operation.
    pub(in crate::rope) fn try_batch_replace<U: TextUnit>(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let text = text.as_ref();
        let ranges = self.prepare_batch(spans, text)?;
        self.apply_batch(&ranges, text);
        Ok(())
    }

    pub(in crate::rope) fn prepare_batch<U: TextUnit>(
        &self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) -> Result<Vec<BatchEdit>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let inserted = u32::try_from(text.len()).map_err(|_| EditError::SizeOverflow)?;
        let mut ranges = Vec::with_capacity(spans.len() as usize);
        for index in 0..spans.len() {
            let span = spans.get(index);
            let start = span.start.raw.min(span.end.raw);
            let end = span.start.raw.max(span.end.raw);
            let first = self.locate_split::<U>(start, true)?;
            let last = if start == end {
                first.clone()
            } else {
                self.locate_split::<U>(end, true)?
            };
            let bytes = first.absolute_byte()..last.absolute_byte();
            let end_rank = if bytes.is_empty() {
                first.rank + 1
            } else if last.byte == 0 {
                last.rank
            } else {
                last.rank + 1
            };
            ranges.push(BatchEdit {
                bytes,
                chunks: first.rank..end_rank,
            });
        }
        if !ranges.is_sorted_by_key(|edit| (edit.bytes.start, edit.bytes.end)) {
            ranges.sort_unstable_by_key(|edit| (edit.bytes.start, edit.bytes.end));
        }
        let mut size = self.size_in::<ByteUnit>();
        let mut right = size;
        for edit in ranges.iter().rev() {
            if edit.bytes.end > right {
                return Err(EditError::OverlappingEdits);
            }
            right = edit.bytes.start;
            size = (size - (edit.bytes.end - edit.bytes.start))
                .checked_add(inserted)
                .ok_or(EditError::SizeOverflow)?;
        }
        Ok(ranges)
    }

    pub(in crate::rope) fn apply_batch(&mut self, edits: &[BatchEdit], text: &str) {
        let mut groups: Vec<BatchGroup> = Vec::new();
        for edit in edits {
            if edit.bytes.is_empty() && text.is_empty() {
                continue;
            }
            let start = edit.chunks.start;
            let end = edit.chunks.end;
            if let Some(group) = groups.last_mut()
                && start < group.chunks.end
            {
                group.chunks.end = group.chunks.end.max(end);
                group.edits.push(edit.bytes.clone());
            } else {
                groups.push(BatchGroup {
                    chunks: start..end,
                    edits: vec![edit.bytes.clone()],
                });
            }
        }
        if groups.is_empty() {
            return;
        }

        loop {
            let mut expanded = false;
            for group in &mut groups {
                let old_size = self.group_bytes(&group.chunks).len();
                let removed: usize = group.edits.iter().map(Range::len).sum();
                let new_size = old_size - removed + text.len() * group.edits.len();
                if new_size >= MIN_LEAF_WEIGHT {
                    continue;
                }
                if group.chunks.start > 0 {
                    let neighbor = self
                        .get(self.leaf_at(group.chunks.start - 1))
                        .as_str()
                        .len();
                    if new_size + neighbor <= MAX_LEAF_WEIGHT {
                        group.chunks.start -= 1;
                        expanded = true;
                        continue;
                    }
                }
                if group.chunks.end < self.chunk_count() {
                    let neighbor = self.get(self.leaf_at(group.chunks.end)).as_str().len();
                    if new_size + neighbor <= MAX_LEAF_WEIGHT {
                        group.chunks.end += 1;
                        expanded = true;
                    }
                }
            }

            if !expanded {
                break;
            }
            let mut merged: Vec<BatchGroup> = Vec::with_capacity(groups.len());
            for mut group in groups {
                if let Some(previous) = merged.last_mut()
                    && group.chunks.start < previous.chunks.end
                {
                    previous.chunks.end = previous.chunks.end.max(group.chunks.end);
                    previous.edits.append(&mut group.edits);
                } else {
                    merged.push(group);
                }
            }
            groups = merged;
        }

        let mut replacements = Vec::with_capacity(groups.len());
        for group in groups {
            let bytes = self.group_bytes(&group.chunks);
            let mut replacement = String::with_capacity(
                bytes.len() - group.edits.iter().map(Range::len).sum::<usize>()
                    + text.len() * group.edits.len(),
            );
            let mut edits = group.edits.into_iter().peekable();
            let mut base = bytes.start;
            let mut cursor = base;
            self.visit(group.chunks.clone(), |_, chunk| {
                let original = chunk.as_str();
                let end = base + original.len() as u32;
                while edits.peek().is_some_and(|edit| edit.start <= end) {
                    let edit = edits.next().unwrap();
                    replacement.push_str(
                        &original[(cursor - base) as usize..(edit.start - base) as usize],
                    );
                    replacement.push_str(text);
                    cursor = edit.end;
                }
                if cursor < end {
                    replacement.push_str(&original[(cursor - base) as usize..]);
                    cursor = end;
                }
                base = end;
            });
            debug_assert!(edits.next().is_none());
            replacements.push((group.chunks, split_text(replacement)));
        }
        self.replace_many(replacements);
    }

    fn group_bytes(&self, chunks: &Range<usize>) -> Range<u32> {
        let start = self.prefix(self.leaf_at(chunks.start)).1.size();
        let end = if chunks.end == self.chunk_count() {
            self.summary().size()
        } else {
            self.prefix(self.leaf_at(chunks.end)).1.size()
        };
        start..end
    }

    pub(in crate::rope) fn prepare_edit<'a, U: TextUnit>(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &'a str,
    ) -> Result<Option<PreparedEdit<'a>>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let start = span.start.raw.min(span.end.raw);
        let end = span.start.raw.max(span.end.raw);
        let first = self.locate_split::<U>(start, true)?;
        let last = if start == end {
            if text.is_empty() {
                return Ok(None);
            }
            first.clone()
        } else {
            self.locate_end::<U>(&first, start, end)?
        };

        let low = first.rank;
        let high = last.rank;
        let byte_start = first.absolute_byte();
        let byte_end = last.absolute_byte();
        let inserted = u32::try_from(text.len()).map_err(|_| EditError::SizeOverflow)?;
        (self.summary().size() - (byte_end - byte_start))
            .checked_add(inserted)
            .ok_or(EditError::SizeOverflow)?;

        let first_text = self.get(first.chunk).as_str();
        if low == high {
            let new_size = first_text.len() - (last.byte - first.byte) as usize + text.len();
            if new_size <= MAX_LEAF_WEIGHT
                && (new_size >= MIN_LEAF_WEIGHT || self.chunk_count() == 1)
            {
                return Ok(Some(PreparedEdit {
                    bytes: byte_start..byte_end,
                    inserted,
                    action: TextEdit::InPlace(first.chunk, first.byte..last.byte, text),
                }));
            }
        }

        let prefix = &first_text[..first.byte as usize];
        let suffix = &self.get(last.chunk).as_str()[last.byte as usize..];
        let (range, chunks) = self.prepare_chunks(low..high + 1, prefix, text, suffix);
        Ok(Some(PreparedEdit {
            bytes: byte_start..byte_end,
            inserted,
            action: TextEdit::ReplaceChunks(range, chunks),
        }))
    }

    pub(in crate::rope) fn apply_edit(&mut self, edit: PreparedEdit<'_>) {
        match edit.action {
            TextEdit::InPlace(chunk, range, text) => {
                self.replace_in_chunk(chunk, range, text);
            }
            TextEdit::ReplaceChunks(range, chunks) => self.replace(range, chunks),
        }
    }

    /// Prepare the replacement text without changing either tree.
    fn prepare_chunks(
        &self,
        mut range: Range<usize>,
        prefix: &str,
        text: &str,
        suffix: &str,
    ) -> (Range<usize>, Vec<RopeChunk>) {
        let size = prefix.len() + text.len() + suffix.len();
        let mut left = "";
        let mut right = "";
        if size < MIN_LEAF_WEIGHT {
            if let Some(rank) = range.start.checked_sub(1) {
                let neighbor = self.get(self.leaf_at(rank)).as_str();
                if size + neighbor.len() <= MAX_LEAF_WEIGHT {
                    left = neighbor;
                    range.start = rank;
                }
            }
            if left.is_empty() && range.end < self.chunk_count() {
                let neighbor = self.get(self.leaf_at(range.end)).as_str();
                if size + neighbor.len() <= MAX_LEAF_WEIGHT {
                    right = neighbor;
                    range.end += 1;
                }
            }
        }

        let mut replacement = String::with_capacity(left.len() + size + right.len());
        for part in [left, prefix, text, suffix, right] {
            replacement.push_str(part);
        }
        (range, split_text(replacement))
    }

    fn locate_split<U: TextUnit>(&self, at: u32, right: bool) -> Result<Location, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (chunk, measured, rank, prefix) = self
            .locate_with_prefix(at, right, SizeIn::<U>::size_in)
            .ok_or(EditError::OutOfBounds)?;
        let byte = U::try_byte_position_in(self.get(chunk).as_str(), at - measured)
            .ok_or(EditError::InvalidSplit)?;
        Ok(Location {
            chunk,
            byte,
            rank,
            prefix,
        })
    }

    fn locate_end<U: TextUnit>(
        &self,
        first: &Location,
        start: u32,
        end: u32,
    ) -> Result<Location, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let chunk_end = SizeIn::<U>::size_in(&first.prefix)
            + SizeIn::<U>::size_in(self.leaf_summary(first.chunk));
        if end <= chunk_end {
            let text = self.get(first.chunk).as_str();
            let width = U::try_byte_position_in(&text[first.byte as usize..], end - start)
                .ok_or(EditError::InvalidSplit)?;
            return Ok(Location {
                byte: first.byte + width,
                ..first.clone()
            });
        }
        self.locate_split::<U>(end, false)
    }

    pub(in crate::rope) fn byte_position<U: TextUnit>(
        &self,
        position: AbsolutePosition<U>,
    ) -> Result<AbsolutePosition<ByteUnit>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let location = self.locate_split::<U>(position.raw, true)?;
        Ok(AbsolutePosition::new(location.absolute_byte()))
    }

    /// Byte position at the start of a zero-based LF-delimited row.
    pub(in crate::rope) fn try_line_start(
        &self,
        row: Row,
    ) -> Result<AbsolutePosition<ByteUnit>, EditError> {
        if row.get() == 0 {
            return Ok(AbsolutePosition::new(0));
        }
        let ordinal = row.get() - 1;
        if ordinal >= self.summary().row {
            return Err(EditError::OutOfBounds);
        }
        let (chunk, preceding, _, prefix) = self
            .locate_with_prefix(ordinal, true, |counts| counts.row)
            .expect("in-bounds row");
        let local = byte_after_lf(self.get(chunk).as_str(), ordinal - preceding);
        Ok(AbsolutePosition::new(prefix.size() + local as u32))
    }

    /// Visit a half-open range of line starts with one tree descent and one
    /// ordered scan across the intersecting chunks.
    pub(in crate::rope) fn visit_row_starts<U: TextUnit>(
        &self,
        rows: Range<u32>,
        mut visit: impl FnMut(AbsolutePosition<U>),
    ) where
        TextMetadata: SizeIn<U>,
    {
        if rows.start >= rows.end {
            return;
        }
        let row_count = self.summary().row + 1;
        let end = rows.end.min(row_count);
        if rows.start >= end {
            return;
        }

        let (first_chunk, first_rank, first_local, mut at) = if rows.start == 0 {
            (self.leaf_at(0), 0, 0, 0)
        } else {
            let ordinal = rows.start - 1;
            let (chunk, preceding, rank, prefix) = self
                .locate_with_prefix(ordinal, true, |summary| summary.row)
                .expect("line start is in bounds");
            let text = self.get(chunk).as_str();
            let local = byte_after_lf(text, ordinal - preceding);
            let at = SizeIn::<U>::size_in(&prefix)
                + SizeIn::<U>::size_in(&TextMetadata::from_text(&text[..local]));
            (chunk, rank, local, at)
        };
        visit(AbsolutePosition::new(at));
        if rows.start + 1 == end {
            return;
        }
        let mut row = rows.start;
        self.visit_while(first_rank..self.leaf_count(), |chunk_id, chunk| {
            let local = if chunk_id == first_chunk {
                first_local
            } else {
                0
            };
            for part in chunk.as_str()[local..].split_inclusive('\n') {
                at += SizeIn::<U>::size_in(&TextMetadata::from_text(part));
                if part.ends_with('\n') {
                    row += 1;
                    visit(AbsolutePosition::new(at));
                    if row + 1 == end {
                        return false;
                    }
                }
            }
            true
        });
    }

    pub(in crate::rope) fn row_bounds(&self, row: Row) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
        let start = self.try_line_start(row).expect("row out of bounds");
        let end = if row.get() == self.summary().row {
            self.summary().size()
        } else {
            self.try_line_start(Row::new(row.get() + 1))
                .expect("next row")
                .raw
                - 1
        };
        BoundsSpan::new(start, AbsolutePosition::new(end))
    }

    pub(in crate::rope) fn read_into<U: TextUnit>(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        out: &mut String,
    ) where
        TextMetadata: SizeIn<U>,
    {
        let start = span.start.raw.min(span.end.raw);
        let end = span.start.raw.max(span.end.raw);
        assert!(end <= self.size_in::<U>(), "span out of bounds");
        if start == end {
            return;
        }
        let first = self
            .locate_split::<U>(start, true)
            .expect("invalid span start");
        let last = self
            .locate_end::<U>(&first, start, end)
            .expect("invalid span end");
        if first.chunk == last.chunk {
            out.push_str(&self.get(first.chunk).as_str()[first.byte as usize..last.byte as usize]);
            return;
        }
        self.visit(first.rank..last.rank + 1, |id, chunk| {
            let start = if id == first.chunk {
                first.byte as usize
            } else {
                0
            };
            let end = if id == last.chunk {
                last.byte as usize
            } else {
                chunk.as_str().len()
            };
            out.push_str(&chunk.as_str()[start..end]);
        });
    }

    pub(in crate::rope) fn units_at_byte<U: TextUnit>(&self, byte: u32) -> AbsolutePosition<U>
    where
        TextMetadata: SizeIn<U>,
    {
        let (chunk, base, _, prefix) = self
            .locate_with_prefix(byte, true, Summary::size)
            .expect("byte position is out of bounds");
        let local = self.units_in_chunk::<U>(chunk, byte - base);
        AbsolutePosition::new(prefix.size_in() + local)
    }

    fn units_in_chunk<U: TextUnit>(&self, chunk: LeafIndex, byte: u32) -> u32
    where
        TextMetadata: SizeIn<U>,
    {
        let text = self.get(chunk).as_str();
        let (left, right) = text
            .split_at_checked(byte as usize)
            .expect("valid byte boundary");
        if left.len() <= right.len() {
            TextMetadata::from_text(left).size_in()
        } else {
            SizeIn::<U>::size_in(self.leaf_summary(chunk))
                - TextMetadata::from_text(right).size_in()
        }
    }

    pub(in crate::rope) fn units_at_byte_pair<U: TextUnit>(
        &self,
        first: u32,
        second: u32,
    ) -> BoundsSpan<AbsolutePosition<U>>
    where
        TextMetadata: SizeIn<U>,
    {
        let low = first.min(second);
        let high = first.max(second);
        let (chunk, base, _, prefix) = self
            .locate_with_prefix(low, true, Summary::size)
            .expect("byte position is out of bounds");
        let low_units = SizeIn::<U>::size_in(&prefix) + self.units_in_chunk::<U>(chunk, low - base);
        let high_units = if low == high {
            low_units
        } else if let Some(between) = self
            .get(chunk)
            .as_str()
            .get((low - base) as usize..(high - base) as usize)
        {
            // Nearby endpoints share the tree descent and the scan up to the first endpoint.
            low_units + SizeIn::<U>::size_in(&TextMetadata::from_text(between))
        } else {
            self.units_at_byte::<U>(high).raw
        };
        let low = AbsolutePosition::new(low_units);
        let high = AbsolutePosition::new(high_units);
        if first <= second {
            BoundsSpan::new(low, high)
        } else {
            BoundsSpan::new(high, low)
        }
    }

    pub(in crate::rope) fn row_bounds_in<U: TextUnit>(
        &self,
        row: Row,
    ) -> BoundsSpan<AbsolutePosition<U>>
    where
        TextMetadata: SizeIn<U>,
    {
        let bounds = self.row_bounds(row);
        self.units_at_byte_pair(bounds.start.raw, bounds.end.raw)
    }

    pub(in crate::rope) fn point_bounds<U: TextUnit>(
        &self,
        point: Point<U>,
    ) -> BoundsSpan<AbsolutePosition<U>>
    where
        TextMetadata: SizeIn<U>,
    {
        let row = self.row_bounds_in(point.row);
        assert!(
            point.col <= row.end.raw - row.start.raw,
            "column out of bounds"
        );
        BoundsSpan::new(row.start, AbsolutePosition::new(row.start.raw + point.col))
    }

    #[cfg(test)]
    pub(in crate::rope) fn chunk_start(&self, ordinal: usize) -> u32 {
        self.prefix(self.leaf_at(ordinal)).1.size()
    }
}

pub(in crate::rope) struct PreparedEdit<'a> {
    pub(in crate::rope) bytes: Range<u32>,
    pub(in crate::rope) inserted: u32,
    action: TextEdit<'a>,
}

pub(in crate::rope) struct BatchEdit {
    pub(in crate::rope) bytes: Range<u32>,
    chunks: Range<usize>,
}

struct BatchGroup {
    chunks: Range<usize>,
    edits: Vec<Range<u32>>,
}

enum TextEdit<'a> {
    InPlace(LeafIndex, Range<u32>, &'a str),
    ReplaceChunks(Range<usize>, Vec<RopeChunk>),
}

#[derive(Clone)]
struct Location {
    chunk: LeafIndex,
    byte: u32,
    rank: usize,
    prefix: ChunkCounts,
}

impl Location {
    fn absolute_byte(&self) -> u32 {
        self.prefix.size() + self.byte
    }
}

fn lf_count(text: &str) -> u32 {
    memchr::memchr_iter(b'\n', text.as_bytes()).count() as u32
}

fn byte_after_lf(text: &str, ordinal: u32) -> usize {
    memchr::memchr_iter(b'\n', text.as_bytes())
        .nth(ordinal as usize)
        .expect("line summary agrees with text")
        + 1
}

fn split_text(text: String) -> Vec<RopeChunk> {
    if text.len() <= MAX_LEAF_WEIGHT {
        return vec![RopeChunk(text.into())];
    }
    let cuts = crate::sumtree::split_offsets(text.len() as u32, MAX_LEAF_WEIGHT as u32, |cut| {
        text.floor_char_boundary(cut as usize) as u32
    });
    RopeSegment2D::from(text)
        .split_at_sorted_bytes(&cuts)
        .into_iter()
        .map(RopeChunk)
        .collect()
}

impl<U: TextUnit> ReadTextPosition<AbsolutePosition<U>, U> for SumTree<RopeChunk>
where
    TextMetadata: SizeIn<U>,
{
    fn read_position(&self, position: AbsolutePosition<U>) -> U {
        let at = position.raw;
        assert!(at < self.size_in::<U>(), "position has no text");
        let (chunk, base) = self
            .locate(at, true, SizeIn::<U>::size_in)
            .expect("in bounds");
        U::new_at_native_position_in(self.get(chunk).as_str(), at - base)
    }
}

impl<U: TextUnit> ReadTextSpan<BoundsSpan<AbsolutePosition<U>>> for SumTree<RopeChunk>
where
    TextMetadata: SizeIn<U>,
{
    fn read_span(&self, span: BoundsSpan<AbsolutePosition<U>>) -> String {
        let mut out = String::new();
        self.read_into(span, &mut out);
        out
    }

    fn read_span_into(&self, span: BoundsSpan<AbsolutePosition<U>>, out: &mut String) {
        self.read_into(span, out);
    }
}

impl ReadTextSpan<Row> for SumTree<RopeChunk> {
    fn read_span(&self, row: Row) -> String {
        let mut out = String::new();
        self.read_into(self.row_bounds(row), &mut out);
        out
    }

    fn read_span_into(&self, row: Row, out: &mut String) {
        self.read_into(self.row_bounds(row), out);
    }
}

impl<U: TextUnit> ReadTextSpan<Point<U>> for SumTree<RopeChunk>
where
    TextMetadata: SizeIn<U>,
{
    fn read_span(&self, point: Point<U>) -> String {
        let mut out = String::new();
        self.read_into(self.point_bounds(point), &mut out);
        out
    }

    fn read_span_into(&self, point: Point<U>, out: &mut String) {
        self.read_into(self.point_bounds(point), out);
    }
}

impl SumTree<RopeChunk> {
    fn replace_in_chunk(&mut self, chunk: LeafIndex, range: Range<u32>, text: &str) {
        self.update_delta(chunk, |chunk| {
            let removed = &chunk.as_str()[range.start as usize..range.end as usize];
            let delta = ChunkDelta(ChunkCounts::replacement_delta(removed, text));
            chunk.replace_text(range, text);
            delta
        });
    }

    fn replace_many(&mut self, edits: Vec<(Range<usize>, Vec<RopeChunk>)>) {
        for (range, chunks) in edits.into_iter().rev() {
            self.replace(range, chunks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::unit::Utf16Unit, rope::SumTreeRope};

    #[test]
    fn standalone_rope_edits_and_reads_across_utf8_chunks() {
        let mut text = "a🙂é\n".repeat(1500);
        let mut rope = SumTreeRope::from_text(text.clone());
        assert!(rope.chunk_count() > 1);
        let utf16 = AbsolutePosition::<Utf16Unit>::new;
        assert_eq!(rope.try_insert(utf16(2), "z"), Err(EditError::InvalidSplit));
        assert_eq!(rope.read_position(utf16(2)).to_raw(), 0xde42);
        assert_eq!(rope.read_span(Row::new(1000)), "a🙂é");

        let byte = AbsolutePosition::<ByteUnit>::new;
        rope.replace(BoundsSpan::new(byte(10_000), byte(88)), "λ\n");
        text.replace_range(88..10_000, "λ\n");
        assert_eq!(
            rope.read_span(BoundsSpan::new(byte(0), byte(text.len() as u32))),
            text
        );
        rope.index.visit(0..rope.chunk_count(), |_, chunk| {
            assert!(chunk.as_str().len() <= MAX_LEAF_WEIGHT);
        });
    }
}
