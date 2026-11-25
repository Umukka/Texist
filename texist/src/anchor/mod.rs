//! Anchor models layered over text structure.

mod bst;
mod capl;

pub(crate) mod relocate;

pub use bst::{
    Anchor as BstAnchor, AnchorBst, CoincidentAnchors as BstCoincidentAnchors,
    Pair as BstAnchorPair,
    structural::{
        StructuralAnchorBst1D, StructuralAnchorBst2D, StructuralSegment1D, StructuralSegment2D,
        StructuralSegmentSummary1D, StructuralSegmentSummary2D,
    },
};
pub use capl::{
    Anchor as ChunkedAplAnchor, ChunkedApl, CoincidentAnchors as ChunkedAplCoincidentAnchors,
    EditError as ChunkedAplEditError, Pair as ChunkedAplAnchorPair,
};
