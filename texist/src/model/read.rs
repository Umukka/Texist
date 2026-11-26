//! Text reading and length capabilities.

use super::{PositionError, TextPosition, TextSize, TextSpan, unit::TextUnit};

/// Extract UTF-8 text for a model-resolvable span.
pub trait ReadTextSpan<S: TextSpan> {
    /// Read normalized bounds, requiring valid UTF-8 split points for nonempty spans.
    #[inline]
    fn try_read_span(&self, span: S) -> Result<String, PositionError> {
        let mut out = String::new();
        self.try_read_span_into(span, &mut out)?;
        Ok(out)
    }

    /// Append the text for a valid span. Rejected input leaves the output unchanged.
    fn try_read_span_into(&self, span: S, out: &mut String) -> Result<(), PositionError>;

    #[inline(always)]
    fn read_span(&self, span: S) -> String {
        self.try_read_span(span).expect("text span read failed")
    }

    #[inline(always)]
    fn read_span_into(&self, span: S, out: &mut String) {
        self.try_read_span_into(span, out)
            .expect("text span read failed");
    }
}

/// Read a unit value at a model-resolvable position in the requested unit.
pub trait ReadTextPosition<P: TextPosition, U: TextUnit> {
    /// Resolve pos in U and read the unit beginning there. EOF has no unit
    /// to read. UTF-16 reads can select either surrogate of a scalar value.
    fn try_read_position(&self, pos: P) -> Result<U, PositionError>;

    #[inline(always)]
    fn read_position(&self, pos: P) -> U {
        self.try_read_position(pos)
            .expect("text position read failed")
    }
}

/// Measure document length in the selected coordinate unit.
pub trait TextLength<U: TextUnit> {
    fn size_in(&self) -> TextSize<U>;
}
