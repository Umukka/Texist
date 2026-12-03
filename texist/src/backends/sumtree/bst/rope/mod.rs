//! BST-backed rope segments, summaries, text reads, and edit adapters.
//!
//! Leaves own UTF-8 text and compose byte, scalar, and UTF-16 metadata. 2D
//! segments additionally summarize LF rows; CR remains ordinary content.
//! Both rope dimensions reuse AnchorBst ownership and editing semantics.
//! Splits use byte boundaries; typed positions select their resolution units.

use crate::{
    backends::{AnchorBst, BackendEditError as EditError, BstAnchor as Anchor},
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, Extent, LineEnd, LineStart,
        LoadFromReader, Point, PositionError, ReadTextPosition, ReadTextSpan, ReplaceTextError,
        Row, TextEdit, TextEditBatch, TextLineCount, TextLineIndex, TextOffset, TextPosition,
        TextPositionBatch, VisitTextLines, WriteText,
        anchor::{PositionResolution, SpanResolution},
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{LineSummary, Segment, SizeIn, bst::LineLookup},
};
use std::ops::Range;

mod cursor;
pub use cursor::BstRopeMutationCursor;
pub(in crate::backends) mod segment;

#[cfg(test)]
mod test;

#[cfg(test)]
use crate::model::TextSpanBatch;
use segment::{RopeSegment1D, RopeSegment2D};

/// An anchor-aware BST rope with byte, scalar, and UTF-16 summaries and 1,024-byte leaves.
pub type RopeBst1D = AnchorBst<RopeSegment1D, 1024>;
/// An anchor-aware BST rope with LF row/column lookup and 1,024-byte leaves.
pub type RopeBst2D = AnchorBst<RopeSegment2D, 1024>;

// Text supplies all unit and line metadata. Each adapter resolves its inputs
// and delegates ownership, affinity, and topology changes to the shared edits.
/// Generate text-edit adapters for the 1D and 2D rope aliases.
macro_rules! rope_edits {
    ($segment:ty) => {
        impl<const MAX_WEIGHT: u32> crate::backends::query::QueryChunks
            for AnchorBst<$segment, MAX_WEIGHT>
        {
            fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
                let (base, leaves) = self.bst().segments_from_byte(start);
                (base, leaves.map(<$segment>::as_str))
            }
        }

        impl<const MAX_WEIGHT: u32> crate::backends::ReplaceByteSpan for AnchorBst<$segment, MAX_WEIGHT> {
            fn replace_byte_span(
                &mut self,
                bounds: BoundsSpan<AbsolutePosition<ByteUnit>>,
                content: &str,
            ) -> Result<Box<str>, ReplaceTextError> {
                let removed = self.try_read_span(bounds.clone())?.into_boxed_str();
                self.try_replace::<ByteUnit>(bounds, content)
                    .map_err(crate::backends::replace_error)?;
                Ok(removed)
            }
        }

        impl<U: TextUnit, const MAX_WEIGHT: u32> crate::model::EditText<U>
            for AnchorBst<$segment, MAX_WEIGHT>
        where
            <$segment as Segment>::Summary: SizeIn<U>,
        {
            fn try_apply_edit<P: TextPosition>(
                &mut self,
                edit: TextEdit<'_, P, U>,
            ) -> Result<Box<str>, ReplaceTextError>
            where
                Self: PositionResolution<P, U> + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
            {
                let position = self
                    .try_resolve_position(edit.base)
                    .map_err(ReplaceTextError::from)?;
                let end = position
                    .checked_shift(edit.offset)
                    .ok_or(ReplaceTextError::OutOfBounds)?;
                let bounds = BoundsSpan::new(position, end);
                let deleted = self
                    .try_read_span(bounds.clone())
                    .map_err(ReplaceTextError::from)?;
                AnchorBst::<$segment, MAX_WEIGHT>::try_apply_edit::<U>(
                    self,
                    position,
                    edit.offset,
                    edit.content,
                )
                .map_err(crate::backends::replace_error)?;
                Ok(deleted.into_boxed_str())
            }

            fn try_apply_transaction(
                &mut self,
                transaction: &crate::model::TextTransaction<U>,
            ) -> Result<Vec<Box<str>>, ReplaceTextError> {
                crate::model::apply_text_transaction(
                    self,
                    transaction,
                    self.bst().byte_len(),
                    |rope, position| {
                        if position.raw > rope.bst().size_in::<U>() {
                            return Err(ReplaceTextError::OutOfBounds);
                        }
                        rope.bst()
                            .byte_position_in_bounds::<U>(position.raw)
                            .map_err(|error| crate::backends::replace_error(error.into()))
                    },
                    crate::backends::ReplaceByteSpan::replace_byte_span,
                )
            }

            fn try_apply_batch<B: TextPositionBatch>(
                &mut self,
                edit: TextEditBatch<'_, B, U>,
            ) -> Result<Vec<Box<str>>, BatchTextEditError>
            where
                Self: PositionResolution<B::Member, U>
                    + ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
            {
                let count = edit.positions.len();
                let mut positions = Vec::with_capacity(count as usize);
                let mut spans = Vec::with_capacity(count as usize);
                for index in 0..count {
                    let position = self
                        .try_resolve_position(edit.positions.get(index))
                        .map_err(|error| BatchTextEditError::Edit(error.into()))?;
                    let end = position
                        .checked_shift(edit.offset)
                        .ok_or(BatchTextEditError::Edit(ReplaceTextError::OutOfBounds))?;
                    positions.push(position);
                    spans.push((BoundsSpan::new(position, end).normalized(), index as usize));
                }
                spans.sort_by_key(|(span, _)| (span.start.raw, span.end.raw));
                let mut deleted: Vec<Option<Box<str>>> = (0..count).map(|_| None).collect();
                for (span, index) in &spans {
                    deleted[*index] = Some(
                        self.try_read_span(span.clone())
                            .map_err(|error| BatchTextEditError::Edit(error.into()))?
                            .into_boxed_str(),
                    );
                }
                let starts = crate::model::PositionSliceBatch::new(&positions);
                AnchorBst::<$segment, MAX_WEIGHT>::try_batch_apply_edit::<U, _>(
                    self,
                    &starts,
                    edit.offset,
                    edit.content,
                )
                .map_err(crate::backends::batch_edit_error)?;
                Ok(deleted.into_iter().map(Option::unwrap).collect())
            }
        }

        impl<const MAX_WEIGHT: u32> AnchorBst<$segment, MAX_WEIGHT> {
            /// Construct an anchor-empty rope owning the supplied UTF-8 text.
            pub fn from_text(text: impl Into<String>) -> Self {
                Self::with_root(<$segment>::from(text.into()))
            }

            /// Insert at an absolute coordinate, returning input errors before editing.
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn try_insert<U: TextUnit>(
                &mut self,
                pos: AbsolutePosition<U>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                let text = Self::checked_edit_segment(text.into())?;
                self.try_insert_segment_at::<U>(pos.raw, text)
            }

            /// Delete checked absolute bounds. A seam with too many retained
            /// anchors is rejected before removing text or changing ownership.
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn try_delete<U: TextUnit>(
                &mut self,
                bounds: BoundsSpan<AbsolutePosition<U>>,
            ) -> Result<(), EditError>
            where
                <$segment as Segment>::Summary: SizeIn<U>,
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
            pub(crate) fn try_replace<U: TextUnit>(
                &mut self,
                bounds: BoundsSpan<AbsolutePosition<U>>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                <$segment as Segment>::Summary: SizeIn<U>,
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
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn try_batch_replace<U: TextUnit, B>(
                &mut self,
                spans: &B,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                B: TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
                <$segment as Segment>::Summary: SizeIn<U>,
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
            pub(crate) fn try_apply_edit<U: TextUnit>(
                &mut self,
                pos: AbsolutePosition<U>,
                selection: TextOffset<U>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                let end = pos.checked_shift(selection).ok_or(EditError::OutOfBounds)?;
                self.try_replace(BoundsSpan::new(pos, end), text)
            }

            /// Replace selections from snapshot coordinates. As with
            /// `try_batch_replace`, a structural error can leave edits to its right applied.
            pub(crate) fn try_batch_apply_edit<U: TextUnit, B>(
                &mut self,
                positions: &B,
                selection: TextOffset<U>,
                text: impl Into<String>,
            ) -> Result<(), EditError>
            where
                B: TextPositionBatch<Member = AbsolutePosition<U>>,
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                let text = Self::checked_edit_segment(text.into())?;
                let ranges = (0..positions.len())
                    .map(|i| {
                        let start = positions.get(i);
                        let end = start
                            .checked_shift(selection)
                            .ok_or(EditError::OutOfBounds)?;
                        let bounds = BoundsSpan::new(start, end).normalized();
                        Ok((bounds.start.raw, bounds.end.raw))
                    })
                    .collect::<Result<_, EditError>>()?;
                self.try_replace_segment_ranges::<U>(ranges, text, <$segment>::default)
            }

            fn checked_edit_segment(text: String) -> Result<$segment, EditError> {
                u32::try_from(text.len()).map_err(|_| EditError::SizeOverflow)?;
                Ok(<$segment>::from(text))
            }

            /// Insert text at a position measured in U. When the position is
            /// an anchor, select U explicitly, e.g. insert_or_panic::<ByteUnit, _>.
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn insert_or_panic<U: TextUnit, P: TextPosition>(
                &mut self,
                pos: P,
                text: impl Into<String>,
            ) where
                Self: PositionResolution<P, U>,
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                let position = self.resolve_position(pos).raw;
                self.insert_segment_at::<U>(position, <$segment>::from(text.into()));
            }

            /// Delete normalized bounds, destroying included anchors and their
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn delete_or_panic<U: TextUnit, T>(&mut self, span: T)
            where
                Self: SpanResolution<T, U>,
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                self.delete_span_content::<T, U>(span, <$segment>::default);
            }

            /// Resolve both endpoints before mutation and replace normalized bounds using the shared edit implementation.
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn replace_or_panic<U: TextUnit, T>(
                &mut self,
                span: T,
                text: impl Into<String>,
            ) where
                Self: SpanResolution<T, U>,
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                self.replace_span_with_segment::<T, U>(
                    span,
                    <$segment>::from(text.into()),
                    <$segment>::default,
                );
            }

            /// Replace each snapshot span with the same text. Nonempty spans
            /// may touch but cannot overlap; duplicate insertions are allowed.
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn batch_replace_or_panic<U: TextUnit, B: TextSpanBatch>(
                &mut self,
                spans: &B,
                text: impl Into<String>,
            ) where
                Self: SpanResolution<B::Member, U>,
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                self.batch_replace_spans_with_segment::<B, U>(
                    spans,
                    <$segment>::from(text.into()),
                    <$segment>::default,
                );
            }

            /// Resolve every position against the original document. Selections
            /// must not overlap; edits are applied from right to left.
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) fn batch_apply_edit_or_panic<U: TextUnit, B: TextPositionBatch>(
                &mut self,
                positions: &B,
                selection_offset: TextOffset<U>,
                text: impl Into<String>,
            ) where
                Self: PositionResolution<B::Member, U>,
                <$segment as Segment>::Summary: SizeIn<U>,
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

macro_rules! rope_io {
    ($segment:ty) => {
        impl<const MAX_WEIGHT: u32> LoadFromReader for AnchorBst<$segment, MAX_WEIGHT> {
            fn try_from_reader(mut reader: impl std::io::Read) -> std::io::Result<Self> {
                let mut text = String::new();
                reader.read_to_string(&mut text)?;
                if u32::try_from(text.len()).is_err() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "text exceeds the model's maximum size",
                    ));
                }
                Ok(Self::from_text(text))
            }
        }

        impl<const MAX_WEIGHT: u32> WriteText for AnchorBst<$segment, MAX_WEIGHT>
        where
            <$segment as Segment>::Summary: SizeIn<ByteUnit>,
        {
            fn try_write_to(&self, mut writer: impl std::io::Write) -> std::io::Result<()> {
                let mut error = None;
                let end = self.size_in::<ByteUnit>().raw;
                self.bst()
                    .visit_segments_in_bounds::<ByteUnit>(0, end, |segment, range| {
                        if error.is_none() {
                            error = writer
                                .write_all(
                                    &segment.as_str()[range.start as usize..range.end as usize]
                                        .as_bytes(),
                                )
                                .err();
                        }
                    });
                error.map_or(Ok(()), Err)
            }
        }
    };
}

rope_io!(RopeSegment1D);
rope_io!(RopeSegment2D);

impl<const MAX_WEIGHT: u32> AnchorBst<RopeSegment1D, MAX_WEIGHT>
where
    RopeSegment1D: Segment,
    <RopeSegment1D as Segment>::Summary: SizeIn<ByteUnit>,
{
    fn try_row_bounds(&self, target: Row) -> Option<BoundsSpan<AbsolutePosition<ByteUnit>>> {
        let mut row = 0_u32;
        let mut row_start = 0_u32;
        let mut base = 0_u32;
        let mut found = None;
        let end = self.size_in::<ByteUnit>().raw;
        self.bst()
            .visit_segments_in_bounds::<ByteUnit>(0, end, |segment, range| {
                if found.is_some() {
                    return;
                }
                let text = &segment.as_str()[range.start as usize..range.end as usize];
                for (offset, byte) in text.bytes().enumerate() {
                    if byte == b'\n' {
                        let position = base + offset as u32;
                        if row == target.get() {
                            found = Some((row_start, position));
                            return;
                        }
                        row = row.saturating_add(1);
                        row_start = position + 1;
                    }
                }
                base += text.len() as u32;
            });
        let (start, end) = match found {
            Some(bounds) => bounds,
            None if row == target.get() => (row_start, self.size_in::<ByteUnit>().raw),
            None => return None,
        };
        Some(BoundsSpan::new(
            AbsolutePosition::new(start),
            AbsolutePosition::new(end),
        ))
    }
}

impl<const MAX_WEIGHT: u32> ReadTextSpan<Row> for AnchorBst<RopeSegment1D, MAX_WEIGHT>
where
    RopeSegment1D: Segment,
    <RopeSegment1D as Segment>::Summary: SizeIn<ByteUnit>,
{
    fn try_read_span_into(&self, row: Row, out: &mut String) -> Result<(), PositionError> {
        let bounds = self.try_row_bounds(row).ok_or(PositionError::OutOfBounds)?;
        <Self as ReadTextSpan<BoundsSpan<AbsolutePosition<ByteUnit>>>>::try_read_span_into(
            self, bounds, out,
        )
    }
}

impl<const MAX_WEIGHT: u32> TextLineCount for AnchorBst<RopeSegment1D, MAX_WEIGHT>
where
    RopeSegment1D: Segment,
    <RopeSegment1D as Segment>::Summary: SizeIn<ByteUnit>,
{
    fn line_count(&self) -> u32 {
        let mut line_breaks = 0_u32;
        let end = self.size_in::<ByteUnit>().raw;
        self.bst()
            .visit_segments_in_bounds::<ByteUnit>(0, end, |segment, range| {
                let text = &segment.as_str()[range.start as usize..range.end as usize];
                line_breaks = line_breaks
                    .saturating_add(memchr::memchr_iter(b'\n', text.as_bytes()).count() as u32);
            });
        line_breaks.saturating_add(1)
    }
}

impl<const MAX_WEIGHT: u32> VisitTextLines for AnchorBst<RopeSegment1D, MAX_WEIGHT>
where
    <RopeSegment1D as Segment>::Summary: SizeIn<ByteUnit>,
{
    fn try_read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), PositionError> {
        if lines.start > lines.end {
            return Err(PositionError::OutOfBounds);
        }

        let mut selected = String::new();
        let mut selected_ranges = Vec::new();
        let mut row = 0_u32;
        let mut selected_line_start = None;
        let end = self.size_in::<ByteUnit>().raw;
        self.bst()
            .visit_segments_in_bounds::<ByteUnit>(0, end, |segment, range| {
                let text = &segment.as_str()[range.start as usize..range.end as usize];
                let mut part_start = 0;
                for (offset, byte) in text.bytes().enumerate() {
                    if byte != b'\n' {
                        continue;
                    }
                    if lines.start <= row && row < lines.end {
                        if selected_line_start.is_none() {
                            if !selected_ranges.is_empty() {
                                selected.push('\n');
                            }
                            selected_line_start = Some(selected.len());
                        }
                        selected.push_str(&text[part_start..offset]);
                        selected_ranges.push(selected_line_start.take().unwrap()..selected.len());
                    }
                    row = row.saturating_add(1);
                    part_start = offset + 1;
                }
                if part_start < text.len() && lines.start <= row && row < lines.end {
                    if selected_line_start.is_none() {
                        if !selected_ranges.is_empty() {
                            selected.push('\n');
                        }
                        selected_line_start = Some(selected.len());
                    }
                    selected.push_str(&text[part_start..]);
                }
            });

        let line_count = row.saturating_add(1);
        if lines.end > line_count {
            return Err(PositionError::OutOfBounds);
        }
        if lines.start <= row && row < lines.end {
            if selected_line_start.is_none() {
                if !selected_ranges.is_empty() {
                    selected.push('\n');
                }
                selected_line_start = Some(selected.len());
            }
            selected_ranges.push(selected_line_start.take().unwrap()..selected.len());
        }

        let base = out.len();
        out.push_str(&selected);
        line_ranges.extend(
            selected_ranges
                .into_iter()
                .map(|range| base + range.start..base + range.end),
        );
        Ok(())
    }
}

impl<const MAX_WEIGHT: u32> TextLineCount for AnchorBst<RopeSegment2D, MAX_WEIGHT>
where
    RopeSegment2D: Segment,
    <RopeSegment2D as Segment>::Summary: LineSummary,
{
    fn line_count(&self) -> u32 {
        self.bst().line_breaks().saturating_add(1)
    }
}

impl<const MAX_WEIGHT: u32, U: TextUnit> TextLineIndex<U> for AnchorBst<RopeSegment2D, MAX_WEIGHT>
where
    RopeSegment2D: LineLookup<U>,
    <RopeSegment2D as Segment>::Summary: LineSummary + SizeIn<U>,
{
    fn try_line_at(&self, position: AbsolutePosition<U>) -> Result<Row, PositionError> {
        self.bst()
            .line_at::<U>(position.raw)
            .map(Row::new)
            .ok_or(PositionError::OutOfBounds)
    }
}

impl<const MAX_WEIGHT: u32, U: TextUnit> TextLineIndex<U> for AnchorBst<RopeSegment1D, MAX_WEIGHT>
where
    RopeSegment1D: Segment,
    <RopeSegment1D as Segment>::Summary: SizeIn<U> + SizeIn<ByteUnit>,
{
    fn try_line_at(&self, position: AbsolutePosition<U>) -> Result<Row, PositionError> {
        if position.raw > self.size_in::<U>().raw {
            return Err(PositionError::OutOfBounds);
        }

        let mut units_before = 0_u32;
        let mut line = 0_u32;
        let mut found = None;
        let byte_end = self.size_in::<ByteUnit>().raw;
        self.bst()
            .visit_segments_in_bounds::<ByteUnit>(0, byte_end, |segment, range| {
                if found.is_some() {
                    return;
                }
                let text = &segment.as_str()[range.start as usize..range.end as usize];
                let size = U::try_measure_str(text).expect("text size overflow");
                if position.raw <= units_before + size {
                    found = Some(Row::new(
                        line + crate::backends::text::line_breaks_before::<U>(
                            text,
                            position.raw - units_before,
                        ),
                    ));
                } else {
                    units_before += size;
                    line += memchr::memchr_iter(b'\n', text.as_bytes()).count() as u32;
                }
            });
        Ok(found.unwrap_or_else(|| Row::new(line)))
    }
}

impl<const MAX_WEIGHT: u32> VisitTextLines for AnchorBst<RopeSegment2D, MAX_WEIGHT>
where
    <RopeSegment2D as Segment>::Summary: LineSummary + SizeIn<ByteUnit>,
{
    fn try_read_lines_into(
        &self,
        lines: Range<u32>,
        out: &mut String,
        line_ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), PositionError> {
        if lines.start > lines.end || lines.end > self.line_count() {
            return Err(PositionError::OutOfBounds);
        }
        if lines.is_empty() {
            return Ok(());
        }

        let first = self
            .bst()
            .try_resolve_line_bounds::<ByteUnit>(lines.start)
            .ok_or(PositionError::OutOfBounds)?
            .0;
        let last = self
            .bst()
            .try_resolve_line_bounds::<ByteUnit>(lines.end - 1)
            .ok_or(PositionError::OutOfBounds)?
            .1;

        let original_text_len = out.len();
        let original_ranges_len = line_ranges.len();
        let bounds = BoundsSpan::new(AbsolutePosition::new(first), AbsolutePosition::new(last));
        if let Err(error) =
            <Self as ReadTextSpan<BoundsSpan<AbsolutePosition<ByteUnit>>>>::try_read_span_into(
                self, bounds, out,
            )
        {
            out.truncate(original_text_len);
            line_ranges.truncate(original_ranges_len);
            return Err(error);
        }
        if let Err(error) = crate::model::append_line_ranges(
            &out[original_text_len..],
            original_text_len,
            lines.end - lines.start,
            line_ranges,
        ) {
            out.truncate(original_text_len);
            line_ranges.truncate(original_ranges_len);
            return Err(error);
        }
        Ok(())
    }
}

/// Implement each supported span directly in its traversal coordinate.
macro_rules! rope_span_read {
    ($segment:ty, [$($parameter:tt)*] $span:ty, $unit:ty) => {
        impl<const MAX_WEIGHT: u32, $($parameter)*> ReadTextSpan<$span>
            for AnchorBst<$segment, MAX_WEIGHT>
        where
            Self: SpanResolution<$span, $unit>,
            <$segment as Segment>::Summary: SizeIn<$unit>,
        {
            fn read_span(&self, span: $span) -> String {
                let mut out = String::new();
                self.read_span_into(span, &mut out);
                out
            }

            fn try_read_span_into(&self, span: $span, out: &mut String) -> Result<(), PositionError> {
                let bounds = self.try_resolve_span(span)?.normalized();
                let start_len = out.len();
                let result = self.bst().try_visit_segments_in_bounds::<$unit>(
                    bounds.start.raw, bounds.end.raw, |segment, range| {
                        out.push_str(&segment.as_str()[range.start as usize..range.end as usize]);
                    },
                );
                if result.is_err() { out.truncate(start_len); }
                result.map_err(Into::into)
            }

            fn read_span_into(&self, span: $span, out: &mut String) {
                self.append_resolved_span::<$unit>(self.resolve_span(span), out);
            }
        }
    };
}

/// Generate UTF-8 span and native-unit reads for each concrete rope segment type.
macro_rules! rope_reads {
    ($segment:ty) => {
        rope_span_read!($segment, [P: TextPosition + Into<Anchor>] BoundsSpan<P>, ByteUnit);
        rope_span_read!($segment, [U: TextUnit] BoundsSpan<AbsolutePosition<U>>, U);
        rope_span_read!($segment, [P: TextPosition, U: TextUnit] BoundsSpan<Extent<P, U>>, U);
        rope_span_read!($segment, [P: TextPosition, U: TextUnit] Extent<P, U>, U);

        impl<const MAX_WEIGHT: u32> AnchorBst<$segment, MAX_WEIGHT> {
            fn append_resolved_span<U: TextUnit>(
                &self,
                bounds: BoundsSpan<AbsolutePosition<U>>,
                out: &mut String,
            )
            where
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                let bounds = bounds.normalized();
                let (start, end) = (bounds.start.raw, bounds.end.raw);
                out.reserve((end - start) as usize);
                self.bst().visit_segments_in_bounds::<U>(start, end, |segment, range| {
                    out.push_str(&segment.as_str()[range.start as usize..range.end as usize]);
                });
            }
        }

        impl<P: TextPosition, U: TextUnit, const MAX_WEIGHT: u32> ReadTextPosition<P, U>
            for AnchorBst<$segment, MAX_WEIGHT>
        where
            Self: PositionResolution<P, U>,
            <$segment as Segment>::Summary: SizeIn<U>,
        {
            /// Resolve pos in U and read one native unit from its containing leaf without allocating a string.
            fn try_read_position(&self, pos: P) -> Result<U, PositionError> {
                let position = self.try_resolve_position(pos)?.raw;
                let (segment, offset) = self.bst().try_segment_at_position::<U>(position)
                    .ok_or(PositionError::OutOfBounds)?;
                U::try_new_at_native_position_in(segment.as_str(), offset).ok_or(PositionError::OutOfBounds)
            }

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
rope_span_read!(RopeSegment2D, [U: TextUnit] BoundsSpan<Point<U>>, U);
rope_span_read!(RopeSegment2D, [] BoundsSpan<LineStart>, ByteUnit);
rope_span_read!(RopeSegment2D, [] BoundsSpan<LineEnd>, ByteUnit);
rope_span_read!(RopeSegment2D, [U: TextUnit] Point<U>, U);
rope_span_read!(RopeSegment2D, [] Row, ByteUnit);
