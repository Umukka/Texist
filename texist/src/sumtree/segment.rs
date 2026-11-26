use std::ops::AddAssign;
use unyk::num::AdditiveIdentity;

use crate::model::unit::TextUnit;

/// Composable metadata for ordered segment concatenation.
///
/// ZERO represents an empty segment. combine must be associative and preserve operand
/// order. size reports canonical weight, measured in bytes for text segments.
pub trait Summary: Clone + AdditiveIdentity {
    /// Return canonical weight.
    fn size(&self) -> u32;
    /// Compose adjacent summaries in left-to-right order.
    fn combine(&self, other: &Self) -> Self;

    /// Whether the complete summaries are interchangeable in prefix composition.
    ///
    /// Implementations may return false conservatively. Returning true allows
    /// the tree to skip refreshing unaffected ancestor summaries.
    fn same_summary(&self, _other: &Self) -> bool {
        false
    }
}

/// The text length represented by a summary, measured in U.
pub trait SizeIn<U: TextUnit>: Summary {
    /// Return the represented length in U.
    fn size_in(&self) -> u32;
}

/// Line-break counts that compose across adjacent fragments of a logical line.
pub trait LineSummary: Summary {
    /// Counts line breaks, so concatenating fragments of a line adds no row.
    fn line_breaks(&self) -> u32;
}

/// Purely additive summary metadata that can propagate changes to ancestors.
///
/// Applying a leaf's delta to an ancestor must yield the same summary as
/// recombining that ancestor's children. Adding deltas must produce the
/// combined change from disjoint edits, including opposing changes in a batch.
pub trait DeltaSummary: Summary {
    /// An additive summary change that can be accumulated before application.
    type Delta: AddAssign;

    /// Return this summary's additive difference from other.
    fn delta(&self, other: &Self) -> Self::Delta;
    /// Apply an additive summary change.
    fn apply_delta(&mut self, delta: &Self::Delta);
}

/// A leaf value with a summary of its contents.
pub trait Segment {
    type Summary: Summary;

    fn summary(&self) -> Self::Summary;
}

/// Plan ordered cuts before moving or splitting any leaf contents.
pub(crate) fn split_offsets(weight: u32, max_weight: u32, floor: impl Fn(u32) -> u32) -> Vec<u32> {
    assert!(max_weight != 0, "maximum weight must be positive");
    if weight <= max_weight {
        return Vec::new();
    }
    let mut cuts = Vec::with_capacity(((weight - 1) / max_weight) as usize);
    let mut start = 0;
    while weight - start > max_weight {
        let remaining = weight - start;
        let target = start + remaining.div_ceil(remaining.div_ceil(max_weight));
        let mut cut = floor(target);
        if cut <= start {
            cut = floor(start + max_weight);
        }
        assert!(
            (start + 1..=start + max_weight).contains(&cut),
            "no legal storage split"
        );
        cuts.push(cut);
        start = cut;
    }
    cuts
}
