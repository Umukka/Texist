//! Boundary subdivision trees, persistent anchor identities, and UTF-8 rope segments.
//!
//! The model module defines position/span vocabulary and capabilities. BST stores
//! full binary subdivisions with local summaries. Absolute positions follow
//! from those summaries. Anchor models add ownership and affinity, and rope
//! segments retain the actual text. Concrete models are exported by [`backends`].

pub mod backends;
pub mod edit_history;
pub mod fenwick;
pub mod model;
pub mod sumtree;

/// The boundary subdivision tree. Its canonical module is [sumtree::bst].
pub use sumtree::bst;
