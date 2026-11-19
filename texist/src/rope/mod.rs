//! Rope model entry points. BST-specific storage and implementations live in bst.

pub mod bst;

pub use bst::{
    RopeBst1D, RopeBst2D, RopeSegment1D, RopeSegment2D, RopeSegmentSummary1D, RopeSegmentSummary2D,
    TextMetadata,
};
