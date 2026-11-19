//! Adaptive UTF-8 text chunks and document-wide anchors stored in separate trees.

use crate::{
    anchor::{
        apl::{Anchor as AplAnchor, Apl},
        chunked::{self, Chunked, Pair},
    },
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, DeleteTextError, EditText, Extent,
        InsertTextError, LineEnd, LineStart, OffsetSpan, Point, ReadTextPosition, ReadTextSpan,
        ReplaceTextError, Row, TextEdit, TextEditBatch, TextLength, TextPosition, TextSize,
        TextSpanBatch, VisitRowStarts,
        anchor::{
            AnchorAffinity, AnchorHandle, AnchorModel, BatchStructuralEditError,
            CoincidentAnchorAccess, CreateAnchor, CreatePair, DestroyAnchor, DestroyPair,
            PairAffinity, PairAnchors, PositionResolution, SpanResolution, StructuralEditError,
            StructuralSpanEdit,
        },
        unit::{ByteUnit, TextUnit},
    },
    sumtree::SumTree,
};

use super::{
    SumTreeRope, TextMetadata,
    sumtree_rope::storage::{BatchEdit, RopeChunk},
};

type Anchor = chunked::Anchor<AplAnchor>;

/// A sum tree rope paired with a byte-coordinate anchor model.
///
/// Editing uses the model's structural span edit. Discard the rope if the
/// anchor model panics during an edit.
pub struct AnchoredSumTree<A> {
    text: SumTree<RopeChunk>,
    anchors: A,
}

/// An anchored sum-tree rope using the chunked absolute position list.
pub type ChunkedAplSumTreeRope = AnchoredSumTree<Chunked<Apl>>;

type ByteSpan = BoundsSpan<AbsolutePosition<ByteUnit>>;

struct BatchByteSpans<'a>(&'a [BatchEdit]);

impl TextSpanBatch for BatchByteSpans<'_> {
    type Member = ByteSpan;

    fn get(&self, index: u32) -> ByteSpan {
        let bytes = &self.0[index as usize].bytes;
        BoundsSpan::new(
            AbsolutePosition::new(bytes.start),
            AbsolutePosition::new(bytes.end),
        )
    }

    fn len(&self) -> u32 {
        self.0.len() as u32
    }
}

fn structural_replace_error(error: StructuralEditError) -> ReplaceTextError {
    match error {
        StructuralEditError::OutOfBounds => ReplaceTextError::OutOfBounds,
        StructuralEditError::SizeOverflow => ReplaceTextError::SizeOverflow,
        StructuralEditError::StorageLimit => ReplaceTextError::StorageLimit,
    }
}

impl Default for ChunkedAplSumTreeRope {
    fn default() -> Self {
        Self::from_text("")
    }
}

impl ChunkedAplSumTreeRope {
    /// Store the supplied text in balanced, UTF-8-aligned chunks.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self::from_rope(SumTreeRope::from_text(text))
    }

    /// Add an empty anchor model to an existing text rope.
    pub fn from_rope(text: SumTreeRope) -> Self {
        let size = text.size_in::<ByteUnit>();
        Self::with_anchors(text, Chunked::with_size(size, 1024))
    }

    /// Create an anchor at a valid UTF-8 boundary.
    pub fn try_create_anchor<U: TextUnit>(
        &mut self,
        position: AbsolutePosition<U>,
        affinity: AnchorAffinity,
    ) -> Result<Anchor, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let byte = self.text.byte_position(position)?;
        self.anchors
            .try_create_anchor(byte, affinity)
            .map_err(Into::into)
    }

    pub fn try_resolve_anchor<U: TextUnit>(
        &self,
        anchor: Anchor,
    ) -> Result<AbsolutePosition<U>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let byte = self.try_resolve_byte_anchor(anchor)?;
        Ok(self.text.units_at_byte(byte.raw))
    }

    /// Resolve an anchor directly in the anchor store’s byte coordinates.
    pub fn try_resolve_byte_anchor(
        &self,
        anchor: Anchor,
    ) -> Result<AbsolutePosition<ByteUnit>, EditError> {
        self.anchors.try_resolve_anchor(anchor).map_err(Into::into)
    }

    pub fn try_destroy_anchor(&mut self, anchor: Anchor) -> Result<(), EditError> {
        self.anchors.try_destroy_anchor(anchor).map_err(Into::into)
    }

    pub fn try_create_pair<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
    ) -> Result<Pair, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let start = self.text.byte_position(span.start)?;
        let end = self.text.byte_position(span.end)?;
        self.anchors
            .try_create_pair(BoundsSpan::new(start, end), affinity)
            .map_err(Into::into)
    }

    pub fn try_destroy_pair(&mut self, pair: Pair) -> Result<(), EditError> {
        self.anchors.try_destroy_pair(pair).map_err(Into::into)
    }
}

macro_rules! read_span {
    ([$($parameter:tt)*] $rope:ty, $span:ty, $unit:ty) => {
        impl<$($parameter)*> ReadTextSpan<$span> for $rope
        where
            Self: SpanResolution<$span, $unit>,
            TextMetadata: SizeIn<$unit>,
        {
            fn read_span(&self, span: $span) -> String {
                let mut out = String::new();
                self.read_span_into(span, &mut out);
                out
            }

            fn read_span_into(&self, span: $span, out: &mut String) {
                self.text.read_into::<$unit>(self.resolve_span(span), out);
            }
        }
    };
}

fn offset<U: TextUnit>(position: AbsolutePosition<U>, by: i32) -> AbsolutePosition<U> {
    AbsolutePosition::new(
        position
            .raw
            .checked_add_signed(by)
            .expect("position out of bounds"),
    )
}

impl<A> AnchoredSumTree<A> {
    /// Pair text with a byte-coordinate anchor model of the same length.
    /// Existing anchors must identify UTF-8 scalar boundaries in the text.
    ///
    /// Panics if the anchor model's end sentinel disagrees with the text length.
    pub fn with_anchors(text: SumTreeRope, anchors: A) -> Self
    where
        A: AnchorModel + PositionResolution<A::Anchor, ByteUnit>,
    {
        assert_eq!(
            anchors.resolve_position(A::Anchor::END_SENTINEL).raw,
            text.size_in::<ByteUnit>(),
            "anchor model length must match text",
        );
        Self {
            text: text.index,
            anchors,
        }
    }

    /// Resolve an anchor from the backend's byte coordinates to the requested text unit.
    pub fn resolve_anchor<U: TextUnit>(&self, anchor: A::Anchor) -> AbsolutePosition<U>
    where
        A: AnchorModel + PositionResolution<A::Anchor, ByteUnit>,
        TextMetadata: SizeIn<U>,
    {
        self.text
            .units_at_byte(self.anchors.resolve_position(anchor).raw)
    }

    /// Resolve the endpoints owned by a pair to the requested text unit.
    pub fn resolve_pair<U: TextUnit>(&self, pair: A::Pair) -> BoundsSpan<AbsolutePosition<U>>
    where
        A: PairAnchors + PositionResolution<A::Anchor, ByteUnit>,
        TextMetadata: SizeIn<U>,
    {
        let endpoints = self.anchors.pair_anchors(pair);
        self.text.units_at_byte_pair(
            self.anchors.resolve_position(endpoints.start).raw,
            self.anchors.resolve_position(endpoints.end).raw,
        )
    }

    pub fn chunk_count(&self) -> usize {
        self.text.chunk_count()
    }

    pub fn size_in<U: TextUnit>(&self) -> u32
    where
        TextMetadata: SizeIn<U>,
    {
        self.text.size_in()
    }

    /// Visit a half-open range of line starts with one text-index traversal.
    pub fn visit_row_starts<U: TextUnit>(
        &self,
        rows: std::ops::Range<u32>,
        visit: impl FnMut(AbsolutePosition<U>),
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.text.visit_row_starts(rows, visit);
    }

    /// Insert UTF-8 text at an absolute coordinate.
    pub fn insert<U: TextUnit>(&mut self, position: AbsolutePosition<U>, text: impl AsRef<str>)
    where
        TextMetadata: SizeIn<U>,
        A: StructuralSpanEdit<ByteUnit>,
    {
        self.replace(BoundsSpan::new(position, position), text);
    }

    /// Delete the text and covered anchors in normalized bounds.
    pub fn delete<U: TextUnit>(&mut self, span: BoundsSpan<AbsolutePosition<U>>)
    where
        TextMetadata: SizeIn<U>,
        A: StructuralSpanEdit<ByteUnit>,
    {
        self.replace(span, "");
    }

    /// Replace the text and update anchors in normalized bounds.
    pub fn replace<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) where
        TextMetadata: SizeIn<U>,
        A: StructuralSpanEdit<ByteUnit>,
    {
        self.try_replace(span, text)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub fn try_insert<U: TextUnit>(
        &mut self,
        position: AbsolutePosition<U>,
        text: impl AsRef<str>,
    ) -> Result<(), InsertTextError>
    where
        TextMetadata: SizeIn<U>,
        A: StructuralSpanEdit<ByteUnit>,
    {
        self.try_replace(BoundsSpan::new(position, position), text)
            .map_err(Into::into)
    }

    pub fn try_delete<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
    ) -> Result<(), DeleteTextError>
    where
        TextMetadata: SizeIn<U>,
        A: StructuralSpanEdit<ByteUnit>,
    {
        self.try_replace(span, "")
            .map_err(DeleteTextError::from_replace)
    }

    /// Replace normalized bounds and apply anchor affinity in document coordinates.
    pub fn try_replace<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) -> Result<(), ReplaceTextError>
    where
        TextMetadata: SizeIn<U>,
        A: StructuralSpanEdit<ByteUnit>,
    {
        self.replace_with(span, text.as_ref(), |anchors, bytes, size| {
            anchors
                .collapse_span(bytes, size)
                .map_err(structural_replace_error)
        })
    }

    /// Replace disjoint spans using one anchor batch and a single text batch.
    pub fn try_batch_replace<U: TextUnit>(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: impl AsRef<str>,
    ) -> Result<(), BatchTextEditError>
    where
        TextMetadata: SizeIn<U>,
        A: StructuralSpanEdit<ByteUnit>,
    {
        self.replace_batch_with(spans, text.as_ref(), |anchors, bytes, size| {
            anchors
                .batch_collapse_spans(bytes, size)
                .map_err(|error| match error {
                    BatchStructuralEditError::OverlappingEdits => {
                        BatchTextEditError::OverlappingEdits
                    }
                    BatchStructuralEditError::Edit(error) => {
                        BatchTextEditError::Edit(structural_replace_error(error))
                    }
                })
        })
    }

    /// Byte position at the start of a zero-based LF-delimited row.
    pub fn try_line_start(&self, row: Row) -> Result<AbsolutePosition<ByteUnit>, EditError> {
        self.text.try_line_start(row)
    }

    fn replace_with<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &str,
        edit_anchors: impl FnOnce(&mut A, ByteSpan, TextSize<ByteUnit>) -> Result<(), ReplaceTextError>,
    ) -> Result<(), ReplaceTextError>
    where
        TextMetadata: SizeIn<U>,
    {
        if let Some(edit) = self
            .text
            .prepare_edit(span, text)
            .map_err(super::replace_error)?
        {
            let bytes = BoundsSpan::new(
                AbsolutePosition::new(edit.bytes.start),
                AbsolutePosition::new(edit.bytes.end),
            );
            edit_anchors(&mut self.anchors, bytes, TextSize::new(edit.inserted))?;
            self.text.apply_edit(edit);
        }
        Ok(())
    }

    fn replace_batch_with<U: TextUnit>(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
        edit_anchors: impl FnOnce(
            &mut A,
            &BatchByteSpans<'_>,
            TextSize<ByteUnit>,
        ) -> Result<(), BatchTextEditError>,
    ) -> Result<(), BatchTextEditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let ranges = self
            .text
            .prepare_batch(spans, text)
            .map_err(super::batch_edit_error)?;
        if ranges.is_empty() {
            return Ok(());
        }
        let byte_spans = BatchByteSpans(&ranges);
        let inserted = TextSize::new(
            u32::try_from(text.len())
                .map_err(|_| BatchTextEditError::Edit(ReplaceTextError::SizeOverflow))?,
        );
        edit_anchors(&mut self.anchors, &byte_spans, inserted)?;
        self.text.apply_batch(&ranges, text);
        Ok(())
    }
}

impl<A, U: TextUnit> TextLength<U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn size_in(&self) -> u32 {
        self.size_in::<U>()
    }
}

impl<A, U: TextUnit> VisitRowStarts<U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn visit_row_starts(&self, rows: std::ops::Range<u32>, visit: impl FnMut(AbsolutePosition<U>)) {
        self.visit_row_starts(rows, visit);
    }
}

impl<A: StructuralSpanEdit<ByteUnit>, U: TextUnit> EditText<U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn apply_edit(
        &mut self,
        edit: TextEdit<'_, BoundsSpan<AbsolutePosition<U>>>,
    ) -> Result<(), ReplaceTextError> {
        self.try_replace(edit.selection, edit.replacement)
    }

    fn apply_batch(
        &mut self,
        edit: TextEditBatch<'_, impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>>,
    ) -> Result<(), BatchTextEditError> {
        self.try_batch_replace(edit.selections, edit.replacement)
    }
}

impl<A: AnchorModel> AnchorModel for AnchoredSumTree<A> {
    type Anchor = A::Anchor;
    type Pair = A::Pair;
    type CoincidentAnchors = A::CoincidentAnchors;
}

impl<A: CoincidentAnchorAccess> CoincidentAnchorAccess for AnchoredSumTree<A> {
    fn coincident_anchors_of(&self, anchor: A::Anchor) -> A::CoincidentAnchors {
        self.anchors.coincident_anchors_of(anchor)
    }

    fn coincident_anchors(
        &self,
        group: A::CoincidentAnchors,
    ) -> impl ExactSizeIterator<Item = A::Anchor> + '_ {
        self.anchors.coincident_anchors(group)
    }

    fn anchor_pair(&self, anchor: A::Anchor) -> Option<A::Pair> {
        self.anchors.anchor_pair(anchor)
    }
}

impl<A, U: TextUnit> PositionResolution<AbsolutePosition<U>, U> for AnchoredSumTree<A> {
    fn resolve_position(&self, position: AbsolutePosition<U>) -> AbsolutePosition<U> {
        position
    }
}

impl<A, P: TextPosition, U: TextUnit> PositionResolution<Extent<P, U>, U> for AnchoredSumTree<A>
where
    Self: PositionResolution<P, U>,
{
    fn resolve_position(&self, extent: Extent<P, U>) -> AbsolutePosition<U> {
        offset(self.resolve_position(extent.base), extent.offset.raw)
    }
}

impl<A: AnchorModel, P: TextPosition, U: TextUnit> SpanResolution<Extent<P, U>, U>
    for AnchoredSumTree<A>
where
    Self: PositionResolution<P, U>,
{
    fn resolve_span(&self, extent: Extent<P, U>) -> BoundsSpan<AbsolutePosition<U>> {
        let start = self.resolve_position(extent.base);
        BoundsSpan::new(start, offset(start, extent.offset.raw))
    }
}

impl<A: AnchorModel, P: TextPosition, U: TextUnit> SpanResolution<OffsetSpan<P, U>, U>
    for AnchoredSumTree<A>
where
    Self: PositionResolution<P, U>,
{
    fn resolve_span(&self, span: OffsetSpan<P, U>) -> BoundsSpan<AbsolutePosition<U>> {
        let base = self.resolve_position(span.base);
        BoundsSpan::new(offset(base, span.start.raw), offset(base, span.end.raw))
    }
}

impl<A, U: TextUnit> CreateAnchor<AbsolutePosition<U>> for AnchoredSumTree<A>
where
    A: CreateAnchor<AbsolutePosition<ByteUnit>>,
    TextMetadata: SizeIn<U>,
{
    fn create_anchor(
        &mut self,
        position: AbsolutePosition<U>,
        affinity: AnchorAffinity,
    ) -> A::Anchor {
        let byte = self
            .text
            .byte_position(position)
            .expect("valid anchor position");
        self.anchors.create_anchor(byte, affinity)
    }
}

impl<A: DestroyAnchor> DestroyAnchor for AnchoredSumTree<A> {
    fn destroy_anchor(&mut self, anchor: A::Anchor) {
        self.anchors.destroy_anchor(anchor);
    }
}

impl<A, U: TextUnit> CreatePair<BoundsSpan<AbsolutePosition<U>>> for AnchoredSumTree<A>
where
    A: CreatePair<ByteSpan>,
    TextMetadata: SizeIn<U>,
{
    fn create_pair(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        affinity: PairAffinity,
    ) -> A::Pair {
        let start = self
            .text
            .byte_position(span.start)
            .expect("valid pair start");
        let end = self.text.byte_position(span.end).expect("valid pair end");
        self.anchors
            .create_pair(BoundsSpan::new(start, end), affinity)
    }
}

impl<A: DestroyPair> DestroyPair for AnchoredSumTree<A> {
    fn destroy_pair(&mut self, pair: A::Pair) {
        self.anchors.destroy_pair(pair);
    }
}

impl<A: PairAnchors> PairAnchors for AnchoredSumTree<A> {
    fn pair_anchors(&self, pair: A::Pair) -> BoundsSpan<A::Anchor> {
        self.anchors.pair_anchors(pair)
    }
}

impl<A: AnchorModel, P: TextPosition, U: TextUnit> SpanResolution<BoundsSpan<P>, U>
    for AnchoredSumTree<A>
where
    Self: PositionResolution<P, U>,
{
    fn resolve_span(&self, span: BoundsSpan<P>) -> BoundsSpan<AbsolutePosition<U>> {
        self.resolve_position_pair(span.start, span.end)
    }
}

impl<A: AnchorModel, U: TextUnit> SpanResolution<Row, U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn resolve_span(&self, row: Row) -> BoundsSpan<AbsolutePosition<U>> {
        self.text.row_bounds_in(row)
    }
}

impl<A, U: TextUnit> PositionResolution<LineStart, U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn resolve_position(&self, start: LineStart) -> AbsolutePosition<U> {
        self.text.units_at_byte(
            self.try_line_start(start.row())
                .expect("row out of bounds")
                .raw,
        )
    }
}

impl<A, U: TextUnit> PositionResolution<LineEnd, U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn resolve_position(&self, end: LineEnd) -> AbsolutePosition<U> {
        self.text
            .units_at_byte(self.text.row_bounds(end.row()).end.raw)
    }
}

impl<A: AnchorModel, U: TextUnit> PositionResolution<Point<U>, U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn resolve_position(&self, point: Point<U>) -> AbsolutePosition<U> {
        self.resolve_span(point).end
    }
}

impl<A: AnchorModel, U: TextUnit> SpanResolution<Point<U>, U> for AnchoredSumTree<A>
where
    TextMetadata: SizeIn<U>,
{
    fn resolve_span(&self, point: Point<U>) -> BoundsSpan<AbsolutePosition<U>> {
        self.text.point_bounds(point)
    }
}

impl<A, P: TextPosition, U: TextUnit> ReadTextPosition<P, U> for AnchoredSumTree<A>
where
    Self: PositionResolution<P, U>,
    TextMetadata: SizeIn<U>,
{
    fn read_position(&self, position: P) -> U {
        self.text.read_position(self.resolve_position(position))
    }
}

read_span!([A: AnchorModel, U: TextUnit] AnchoredSumTree<A>, BoundsSpan<AbsolutePosition<U>>, U);
read_span!([A: AnchorModel] AnchoredSumTree<A>, Row, ByteUnit);
read_span!([A: AnchorModel] AnchoredSumTree<A>, BoundsSpan<LineStart>, ByteUnit);
read_span!([A: AnchorModel] AnchoredSumTree<A>, BoundsSpan<LineEnd>, ByteUnit);
read_span!([A: AnchorModel, U: TextUnit] AnchoredSumTree<A>, Point<U>, U);
read_span!([A: AnchorModel, U: TextUnit] AnchoredSumTree<A>, BoundsSpan<Point<U>>, U);
read_span!([A: AnchorModel, P: TextPosition, U: TextUnit] AnchoredSumTree<A>, Extent<P, U>, U);
read_span!([A: AnchorModel, P: TextPosition, U: TextUnit] AnchoredSumTree<A>, BoundsSpan<Extent<P, U>>, U);
read_span!([A: AnchorModel, P: TextPosition, U: TextUnit] AnchoredSumTree<A>, OffsetSpan<P, U>, U);

impl<U: TextUnit> PositionResolution<Anchor, U> for ChunkedAplSumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn resolve_position(&self, anchor: Anchor) -> AbsolutePosition<U> {
        self.try_resolve_anchor(anchor).expect("live anchor")
    }

    fn resolve_position_pair(
        &self,
        first: Anchor,
        second: Anchor,
    ) -> BoundsSpan<AbsolutePosition<U>> {
        self.text.units_at_byte_pair(
            self.try_resolve_byte_anchor(first)
                .expect("live anchor")
                .raw,
            self.try_resolve_byte_anchor(second)
                .expect("live anchor")
                .raw,
        )
    }
}

impl CreateAnchor<Anchor> for ChunkedAplSumTreeRope {
    fn create_anchor(&mut self, position: Anchor, affinity: AnchorAffinity) -> Anchor {
        self.anchors.create_anchor(position, affinity)
    }
}

impl<U: TextUnit> SpanResolution<Pair, U> for ChunkedAplSumTreeRope
where
    Self: PositionResolution<Anchor, U>,
{
    fn resolve_span(&self, pair: Pair) -> BoundsSpan<AbsolutePosition<U>> {
        self.resolve_span(self.pair_anchors(pair))
    }
}

read_span!([] ChunkedAplSumTreeRope, BoundsSpan<Anchor>, ByteUnit);
read_span!([] ChunkedAplSumTreeRope, Pair, ByteUnit);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        anchor::AnchorHandle,
        unit::{CharUnit, Utf16Unit},
    };

    fn at(byte: usize) -> AbsolutePosition<ByteUnit> {
        AbsolutePosition::new(byte as u32)
    }

    fn span(start: usize, end: usize) -> BoundsSpan<AbsolutePosition<ByteUnit>> {
        BoundsSpan::new(at(start), at(end))
    }

    fn full(rope: &ChunkedAplSumTreeRope) -> String {
        rope.read_span(BoundsSpan::new(
            Anchor::START_SENTINEL,
            Anchor::END_SENTINEL,
        ))
    }

    fn assert_chunks(rope: &ChunkedAplSumTreeRope, expected: &str) {
        assert_eq!(full(rope), expected);
        assert_eq!(rope.anchors.size() as usize, expected.len());
        assert_eq!(rope.size_in::<ByteUnit>() as usize, expected.len());
    }

    #[test]
    fn split_merge_and_pair_ownership_preserve_public_handles() {
        let mut rope = ChunkedAplSumTreeRope::from_text("x".repeat(4000));
        let before = rope.create_anchor(at(2100), AnchorAffinity::Before);
        let after = rope.create_anchor(at(2100), AnchorAffinity::After);
        let pair = rope.create_pair(span(1500, 3900), PairAffinity::Outer);
        let endpoints = rope.pair_anchors(pair);
        rope.insert(at(2100), "y".repeat(300));
        assert_eq!(rope.chunk_count(), 2);
        assert_eq!(rope.try_resolve_anchor(before), Ok(at(2100)));
        assert_eq!(rope.try_resolve_anchor(after), Ok(at(2400)));
        assert_eq!(rope.resolve_span(pair), span(1500, 4200));
        assert_eq!(rope.pair_anchors(pair), endpoints);
        assert_chunks(
            &rope,
            &format!(
                "{}{}{}",
                "x".repeat(2100),
                "y".repeat(300),
                "x".repeat(1900)
            ),
        );

        rope.delete(span(0, 1400));
        assert_eq!(rope.chunk_count(), 1);
        assert_eq!(rope.try_resolve_anchor(before), Ok(at(700)));
        assert_eq!(rope.try_resolve_anchor(after), Ok(at(1000)));
        assert_eq!(rope.resolve_span(pair), span(100, 2800));

        rope.delete(span(90, 110));
        assert_eq!(rope.try_destroy_pair(pair), Err(EditError::InvalidHandle));
        assert_eq!(
            rope.try_resolve_anchor::<ByteUnit>(endpoints.end),
            Err(EditError::InvalidHandle)
        );
        assert_chunks(
            &rope,
            &format!("{}{}{}", "x".repeat(680), "y".repeat(300), "x".repeat(1900)),
        );
    }

    #[test]
    fn seam_affinity_and_unicode_coordinate_validation() {
        let mut expected = "a🙂é\n".repeat(2048);
        let mut rope = ChunkedAplSumTreeRope::from_text(expected.clone());
        let seam = rope.text.chunk_start(1) as usize;
        let before = rope.create_anchor(at(seam), AnchorAffinity::Before);
        let after = rope.create_anchor(at(seam), AnchorAffinity::After);
        let group = rope.coincident_anchors_of(before);
        assert_eq!(rope.coincident_anchors(group).count(), 2);

        assert_eq!(
            rope.try_insert(AbsolutePosition::<Utf16Unit>::new(2), "bad"),
            Err(InsertTextError::InvalidSplit)
        );
        rope.insert(at(seam), "🙂");
        expected.insert_str(seam, "🙂");
        assert_eq!(rope.try_resolve_anchor(before), Ok(at(seam)));
        assert_eq!(rope.try_resolve_anchor(after), Ok(at(seam + 4)));
        assert_eq!(rope.size_in::<CharUnit>(), expected.chars().count() as u32);
        assert_eq!(
            rope.size_in::<Utf16Unit>(),
            expected.encode_utf16().count() as u32
        );
        assert_eq!(
            rope.read_span(Row::new(1024)),
            expected.split('\n').nth(1024).unwrap()
        );
        assert_chunks(&rope, &expected);
        let covered = rope.create_anchor(at(seam + 4), AnchorAffinity::Before);
        rope.delete(span(seam, seam + 4));
        expected.replace_range(seam..seam + 4, "");
        assert_eq!(rope.try_resolve_anchor(before), Ok(at(seam)));
        assert_eq!(rope.try_resolve_anchor(after), Ok(at(seam)));
        assert_eq!(
            rope.try_resolve_anchor::<ByteUnit>(covered),
            Err(EditError::InvalidHandle)
        );
        assert_chunks(&rope, &expected);
    }

    #[test]
    fn repeated_splits_and_cross_chunk_deletion_keep_unaffected_anchors() {
        let mut expected = "a".repeat(10000);
        let mut rope = ChunkedAplSumTreeRope::from_text(expected.clone());
        let first = rope.create_anchor(at(10), AnchorAffinity::After);
        let last = rope.create_anchor(at(expected.len()), AnchorAffinity::After);
        for _ in 0..128 {
            let insertion = "b".repeat(2100);
            rope.insert(at(expected.len()), &insertion);
            expected.push_str(&insertion);
        }
        assert_chunks(&rope, &expected);
        assert_eq!(rope.try_resolve_anchor(first), Ok(at(10)));
        assert_eq!(rope.try_resolve_anchor(last), Ok(at(expected.len())));

        for i in 0..32 {
            let start = 20 + i * 42;
            let end = start + 5000;
            rope.replace(span(start, end), "changed");
            expected.replace_range(start..end, "changed");
            assert_chunks(&rope, &expected);
            assert_eq!(rope.try_resolve_anchor(first), Ok(at(10)));
            assert_eq!(rope.try_resolve_anchor(last), Ok(at(expected.len())));
        }
        rope.delete(span(0, expected.len()));
        assert_eq!(rope.try_resolve_anchor(last), Ok(at(0)));
        assert_eq!(
            rope.try_resolve_anchor::<ByteUnit>(first),
            Err(EditError::InvalidHandle)
        );
        assert_chunks(&rope, "");
    }
}
