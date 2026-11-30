use texist::model::anchor::AnchorDeleteBehaviour;
use texist::model::anchor::CreateAnchor;
use texist::{
    backends::{
        AdaptiveSumTreeAnchor1D, AnchoredAdaptiveSumTree, BackendEditError as EditError,
        SumTreeAnchorSegment,
    },
    model::{
        BatchStructuralOffsetEditError, BoundsSpan, PositionSliceBatch, StructuralEdit,
        StructuralEditBatch,
        anchor::{
            AnchorAffinity, CoincidentAnchorAccess, PositionResolution, SpanResolution,
            StructuralEditModel,
        },
        unit::ByteUnit,
    },
    sumtree::{AdaptiveSumTree, FixedSumTree, Segment, SizeIn, Summary},
};
use unyk::num::AdditiveIdentity;

struct Token(&'static str);

#[derive(Clone)]
struct Order(String);

impl AdditiveIdentity for Order {
    const ZERO: Self = Self(String::new());

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }
}

impl Summary for Order {
    fn size(&self) -> u32 {
        self.0.len() as u32
    }

    fn combine(&self, right: &Self) -> Self {
        Self(self.0.clone() + &right.0)
    }
}

impl SizeIn<ByteUnit> for Order {
    fn size_in(&self) -> u32 {
        self.size()
    }
}

impl Segment for Token {
    type Summary = Order;

    fn summary(&self) -> Order {
        Order(self.0.to_owned())
    }
}

impl SumTreeAnchorSegment<ByteUnit> for Token {
    fn byte_at(&self, position: u32) -> Option<u32> {
        self.0
            .is_char_boundary(position as usize)
            .then_some(position)
    }

    fn units_at_byte(&self, byte: u32) -> Option<u32> {
        self.byte_at(byte)
    }
}

#[test]
fn ordered_leaf_iteration_follows_binary_tree_replacements() {
    let mut tree = AdaptiveSumTree::new(vec![Token("a"), Token("b"), Token("c")]);
    let original_middle = tree.leaf_at(1);
    tree.replace(1..2, vec![Token("X")]);
    assert_eq!(tree.leaf_at(1), original_middle);
    assert_eq!(
        tree.leaves().map(|token| token.0).collect::<String>(),
        "aXc"
    );

    tree.replace(0..2, vec![Token("d"), Token("e"), Token("f")]);
    assert_eq!(
        tree.leaves().map(|token| token.0).collect::<String>(),
        "defc"
    );
    let mut leaves = tree.leaves();
    assert_eq!(leaves.next_back().map(|token| token.0), Some("c"));
    assert_eq!(leaves.next().map(|token| token.0), Some("d"));
    assert_eq!(leaves.len(), 2);
    assert_eq!(leaves.rev().map(|token| token.0).collect::<String>(), "fe");

    tree.replace(0..4, vec![Token("g")]);
    assert_eq!(tree.leaves().map(|token| token.0).collect::<String>(), "g");
    assert_eq!(tree.get(tree.leaf_at(0)).0, "g");
}

#[test]
fn fixed_slots_split_without_reordering_noncommutative_summaries() {
    let mut tree = FixedSumTree::new([Token("ab"), Token("c"), Token("d")]);
    tree.update(0, |segments| {
        segments[0] = Token("a");
        segments.push(Token("b"));
        segments.push(Token("x"));
    });
    tree.update(1, |segments| segments.truncate(0));
    assert_eq!(tree.slot_count(), 3);
    assert_eq!(tree.segments(0).len(), 3);
    assert_eq!(tree.prefix(2).0, "abx");
    assert_eq!(tree.summary().0, "abxd");
    assert_eq!(tree.locate(3, false, Summary::size), Some((0, 0)));
    assert_eq!(tree.locate(3, true, Summary::size), Some((2, 3)));
    let mut visited = String::new();
    tree.visit(0..3, |segment| visited.push_str(segment.0));
    assert_eq!(visited, "abxd");
}

#[test]
fn custom_segments_can_split_with_live_anchor_handles() {
    let mut tree = AnchoredAdaptiveSumTree::from_segments([Token("aé"), Token("z")]);
    let before = tree
        .try_create_anchor(
            ByteUnit::position(3),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();
    let after = tree
        .try_create_anchor(
            ByteUnit::position(3),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        )
        .unwrap();

    let position = ByteUnit::position(2);
    assert_eq!(
        tree.try_replace_with(
            BoundsSpan::new(position, position),
            ByteUnit::size(1),
            |_, _| {
                panic!("invalid coordinates should never reach the callback");
            }
        ),
        Err(EditError::InvalidSplit),
    );

    let position = ByteUnit::position(3);
    tree.try_replace_with(
        BoundsSpan::new(position, position),
        ByteUnit::size(2),
        |old, range| {
            assert_eq!(old.iter().map(|token| token.0).collect::<String>(), "aéz");
            assert_eq!(range, 3..3);
            vec![Token("aé"), Token("XY"), Token("z")]
        },
    )
    .unwrap();

    assert_eq!(tree.summary().0, "aéXYz");
    assert_eq!(tree.segments().len(), 3);
    assert_eq!(tree.try_resolve_anchor::<ByteUnit>(before).unwrap().raw, 3);
    assert_eq!(tree.try_resolve_anchor::<ByteUnit>(after).unwrap().raw, 5);
}

#[test]
fn length_only_edits_update_anchors_and_reject_overlapping_batches() {
    let mut tree = AdaptiveSumTreeAnchor1D::with_size(ByteUnit::size(6000));
    let at = ByteUnit::position(2048);
    let before = tree
        .try_create_anchor(at, AnchorAffinity::Before, AnchorDeleteBehaviour::Destroy)
        .unwrap();
    let after = tree
        .try_create_anchor(at, AnchorAffinity::After, AnchorDeleteBehaviour::Destroy)
        .unwrap();
    let group = tree.coincident_anchors_of(before);
    assert_eq!(tree.coincident_anchors(group).len(), 2);

    tree.try_apply_structural_edit(StructuralEdit::insert(
        at,
        ByteUnit::size(3000),
        Box::new([9000]),
    ))
    .unwrap();
    assert_eq!(tree.resolve_position(before).raw, 2048);
    assert_eq!(tree.resolve_position(after).raw, 5048);
    let endpoints = BoundsSpan::new(
        tree.create_anchor(
            ByteUnit::position(5000),
            AnchorAffinity::Before,
            AnchorDeleteBehaviour::Destroy,
        ),
        tree.create_anchor(
            ByteUnit::position(7500),
            AnchorAffinity::After,
            AnchorDeleteBehaviour::Destroy,
        ),
    );

    let starts = [ByteUnit::position(4), ByteUnit::position(2)];
    let starts = PositionSliceBatch::new(&starts);
    assert_eq!(
        tree.try_apply_structural_batch(StructuralEditBatch::new(
            &starts,
            ByteUnit::offset(3),
            ByteUnit::size(4),
            Box::new([]),
        )),
        Err(BatchStructuralOffsetEditError::OverlappingEdits)
    );
    assert_eq!(tree.size().raw, 9000);
    assert!(tree.try_resolve_span(endpoints.clone()).is_ok());

    tree.try_apply_structural_edit(StructuralEdit::delete(
        ByteUnit::position(6500),
        ByteUnit::offset(-4000),
    ))
    .unwrap();
    assert_eq!(tree.size().raw, 5000);
    assert!(tree.try_resolve_span(endpoints.clone()).is_err());
    assert!(tree.try_resolve_anchor::<ByteUnit>(after).is_err());
    assert_eq!(tree.resolve_position(before).raw, 2048);

    tree.try_apply_structural_edit(StructuralEdit::delete(
        ByteUnit::position(0),
        ByteUnit::offset(5000),
    ))
    .unwrap();
    assert_eq!((tree.size().raw, tree.chunk_count()), (0, 1));
}

#[test]
fn fixed_tree_matches_flat_prefixes_for_uneven_topologies() {
    for count in 1..=33 {
        let mut tree = FixedSumTree::new((0..count).map(|_| Token("a")));
        for slot in 0..count {
            tree.update(slot, |segments| {
                segments[0] = Token("b");
                if slot % 2 == 0 {
                    segments.push(Token("c"));
                }
            });
        }
        let mut prefix = String::new();
        for slot in 0..count {
            let base = prefix.len() as u32;
            assert_eq!(tree.prefix(slot).0, prefix);
            assert_eq!(tree.locate(base, true, Summary::size), Some((slot, base)));
            let expected = if slot % 2 == 0 { "bc" } else { "b" };
            assert_eq!(
                tree.segments(slot)
                    .iter()
                    .map(|token| token.0)
                    .collect::<String>(),
                expected
            );
            prefix.push_str(expected);
        }
        assert_eq!(tree.summary().0, prefix);
        assert_eq!(tree.prefix(count).0, prefix);
        assert_eq!(
            tree.locate(prefix.len() as u32 + 1, false, Summary::size),
            None
        );
    }
}
