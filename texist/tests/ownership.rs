//! Unit-independent anchor creation and exact ownership of moved leaf contents.

use std::{cell::Cell, rc::Rc};
use texist::{
    anchor::bst::{Anchor, AnchorBst},
    bst::{TextSegment, TextSummary},
    model::{
        BoundsSpan,
        anchor::{
            AnchorAffinity, AnchorHandle, CoincidentAnchorAccess, CreateAnchor, CreatePair,
            DestroyAnchor, DestroyPair, PairAffinity, PairAnchors,
        },
    },
};
use unyk::num::AdditiveIdentity;

/// A summary deliberately implementing no SizeIn capability for any unit.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Length(u32);

impl AdditiveIdentity for Length {
    /// Empty content is the summary identity.
    const ZERO: Self = Self(0);
    /// Report whether this summary represents empty content.
    fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

impl TextSummary for Length {
    /// Report canonical byte length without a unit-specific trait implementation.
    fn size(&self) -> u32 {
        self.0
    }
    /// Concatenate canonical lengths.
    fn combine(&self, other: &Self) -> Self {
        Self(self.0 + other.0)
    }
}

/// One independently tracked byte of leaf ownership.
struct Token(Rc<Cell<usize>>);

impl Drop for Token {
    /// Record the unique destruction of this byte token.
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

/// A segment with no BytePosition or SizeIn implementations.
struct UnitlessSegment(Vec<Token>);

impl TextSegment for UnitlessSegment {
    /// Only canonical byte length is available.
    type Summary = Length;
    /// The fixture supports an identity mutation.
    type Mutation = ();
    /// Count owned byte tokens.
    fn summary(&self) -> Length {
        Length(self.0.len() as u32)
    }
    /// Leave content unchanged for the identity mutation.
    fn mutate(&mut self, (): ()) {}
    /// Transfer tokens to two segments without cloning ownership.
    fn split(mut self, at: u32) -> (Self, Self) {
        let right = self.0.split_off(at as usize);
        (self, Self(right))
    }
    /// Transfer both token arrays into one segment.
    fn merge(mut left: Self, right: Self) -> Self {
        left.0.extend(right.0);
        left
    }
}

/// The generic body is also a compile-time regression against requiring explicit units.
fn copy_anchor<S: TextSegment>(model: &mut AnchorBst<S>, source: Anchor) -> Anchor {
    model.create_anchor(source, AnchorAffinity::After)
}

/// Sentinel creation, anchor copying, and pair ownership work with canonical-only segments.
#[test]
fn anchor_and_pair_creation_need_no_unit_capabilities() {
    let drops: Vec<_> = (0..12).map(|_| Rc::new(Cell::new(0))).collect();
    {
        let segment = UnitlessSegment(drops.iter().map(|count| Token(Rc::clone(count))).collect());
        let mut model = AnchorBst::with_root(segment);
        let start = model.create_anchor(Anchor::START_SENTINEL, AnchorAffinity::Before);
        let end = model.create_anchor(Anchor::END_SENTINEL, AnchorAffinity::After);
        let copied = copy_anchor(&mut model, start);
        assert_eq!(
            model.coincident_anchors_of(start),
            model.coincident_anchors_of(copied)
        );
        let pair = model.create_pair(BoundsSpan::new(start, end), PairAffinity::Inner);
        let endpoints = model.pair_anchors(pair);
        assert_eq!(model.anchor_pair(endpoints.start), Some(pair));
        let pair_copy = model.create_pair(pair, PairAffinity::Outer);
        model.destroy_anchor(start);
        model.destroy_anchor(copied);
        model.destroy_anchor(end);
        model.destroy_pair(pair);
        model.destroy_pair(pair_copy);
        assert!(
            drops.iter().all(|count| count.get() == 0),
            "cut removal must preserve leaf content"
        );
    }
    assert!(
        drops.iter().all(|count| count.get() == 1),
        "leaf moves must neither leak nor double-drop content"
    );
}

struct PanicOnSplit(UnitlessSegment);

impl TextSegment for PanicOnSplit {
    type Summary = Length;
    type Mutation = ();

    fn summary(&self) -> Length {
        self.0.summary()
    }

    fn mutate(&mut self, (): ()) {}

    fn split(self, _: u32) -> (Self, Self) {
        panic!("test segment refuses to split");
    }

    fn merge(left: Self, right: Self) -> Self {
        Self(UnitlessSegment::merge(left.0, right.0))
    }
}

#[test]
fn a_panicking_segment_cannot_leave_a_tree_open_to_further_traversal() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let drops = Rc::new(Cell::new(0));
    let mut model = AnchorBst::with_root(PanicOnSplit(UnitlessSegment(vec![Token(Rc::clone(
        &drops,
    ))])));
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            model.create_anchor(Anchor::START_SENTINEL, AnchorAffinity::Before);
        }))
        .is_err()
    );

    let panic = catch_unwind(AssertUnwindSafe(|| model.rebalance_tree())).unwrap_err();
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"BST is unusable after a failed mutation")
    );
    drop(model);
    assert_eq!(drops.get(), 1);
}
