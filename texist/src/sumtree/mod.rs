//! Ordered segment summaries and binary sum tree implementations.

mod adaptive;
pub mod bst;
mod fixed;
mod segment;
mod topology;

pub use adaptive::{AdaptiveSumTree, LeafIndex, SumTreeCursor};
pub use fixed::FixedSumTree;
pub(crate) use segment::split_offsets;
pub use segment::{DeltaSummary, LineSummary, Segment, SizeIn, Summary};
pub(crate) use topology::NodeIndex;
pub use topology::{Branch, Left, Right};
