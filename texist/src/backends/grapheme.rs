//! Grapheme coordinates need context across storage boundaries.

use unicode_segmentation::UnicodeSegmentation;

use super::{
    AdaptiveSumTreeRope, AnchorBst, AnchorFenwickAnchor, AnchoredAdaptiveSumTreeRope,
    AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope, AnchoredFixedSumTreeRope2D,
    AnchoredRopeFenwick, AnchoredRopeFenwick2D, BstAnchor, ChunkCounts, FixedSumTreeAnchor,
    FixedSumTreeRope, FixedSumTreeRope2D, ReplaceByteSpan, RopeFenwick, RopeFenwick2D, RopeRows,
    RopeSegment1D, RopeSegment2D, SumTreeAnchor, TextSnapshot, query::QueryChunks,
};
use crate::{
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, Extent, LineEnd, LineStart,
        Point, PositionError, PositionResolution, PositionSliceBatch, ReadTextPosition,
        ReadTextSpan, ReplaceTextError, Row, TextEdit, TextEditBatch, TextLength, TextLineIndex,
        TextPosition, TextPositionBatch, TextSize, TextTransaction, TextTransactionBuildError,
        TextTransactionBuilder,
        anchor::{
            AnchorAffinity, AnchorDeleteBehaviour, AnchorHandle, CreateAnchor, MoveAnchorTo,
            MoveAnchorToError, SpanResolution,
        },
        unit::{ByteUnit, CharUnit, GraphemeUnit, TextUnit, Utf16Unit},
    },
    sumtree::Segment,
};

// A backend may expose a whole document as one piece. Bound the lookahead
// even when its storage has no chunk boundaries near the requested position.
fn pieces(rope: &(impl QueryChunks + ?Sized)) -> impl Iterator<Item = &str> {
    const MAX_PIECE_BYTES: usize = 4096;
    rope.raw_query_chunks(0).1.flat_map(|mut chunk| {
        std::iter::from_fn(move || {
            if chunk.is_empty() {
                return None;
            }
            let end = chunk.floor_char_boundary(MAX_PIECE_BYTES.min(chunk.len()));
            let (head, tail) = chunk.split_at(end);
            chunk = tail;
            Some(head)
        })
    })
}

/// Visit confirmed cluster boundaries, including EOF. The last cluster in a
/// buffer is held over until we can check whether the next piece extends it.
fn boundaries(rope: &(impl QueryChunks + ?Sized)) -> impl Iterator<Item = u32> {
    let mut chunks = pieces(rope).fuse();
    let mut buffer = String::new();
    let mut base = 0;
    let mut confirmed = Vec::new();
    let mut next = 0;
    let mut retained = 0;
    let mut eof = false;

    std::iter::from_fn(move || {
        loop {
            if let Some(&byte) = confirmed.get(next) {
                next += 1;
                return Some(base + byte as u32);
            }
            if eof {
                return None;
            }
            buffer.drain(..retained);
            base += retained as u32;
            // Grow geometrically when a single cluster spans many pieces so
            // resegmentation remains linear in the total text visited.
            let target = buffer.len().saturating_mul(2).max(1);
            while buffer.len() < target {
                match chunks.next() {
                    Some(chunk) => buffer.push_str(chunk),
                    None => {
                        eof = true;
                        break;
                    }
                }
            }
            confirmed.clear();
            confirmed.extend(buffer.grapheme_indices(true).map(|(byte, _)| byte));
            if eof {
                confirmed.push(buffer.len());
            } else {
                retained = confirmed.pop().expect("nonempty grapheme buffer");
            }
            next = 0;
        }
    })
}

pub(super) fn byte_at(
    rope: &(impl QueryChunks + ?Sized),
    position: AbsolutePosition<GraphemeUnit>,
) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
    if position.raw == 0 {
        return Ok(ByteUnit::position(0));
    }
    boundaries(rope)
        .nth(position.raw as usize)
        .map(ByteUnit::position)
        .ok_or(PositionError::OutOfBounds)
}

fn at_byte(
    rope: &(impl QueryChunks + ?Sized),
    position: AbsolutePosition<ByteUnit>,
) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
    if position.raw == 0 {
        return Ok(GraphemeUnit::position(0));
    }
    for (index, byte) in boundaries(rope).enumerate() {
        match byte.cmp(&position.raw) {
            std::cmp::Ordering::Equal => return Ok(GraphemeUnit::position(index as u32)),
            std::cmp::Ordering::Greater => return Err(PositionError::InvalidSplit),
            std::cmp::Ordering::Less => {}
        }
    }
    Err(PositionError::OutOfBounds)
}

fn byte_bounds(
    rope: &impl QueryChunks,
    span: BoundsSpan<AbsolutePosition<GraphemeUnit>>,
) -> Result<BoundsSpan<AbsolutePosition<ByteUnit>>, PositionError> {
    let span = span.normalized();
    let mut boundaries = boundaries(rope);
    let start = boundaries
        .nth(span.start.raw as usize)
        .ok_or(PositionError::OutOfBounds)?;
    let end = if span.is_empty() {
        start
    } else {
        boundaries
            .nth((span.end.raw - span.start.raw - 1) as usize)
            .ok_or(PositionError::OutOfBounds)?
    };
    Ok(BoundsSpan::new(
        ByteUnit::position(start),
        ByteUnit::position(end),
    ))
}

fn append_span(rope: &(impl QueryChunks + ?Sized), start: u32, end: u32, out: &mut String) {
    if start == end {
        return;
    }
    let mut remaining = (end - start) as usize;
    for chunk in rope.query_chunks(start) {
        let take = remaining.min(chunk.len());
        out.push_str(&chunk[..take]);
        remaining -= take;
        if remaining == 0 {
            break;
        }
    }
}

macro_rules! impl_grapheme_coordinates {
    ([$($generic:tt)*] $rope:ty) => {
        impl_additive_conversion!([$($generic)*] $rope, CharUnit);
        impl_additive_conversion!([$($generic)*] $rope, Utf16Unit);

        impl<$($generic)*> TextLength<GraphemeUnit> for $rope {
            fn size_in(&self) -> TextSize<GraphemeUnit> {
                GraphemeUnit::size((boundaries(self).count() - 1) as u32)
            }
        }

        impl<$($generic)*> PositionResolution<AbsolutePosition<GraphemeUnit>, ByteUnit> for $rope {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<GraphemeUnit>,
            ) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
                byte_at(self, position)
            }
        }

        impl<$($generic)*> PositionResolution<AbsolutePosition<ByteUnit>, GraphemeUnit> for $rope {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<ByteUnit>,
            ) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                at_byte(self, position)
            }
        }

        impl<$($generic)*> PositionResolution<AbsolutePosition<GraphemeUnit>, GraphemeUnit> for $rope {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<GraphemeUnit>,
            ) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                byte_at(self, position).map(|_| position)
            }
        }

        impl<$($generic)*> ReadTextSpan<BoundsSpan<AbsolutePosition<GraphemeUnit>>> for $rope {
            fn try_read_span_into(
                &self,
                span: BoundsSpan<AbsolutePosition<GraphemeUnit>>,
                out: &mut String,
            ) -> Result<(), PositionError> {
                let bytes = byte_bounds(self, span)?;
                append_span(self, bytes.start.raw, bytes.end.raw, out);
                Ok(())
            }
        }

        impl<$($generic)*> ReadTextPosition<AbsolutePosition<GraphemeUnit>, GraphemeUnit> for $rope {
            fn try_read_position(
                &self,
                position: AbsolutePosition<GraphemeUnit>,
            ) -> Result<GraphemeUnit, PositionError> {
                let mut boundaries = boundaries(self);
                let start = boundaries.nth(position.raw as usize).ok_or(PositionError::OutOfBounds)?;
                let end = boundaries.next().ok_or(PositionError::OutOfBounds)?;
                let mut cluster = String::with_capacity((end - start) as usize);
                append_span(self, start, end, &mut cluster);
                Ok(GraphemeUnit::from_cluster(cluster.into_boxed_str()))
            }
        }

        impl<P: TextPosition, $($generic)*> PositionResolution<Extent<P, GraphemeUnit>, GraphemeUnit> for $rope
        where Self: PositionResolution<P, GraphemeUnit> {
            fn try_resolve_position(&self, extent: Extent<P, GraphemeUnit>) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                let position = self.try_resolve_position(extent.base)?;
                let end = position.checked_shift(extent.offset).ok_or(PositionError::OutOfBounds)?;
                byte_at(self, end).map(|_| end)
            }
        }

        impl<P: TextPosition, $($generic)*> PositionResolution<Extent<P, GraphemeUnit>, ByteUnit> for $rope
        where Self: PositionResolution<P, GraphemeUnit> {
            fn try_resolve_position(&self, extent: Extent<P, GraphemeUnit>) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
                let position: AbsolutePosition<GraphemeUnit> = PositionResolution::<Extent<P, GraphemeUnit>, GraphemeUnit>::try_resolve_position(self, extent)?;
                byte_at(self, position)
            }
        }

        impl<P: TextPosition, $($generic)*> ReadTextSpan<Extent<P, GraphemeUnit>> for $rope
        where Self: PositionResolution<P, GraphemeUnit> {
            fn try_read_span_into(&self, extent: Extent<P, GraphemeUnit>, out: &mut String) -> Result<(), PositionError> {
                let position = self.try_resolve_position(extent.base)?;
                let end = position.checked_shift(extent.offset).ok_or(PositionError::OutOfBounds)?;
                self.try_read_span_into(BoundsSpan::new(position, end), out)
            }
        }

        impl<P: TextPosition, $($generic)*> ReadTextSpan<BoundsSpan<Extent<P, GraphemeUnit>>> for $rope
        where Self: PositionResolution<P, GraphemeUnit> {
            fn try_read_span_into(&self, span: BoundsSpan<Extent<P, GraphemeUnit>>, out: &mut String) -> Result<(), PositionError> {
                let bounds: BoundsSpan<AbsolutePosition<GraphemeUnit>> = PositionResolution::<Extent<P, GraphemeUnit>, GraphemeUnit>::try_resolve_position_pair(self, span.start, span.end)?;
                self.try_read_span_into(bounds, out)
            }
        }
    };
}

impl<T: QueryChunks + ReplaceByteSpan + TextLength<ByteUnit>> EditText<GraphemeUnit> for T {
    fn try_apply_edit<P: TextPosition>(
        &mut self,
        edit: TextEdit<'_, P, GraphemeUnit>,
    ) -> Result<Box<str>, ReplaceTextError>
    where
        Self: PositionResolution<P, GraphemeUnit>,
    {
        let base = self.try_resolve_position(edit.base)?;
        let end = base
            .checked_shift(edit.offset)
            .ok_or(ReplaceTextError::OutOfBounds)?;
        let bounds = byte_bounds(self, BoundsSpan::new(base, end))?;
        self.replace_byte_span(bounds, edit.content)
    }

    fn try_apply_batch<B: TextPositionBatch>(
        &mut self,
        edit: TextEditBatch<'_, B, GraphemeUnit>,
    ) -> Result<Vec<Box<str>>, BatchTextEditError>
    where
        Self: PositionResolution<B::Member, GraphemeUnit>,
    {
        let mut positions = Vec::with_capacity(edit.positions.len() as usize);
        for index in 0..edit.positions.len() {
            let base = self
                .try_resolve_position(edit.positions.get(index))
                .map_err(|error| BatchTextEditError::Edit(error.into()))?;
            positions.push(base);
        }
        let mut builder = TextTransactionBuilder::new();
        let positions = PositionSliceBatch::new(&positions);
        builder.push_batch(TextEditBatch::new(&positions, edit.offset, edit.content));
        let transaction = builder.build().map_err(|error| match error {
            TextTransactionBuildError::OverlappingEdits { .. } => {
                BatchTextEditError::OverlappingEdits
            }
            TextTransactionBuildError::EndpointOutOfBounds { .. } => {
                BatchTextEditError::Edit(ReplaceTextError::OutOfBounds)
            }
        })?;
        EditText::<GraphemeUnit>::try_apply_transaction(self, &transaction)
            .map_err(BatchTextEditError::Edit)
    }

    fn try_apply_transaction(
        &mut self,
        transaction: &TextTransaction<GraphemeUnit>,
    ) -> Result<Vec<Box<str>>, ReplaceTextError> {
        // Visit only the prefix through the last endpoint, resolving each
        // distinct endpoint once against the original document.
        if transaction.is_empty() {
            return Ok(Vec::new());
        }
        let mut positions = Vec::with_capacity(transaction.len());
        {
            let mut boundaries = boundaries(self);
            let mut last_index = 0;
            let first_byte = boundaries.next().expect("document start");
            positions.push((0, first_byte));
            for (_, edit) in transaction.edits() {
                let end = edit
                    .base
                    .checked_shift(edit.offset)
                    .expect("validated transaction endpoint");
                let bounds = BoundsSpan::new(edit.base, end).normalized();
                for position in [bounds.start, bounds.end] {
                    if position.raw != last_index {
                        let byte = boundaries
                            .nth((position.raw - last_index - 1) as usize)
                            .ok_or(ReplaceTextError::OutOfBounds)?;
                        positions.push((position.raw, byte));
                        last_index = position.raw;
                    }
                }
            }
        }
        crate::model::apply_text_transaction(
            self,
            transaction,
            TextLength::<ByteUnit>::size_in(self).raw,
            |_, position| {
                let index = positions
                    .binary_search_by_key(&position.raw, |&(index, _)| index)
                    .expect("preflight resolved every endpoint");
                Ok(positions[index].1)
            },
            ReplaceByteSpan::replace_byte_span,
        )
    }
}

fn additive_byte_at<U: TextUnit>(
    rope: &(impl QueryChunks + ?Sized),
    position: AbsolutePosition<U>,
) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
    let mut remaining = position.raw;
    let mut base = 0;
    for chunk in pieces(rope) {
        let len = U::try_measure_str(chunk).expect("chunk size fits the document");
        if remaining <= len {
            return U::try_byte_position_in(chunk, remaining)
                .map(|byte| ByteUnit::position(base + byte))
                .ok_or(PositionError::InvalidSplit);
        }
        remaining -= len;
        base += chunk.len() as u32;
    }
    if remaining == 0 {
        Ok(ByteUnit::position(base))
    } else {
        Err(PositionError::OutOfBounds)
    }
}

fn additive_pos_at<U: TextUnit>(
    rope: &(impl QueryChunks + ?Sized),
    byte: u32,
) -> AbsolutePosition<U> {
    let mut remaining = byte as usize;
    let mut units = 0;
    for chunk in rope.raw_query_chunks(0).1 {
        let take = remaining.min(chunk.len());
        units += U::try_measure_str(&chunk[..take]).expect("chunk size fits the document");
        remaining -= take;
        if remaining == 0 {
            break;
        }
    }
    AbsolutePosition::new(units)
}

macro_rules! impl_additive_conversion {
    ([$($generic:tt)*] $rope:ty, $unit:ty) => {
        impl<$($generic)*> PositionResolution<AbsolutePosition<$unit>, GraphemeUnit> for $rope {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<$unit>,
            ) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                at_byte(self, additive_byte_at(self, position)?)
            }
        }

        impl<$($generic)*> PositionResolution<AbsolutePosition<GraphemeUnit>, $unit> for $rope {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<GraphemeUnit>,
            ) -> Result<AbsolutePosition<$unit>, PositionError> {
                Ok(additive_pos_at(self, byte_at(self, position)?.raw))
            }
        }
    };
}

fn line_start_byte(rope: &(impl QueryChunks + ?Sized), row: Row) -> Result<u32, PositionError> {
    let mut remaining = row.get() as usize;
    let mut base = 0;
    for chunk in rope.raw_query_chunks(0).1 {
        if remaining == 0 {
            return Ok(base);
        }
        let mut breaks = memchr::memchr_iter(b'\n', chunk.as_bytes());
        for at in &mut breaks {
            remaining -= 1;
            if remaining == 0 {
                return Ok(base + at as u32 + 1);
            }
        }
        base += chunk.len() as u32;
    }
    if remaining == 0 {
        Ok(base)
    } else {
        Err(PositionError::OutOfBounds)
    }
}

fn line_column_byte(
    rope: &(impl QueryChunks + ReadTextSpan<Row>),
    point: Point<GraphemeUnit>,
) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
    let start = line_start_byte(rope, point.row)?;
    let row = rope.try_read_span(point.row)?;
    let local = GraphemeUnit::try_byte_position_in(&row, point.col.raw)
        .ok_or(PositionError::OutOfBounds)?;
    let byte = ByteUnit::position(start + local);
    // A row stops before LF. If it contains a final CR, that endpoint may
    // lie inside the document's CRLF cluster.
    at_byte(rope, byte)?;
    Ok(byte)
}

macro_rules! impl_grapheme_lines {
    ([$($generic:tt)*] $rope:ty) => {
        impl<$($generic)*> TextLineIndex<GraphemeUnit> for $rope {
            fn try_line_at(&self, position: AbsolutePosition<GraphemeUnit>) -> Result<Row, PositionError> {
                TextLineIndex::<ByteUnit>::try_line_at(self, byte_at(self, position)?)
            }
        }

        impl<$($generic)*> PositionResolution<LineStart, GraphemeUnit> for $rope {
            fn try_resolve_position(&self, position: LineStart) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                at_byte(self, ByteUnit::position(line_start_byte(self, position.row())?))
            }
        }

        impl<$($generic)*> PositionResolution<LineEnd, GraphemeUnit> for $rope {
            fn try_resolve_position(&self, position: LineEnd) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                let start = line_start_byte(self, position.row())?;
                let width = self.try_read_span(position.row())?.len() as u32;
                at_byte(self, ByteUnit::position(start + width))
            }
        }

        impl<$($generic)*> PositionResolution<Point<GraphemeUnit>, GraphemeUnit> for $rope {
            fn try_resolve_position(&self, position: Point<GraphemeUnit>) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                at_byte(self, line_column_byte(self, position)?)
            }
        }

        impl<$($generic)*> PositionResolution<Point<GraphemeUnit>, ByteUnit> for $rope {
            fn try_resolve_position(&self, position: Point<GraphemeUnit>) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
                line_column_byte(self, position)
            }
        }

        impl<$($generic)*> ReadTextSpan<Point<GraphemeUnit>> for $rope {
            fn try_read_span_into(&self, point: Point<GraphemeUnit>, out: &mut String) -> Result<(), PositionError> {
                let start = line_start_byte(self, point.row)?;
                let end = line_column_byte(self, point)?;
                append_span(self, start, end.raw, out);
                Ok(())
            }
        }
    };
}

macro_rules! impl_anchor_coordinates {
    ([$($generic:tt)*] $rope:ty, $anchor:ty) => {
        impl<$($generic)*> PositionResolution<$anchor, GraphemeUnit> for $rope {
            fn try_resolve_position(&self, anchor: $anchor) -> Result<AbsolutePosition<GraphemeUnit>, PositionError> {
                let byte: AbsolutePosition<ByteUnit> = self.try_resolve_position(anchor)?;
                at_byte(self, byte)
            }
        }
    };
}

macro_rules! impl_grapheme_extent_bounds {
    ([$($generic:tt)*] $rope:ty) => {
        impl<P: TextPosition, $($generic)*> SpanResolution<Extent<P, GraphemeUnit>, GraphemeUnit> for $rope
        where Self: PositionResolution<P, GraphemeUnit> {
            fn try_resolve_span(
                &self,
                span: Extent<P, GraphemeUnit>,
            ) -> Result<BoundsSpan<AbsolutePosition<GraphemeUnit>>, PositionError> {
                let start = self.try_resolve_position(span.base)?;
                let end = start.checked_shift(span.offset).ok_or(PositionError::OutOfBounds)?;
                byte_at(self, end)?;
                Ok(BoundsSpan::new(start, end))
            }
        }
    };
}

macro_rules! impl_grapheme_anchor_creation {
    ([$($generic:tt)*] $rope:ty, $anchor:ty) => {
        impl<$($generic)*> CreateAnchor<AbsolutePosition<GraphemeUnit>> for $rope {
            fn try_create_anchor(
                &mut self,
                position: AbsolutePosition<GraphemeUnit>,
                affinity: AnchorAffinity,
                delete_behaviour: AnchorDeleteBehaviour,
            ) -> Result<$anchor, crate::model::AnchorCreationError> {
                let byte = byte_at(self, position)?;
                CreateAnchor::try_create_anchor(self, byte, affinity, delete_behaviour)
            }
        }
    };
}

impl_grapheme_lines!([] TextSnapshot);
impl_grapheme_lines!([S: Segment<Summary = ChunkCounts> + AsRef<str>] AdaptiveSumTreeRope<S>);
impl_grapheme_lines!([] AnchoredAdaptiveSumTreeRope2D);
impl_grapheme_lines!([] FixedSumTreeRope2D);
impl_grapheme_lines!([] AnchoredFixedSumTreeRope2D);
impl_grapheme_lines!([] RopeFenwick2D);
impl_grapheme_lines!([] AnchoredRopeFenwick2D);
impl_grapheme_lines!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment2D, MAX_WEIGHT>);

impl_anchor_coordinates!([R: RopeRows] AnchoredAdaptiveSumTreeRope<R>, SumTreeAnchor);
impl_anchor_coordinates!([R: RopeRows] AnchoredFixedSumTreeRope<R>, FixedSumTreeAnchor);
impl_anchor_coordinates!([R: RopeRows] AnchoredRopeFenwick<R>, AnchorFenwickAnchor);
impl_anchor_coordinates!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment1D, MAX_WEIGHT>, BstAnchor);
impl_anchor_coordinates!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment2D, MAX_WEIGHT>, BstAnchor);

macro_rules! impl_grapheme_chunked_bounds {
    ($rope:ident) => {
        impl<R: RopeRows, P: TextPosition> SpanResolution<BoundsSpan<P>, GraphemeUnit> for $rope<R>
        where
            Self: PositionResolution<P, GraphemeUnit>,
        {
            fn try_resolve_span(
                &self,
                span: BoundsSpan<P>,
            ) -> Result<BoundsSpan<AbsolutePosition<GraphemeUnit>>, PositionError> {
                self.try_resolve_position_pair(span.start, span.end)
            }
        }
    };
}

impl_grapheme_chunked_bounds!(AnchoredRopeFenwick);
impl_grapheme_chunked_bounds!(AnchoredFixedSumTreeRope);

impl_grapheme_extent_bounds!([R: RopeRows] AnchoredAdaptiveSumTreeRope<R>);
impl_grapheme_extent_bounds!([R: RopeRows] AnchoredFixedSumTreeRope<R>);
impl_grapheme_extent_bounds!([R: RopeRows] AnchoredRopeFenwick<R>);
impl_grapheme_extent_bounds!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment1D, MAX_WEIGHT>);
impl_grapheme_extent_bounds!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment2D, MAX_WEIGHT>);

impl_grapheme_anchor_creation!([R: RopeRows] AnchoredAdaptiveSumTreeRope<R>, SumTreeAnchor);
impl_grapheme_anchor_creation!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment1D, MAX_WEIGHT>, BstAnchor);
impl_grapheme_anchor_creation!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment2D, MAX_WEIGHT>, BstAnchor);

impl<R: RopeRows> MoveAnchorTo<AbsolutePosition<GraphemeUnit>> for AnchoredAdaptiveSumTreeRope<R> {
    fn try_move_anchor_to(
        &mut self,
        handle: SumTreeAnchor,
        target: AbsolutePosition<GraphemeUnit>,
    ) -> Result<(), MoveAnchorToError> {
        if matches!(
            handle,
            SumTreeAnchor::START_SENTINEL | SumTreeAnchor::END_SENTINEL
        ) {
            return Err(MoveAnchorToError::Sentinel);
        }
        PositionResolution::<_, ByteUnit>::try_resolve_position(self, handle)
            .map_err(|_| MoveAnchorToError::InvalidHandle)?;
        let byte = byte_at(self, target).map_err(MoveAnchorToError::Target)?;
        self.try_move_anchor_to(handle, byte)
    }
}

impl_grapheme_coordinates!([] TextSnapshot);
impl_grapheme_coordinates!([R: RopeRows, S: Segment<Summary = ChunkCounts<R>> + AsRef<str>] AdaptiveSumTreeRope<S>);
impl_grapheme_coordinates!([R: RopeRows] AnchoredAdaptiveSumTreeRope<R>);
impl_grapheme_coordinates!([R: RopeRows] FixedSumTreeRope<R>);
impl_grapheme_coordinates!([R: RopeRows] AnchoredFixedSumTreeRope<R>);
impl_grapheme_coordinates!([R: RopeRows] RopeFenwick<R>);
impl_grapheme_coordinates!([R: RopeRows] AnchoredRopeFenwick<R>);
impl_grapheme_coordinates!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment1D, MAX_WEIGHT>);
impl_grapheme_coordinates!([const MAX_WEIGHT: u32] AnchorBst<RopeSegment2D, MAX_WEIGHT>);

#[cfg(test)]
mod tests {
    use super::*;

    struct Pieces<'a>(&'a [&'a str]);

    impl QueryChunks for Pieces<'_> {
        fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
            assert_eq!(start, 0);
            (0, self.0.iter().copied())
        }
    }

    #[test]
    fn one_cluster_can_exceed_the_scanning_window() {
        let cluster = "a".to_owned() + &"\u{301}".repeat(10_000);
        let text = cluster.clone() + "b";
        let rope = Pieces(&[&text]);
        assert_eq!(
            boundaries(&rope).collect::<Vec<_>>(),
            [0, cluster.len() as u32, text.len() as u32],
        );
    }

    #[test]
    fn segmentation_agrees_with_flat_text_at_every_single_split() {
        for text in [
            "",
            "a\u{301}\u{308}b",
            "x\r\ny",
            "🇹🇷🇩🇪🇺🇸🇦",
            "👩🏽‍🔬👨‍👩‍👧‍👦",
            "क्‍ष",
            "\u{600}🇹🇷🇩🇪",
            "각나",
        ] {
            let expected: Vec<_> = text
                .grapheme_indices(true)
                .map(|(start, _)| start as u32)
                .chain(std::iter::once(text.len() as u32))
                .collect();
            for split in text
                .char_indices()
                .map(|(byte, _)| byte)
                .chain(std::iter::once(text.len()))
            {
                let (first, last) = text.split_at(split);
                let pieces = [first, "", last];
                assert_eq!(
                    boundaries(&Pieces(&pieces)).collect::<Vec<_>>(),
                    expected,
                    "{text:?} split at {split}"
                );
            }
            let scalar_pieces = text
                .char_indices()
                .map(|(start, ch)| &text[start..start + ch.len_utf8()])
                .collect::<Vec<_>>();
            assert_eq!(
                boundaries(&Pieces(&scalar_pieces)).collect::<Vec<_>>(),
                expected
            );
        }
    }
}
