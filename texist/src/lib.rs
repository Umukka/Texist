//! Boundary subdivision trees, persistent anchor identities, and UTF-8 rope segments.
//!
//! The model module defines position/span vocabulary and capabilities. BST stores
//! full binary subdivisions with local summaries. Absolute positions follow
//! from those summaries. Anchor models add ownership and affinity, and rope
//! segments retain the actual text.

pub mod anchor;
pub mod bst;
// pub mod edit_history;
pub mod model;
pub mod rope;
pub mod sumtree;
