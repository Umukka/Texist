//! Rope model entry points. BST-specific storage and implementations live in bst.

pub mod bst;

pub use bst::{
    RopeBST1D, RopeBST2D, RopeSegment1D, RopeSegment2D, RopeSegmentSummary1D, RopeSegmentSummary2D,
    TextMetadata,
};
