//! Shared topology for binary trees with implicit heap indices.

use std::{cmp, num::NonZeroU32};

/// A nonzero implicit-tree location, with root 1 and children 2i and 2i + 1.
///
/// Its ordering is in-order position, not numeric allocation order. An index does
/// not prove that its slot is allocated or occupied, and is not a stable identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub(crate) struct NodeIndex(NonZeroU32);

impl Ord for NodeIndex {
    /// Compare in-order topology keys rather than the numeric breadth-first indices.
    #[inline]
    fn cmp(&self, other: &Self) -> cmp::Ordering {
        self.order_key().cmp(&other.order_key())
    }
}

impl PartialOrd for NodeIndex {
    /// Compare in-order topology keys rather than the numeric breadth-first indices.
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

pub(crate) fn complete_left_len(nodes: usize) -> usize {
    let half_level = 1 << (nodes.ilog2() - 1);
    let last_level = nodes - (2 * half_level - 1);
    half_level - 1 + last_level.min(half_level)
}

impl NodeIndex {
    pub(super) fn complete_highest_slot(self, branch_count: usize) -> Option<usize> {
        let nodes = 2 * u64::from(u32::try_from(branch_count).ok()?) + 1;
        let height = nodes.ilog2();
        if self.get().ilog2() + height >= u32::BITS {
            return None;
        }
        let first = 1_u64 << height;
        let highest = (u64::from(self.get()) << height) + nodes - first;
        Some(u32::try_from(highest).ok()? as usize)
    }

    /// The root topology index, 1.
    pub(crate) const ROOT: Self = Self::new_const::<1>();

    /// Test whether this topology index is an ancestor of, or equal to, other, without checking occupancy.
    pub(super) fn is_ancestor_of(self, other: Self) -> bool {
        let depth = self.depth();
        let other_depth = other.depth();
        depth <= other_depth && other.get() >> (other_depth - depth) == self.get()
    }

    // Compare subtree midpoints at a common bit width to obtain in-order,
    // rather than the breadth-first order of the raw indices.
    /// Encode a common-width subtree midpoint so integer comparison follows in-order topology.
    #[inline]
    pub(crate) const fn order_key(self) -> u64 {
        ((self.get() as u64) * 2 + 1) << self.get().leading_zeros()
    }

    /// Construct an index from a compile-time nonzero integer.
    #[inline]
    const fn new_const<const I: u32>() -> Self {
        const { assert!(I != 0) };
        unsafe { Self::new_unchecked(I) }
    }

    /// Construct an index without validating its raw value.
    ///
    /// # Safety
    /// idx must be nonzero. Construction does not establish allocation or occupancy.
    #[inline]
    const unsafe fn new_unchecked(idx: u32) -> Self {
        Self(unsafe { NonZeroU32::new_unchecked(idx) })
    }

    /// Construct a topology index, returning None for zero; occupancy is not checked.
    #[inline]
    pub(super) fn new(idx: u32) -> Option<Self> {
        Some(Self(NonZeroU32::new(idx)?))
    }

    /// Return the raw stored coordinate or identity.
    #[inline]
    pub(crate) const fn get(self) -> u32 {
        self.0.get()
    }

    /// Convert the raw handle/index to the corresponding slab lookup index.
    #[inline]
    pub(crate) const fn as_usize(self) -> usize {
        self.get() as usize
    }

    /// Return the parent index, or None for the root.
    #[inline]
    pub(crate) fn parent(self) -> Option<Self> {
        Self::new(self.get() / 2)
    }

    /// Compute the parent without checking for the root.
    ///
    /// # Safety
    /// This index must not be the root, so integer division yields a nonzero index.
    #[inline]
    pub(super) const unsafe fn parent_unchecked(self) -> Self {
        debug_assert!(self.get() > 1, "root has no parent");
        unsafe { Self::new_unchecked(self.get() / 2) }
    }

    /// Compute the left child index; the caller must keep child indices representable in u32.
    #[inline]
    pub(crate) const fn left(self) -> Self {
        debug_assert!(self.get() <= u32::MAX / 2, "node index overflow");
        unsafe { Self::new_unchecked(self.get() * 2) }
    }

    /// Compute the right child index; the caller must keep child indices representable in u32.
    #[inline]
    pub(crate) const fn right(self) -> Self {
        debug_assert!(self.get() <= u32::MAX / 2, "node index overflow");
        unsafe { Self::new_unchecked(self.get() * 2 + 1) }
    }

    /// Test the encoded left-child parity; does not verify occupancy.
    #[inline]
    pub(crate) const fn is_left(self) -> bool {
        self.get() % 2 == 0
    }

    /// Compute the child chosen by B; the caller must keep its index representable in u32.
    #[inline]
    pub(crate) const fn branch<B: Branch>(self) -> Self {
        debug_assert!(self.get() <= u32::MAX / 2, "node index overflow");
        unsafe { Self::new_unchecked(self.get() * 2 + B::SIBLING_OFFSET) }
    }

    /// Compare this index's parity with the branch selected by B.
    #[inline]
    pub(super) const fn is_branch<B: Branch>(self) -> bool {
        self.get() % 2 == B::SIBLING_OFFSET
    }

    /// Return the number of encoded edges from the root.
    #[inline]
    const fn depth(self) -> u8 {
        self.get().ilog2() as u8
    }

    /// Return the left sibling of the closest right-branch ancestor, including
    /// this node if it is a right child. Its subtree immediately precedes ours.
    #[inline]
    pub(super) fn resolve_contributor(self) -> Option<Self> {
        let n = self.get();
        let c = (n >> n.trailing_zeros()) - 1;
        Self::new(c)
    }
}

/// A type-level choice of child direction in the implicit topology.
pub trait Branch {
    /// The opposite child direction.
    type Opposite: Branch;

    /// Child-index parity: zero for Left and one for Right.
    const SIBLING_OFFSET: u32;
}

/// The right branch, using child index 2i + 1.
pub struct Right;

impl Branch for Right {
    /// The opposite child direction.
    type Opposite = Left;

    /// Child-index parity: zero for Left and one for Right.
    const SIBLING_OFFSET: u32 = 1;
}

/// The left branch, using child index 2i.
pub struct Left;

impl Branch for Left {
    /// The opposite child direction.
    type Opposite = Right;

    /// Child-index parity: zero for Left and one for Right.
    const SIBLING_OFFSET: u32 = 0;
}
