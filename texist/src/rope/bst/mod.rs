//! BST-backed rope segments, summaries, text reads, and edit adapters.
//!
//! Leaves own UTF-8 text and compose byte, scalar, and UTF-16 metadata. 2D
//! segments additionally summarize LF rows; CR remains ordinary content.
//! Both rope dimensions reuse AnchorBst ownership and editing semantics.
//! Splits use byte boundaries; typed positions select their resolution units.

use crate::{
    anchor::bst::{Anchor, AnchorBst, Pair},
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, Extent, LineEnd, LineStart, OffsetSpan,
        Point, PositionError, ReadTextPosition, ReadTextSpan, ReplaceTextError, Row, TextEditBatch,
        TextOffset, TextPosition, TextPositionBatch, TextSpan, TextSpanBatch,
        anchor::{PositionResolution, SpanResolution},
        unit::{ByteUnit, TextUnit},
    },
    sumtree::Segment,
};

pub mod segment;

#[cfg(test)]
mod test;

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
        impl<U: TextUnit, const MAX_WEIGHT: u32> crate::model::EditText<U>
            for AnchorBst<$segment, MAX_WEIGHT>
        where
            <$segment as Segment>::Summary: SizeIn<U>,
        {
            fn try_replace(
                &mut self,
                span: BoundsSpan<AbsolutePosition<U>>,
                text: &str,
            ) -> Result<(), ReplaceTextError> {
                self.try_replace(span, text)
                    .map_err(crate::rope::replace_error)
            }

            fn try_batch_replace(
                &mut self,
                spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
                text: &str,
            ) -> Result<(), BatchTextEditError> {
                self.try_batch_replace(spans, text)
                    .map_err(crate::rope::batch_edit_error)
            }

            fn try_apply_batch(
                &mut self,
                edit: TextEditBatch<'_, impl TextPositionBatch<Member = AbsolutePosition<U>>, U>,
            ) -> Result<(), BatchTextEditError> {
                self.try_batch_apply_edit(edit.positions, edit.selection_offset, edit.replacement)
                    .map_err(crate::rope::batch_edit_error)
            }
        }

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
                <$segment as Segment>::Summary: SizeIn<U>,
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
            pub fn try_replace<U: TextUnit>(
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
            pub fn try_batch_replace<U: TextUnit, B>(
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
            pub fn try_apply_edit<U: TextUnit>(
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
            pub fn try_batch_apply_edit<U: TextUnit, B>(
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
            pub fn insert_or_panic<U: TextUnit, P: TextPosition>(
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
            /// owning pairs according to the shared deletion semantics.
            pub fn delete_or_panic<U: TextUnit, T: TextSpan>(&mut self, span: T)
            where
                Self: SpanResolution<T, U>,
                <$segment as Segment>::Summary: SizeIn<U>,
            {
                self.delete_span_content::<T, U>(span, <$segment>::default);
            }

            /// Resolve both endpoints before mutation and replace normalized bounds using the shared edit implementation.
            pub fn replace_or_panic<U: TextUnit, T: TextSpan>(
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
            pub fn batch_replace_or_panic<U: TextUnit, B: TextSpanBatch>(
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

            /// Replace the selection between pos and pos + selection_offset.
            /// The offset and the input position use U.
            pub fn apply_edit_or_panic<U: TextUnit, P: TextPosition>(
                &mut self,
                pos: P,
                selection_offset: TextOffset<U>,
                text: impl Into<String>,
            ) where
                Self: PositionResolution<P, U>,
                <$segment as Segment>::Summary: SizeIn<U>,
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
            pub fn batch_apply_edit_or_panic<U: TextUnit, B: TextPositionBatch>(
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
                let result = self.bst().try_visit_segments_in_span::<$unit>(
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
        rope_span_read!($segment, [P: TextPosition, U: TextUnit] OffsetSpan<P, U>, U);
        rope_span_read!($segment, [P: TextPosition, U: TextUnit] Extent<P, U>, U);
        rope_span_read!($segment, [] Pair, ByteUnit);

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
                assert!(end <= self.bst().size_in::<U>(), "span is out of bounds");
                out.reserve((end - start) as usize);
                self.bst().visit_segments_in_span::<U>(start, end, |segment, range| {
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
