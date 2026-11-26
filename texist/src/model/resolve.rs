//! Resolve positions and spans to absolute coordinates.

use super::{
    AbsolutePosition, BoundsSpan, PositionError, TextPosition, TextSize, TextSpan,
    anchor::AnchorModel, unit::TextUnit,
};

/// Resolve a position representation to an absolute coordinate in U.
pub trait PositionResolution<P: TextPosition, U: TextUnit> {
    /// Resolve the supplied position to an absolute coordinate in U.
    fn try_resolve_position(&self, pos: P) -> Result<AbsolutePosition<U>, PositionError>;

    #[inline(always)]
    fn resolve_position(&self, pos: P) -> AbsolutePosition<U> {
        self.try_resolve_position(pos)
            .expect("resolve position failed")
    }

    /// Resolve two positions in caller order.
    fn try_resolve_position_pair(
        &self,
        first: P,
        second: P,
    ) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError> {
        let same = first == second;
        let start = self.try_resolve_position(first)?;
        let end = if same {
            start
        } else {
            self.try_resolve_position(second)?
        };
        Ok(BoundsSpan::new(start, end))
    }

    /// Resolve two positions in caller order, sharing a lookup when supported.
    #[inline]
    fn resolve_position_pair(&self, first: P, second: P) -> BoundsSpan<AbsolutePosition<U>> {
        BoundsSpan::new(self.resolve_position(first), self.resolve_position(second))
    }
}

/// Resolve span endpoints and lengths in a chosen coordinate unit.
pub trait SpanResolution<S: TextSpan, U: TextUnit>: AnchorModel {
    /// Resolve both endpoints in U, preserving their representation's direction.
    ///
    /// OffsetSpan and Extent evaluate the base once; bounds resolve their endpoints.
    /// Rows exclude LF, and Point spans cover the row prefix through the column.
    fn try_resolve_span(&self, span: S) -> Result<BoundsSpan<AbsolutePosition<U>>, PositionError>;

    #[inline(always)]
    fn resolve_span(&self, span: S) -> BoundsSpan<AbsolutePosition<U>> {
        self.try_resolve_span(span).expect("resolve span failed")
    }

    /// Return the length of a span whose endpoints can be resolved in the document.
    fn try_resolve_span_size(&self, span: S) -> Result<TextSize<U>, PositionError> {
        Ok(self.try_resolve_span(span)?.size())
    }

    /// Return the unsigned span length in U. Offset-based forms can compute it without resolving their base.
    #[inline(always)]
    fn resolve_span_size(&self, span: S) -> TextSize<U> {
        self.resolve_span(span).size()
    }
}
