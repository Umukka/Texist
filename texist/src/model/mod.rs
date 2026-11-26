//! Position and span representations, batches, and text model capabilities.
//!
//! Units describe coordinates, not storage. Constructors generally store coordinates
//! without checking document bounds; models resolve and validate them when needed.
//! Bounds may be reversed; operations that normalize them say so in their contract.
//! An extent is both an offset position and the span from its base to that position.

pub mod anchor;
mod batch;
mod coordinates;
mod edit;
mod error;
mod io;
mod lines;
mod read;
mod resolve;
mod span;
pub mod unit;

pub use batch::{
    ExtentBatch, OffsetSpanBatch, PositionSliceBatch, SortedAbsolutePositionBatch, SpanSliceBatch,
    TextPositionBatch, TextSpanBatch,
};
pub use coordinates::{AbsolutePosition, TextOffset, TextPosition, TextSize};
pub(crate) use edit::validate_line_offsets;
pub use edit::{
    BatchTextEditError, EditText, ReplaceTextError, StructuralEdit, StructuralEditBatch, TextEdit,
    TextEditBatch, TextEditContentError,
};
pub use error::{
    AnchorCreationError, BatchAnchorCreationError, BatchStructuralOffsetEditError,
    DestroyAnchorError, InvalidHandle, PositionError, SortedBatchError, StructuralOffsetEditError,
};
pub use io::{LoadFromReader, WriteText};
pub(crate) use lines::append_line_ranges;
pub use lines::{LineEnd, LineStart, Point, Row, TextLineCount, TextLineIndex, VisitTextLines};
pub use read::{ReadTextPosition, ReadTextSpan, TextLength};
pub use resolve::{PositionResolution, SpanResolution};
pub use span::{BoundsSpan, Extent, OffsetSpan, TextSpan};

#[cfg(test)]
mod tests;
