//! Fixed-size prefix sums and weighted lookup.

/// Nonnegative, component-wise additive metadata for a Fenwick tree.
///
/// Addition must be commutative and associative wherever the result fits.
/// Subtraction removes a known contribution. Implementations return
/// `None` for overflow or when a component would become negative.
pub trait FenwickSummary: Copy + Eq {
    const ZERO: Self;

    fn checked_add(self, other: Self) -> Option<Self>;
    fn checked_sub(self, other: Self) -> Option<Self>;
}

impl FenwickSummary for u32 {
    const ZERO: Self = 0;

    fn checked_add(self, other: Self) -> Option<Self> {
        u32::checked_add(self, other)
    }

    fn checked_sub(self, other: Self) -> Option<Self> {
        u32::checked_sub(self, other)
    }
}

impl<const N: usize> FenwickSummary for [u32; N] {
    const ZERO: Self = [0; N];

    fn checked_add(mut self, other: Self) -> Option<Self> {
        for (value, addend) in self.iter_mut().zip(other) {
            *value = value.checked_add(addend)?;
        }
        Some(self)
    }

    fn checked_sub(mut self, other: Self) -> Option<Self> {
        for (value, subtrahend) in self.iter_mut().zip(other) {
            *value = value.checked_sub(subtrahend)?;
        }
        Some(self)
    }
}

/// An item that contributes an additive summary to a Fenwick tree.
///
/// Its summary must remain stable while the item is stored in the tree.
pub trait FenwickChunk {
    type Summary: FenwickSummary;

    fn summary(&self) -> Self::Summary;
}

/// A fixed-size sequence of chunks with a separate array of aggregate summaries.
pub struct FenwickTree<C: FenwickChunk> {
    chunks: Box<[C]>,
    index: FenwickIndex<C::Summary>,
}

impl<C: FenwickChunk> FenwickTree<C> {
    /// Build the index over the supplied chunks in order.
    pub fn new(chunks: impl Into<Box<[C]>>) -> Self {
        let chunks = chunks.into();
        let index = FenwickIndex::new(chunks.len(), |i| chunks[i - 1].summary());
        Self { chunks, index }
    }

    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Borrow a chunk by its one-based index.
    pub fn get(&self, i: usize) -> Option<&C> {
        self.chunks.get(i.checked_sub(1)?)
    }

    /// Borrow all chunks in entry order.
    pub fn chunks(&self) -> &[C] {
        &self.chunks
    }

    // Only for changes unrelated to the chunk's summary.
    pub(crate) fn chunks_mut(&mut self) -> &mut [C] {
        &mut self.chunks
    }

    // The caller preflights the new total and must discard the tree if the
    // callback panics after changing the chunk.
    pub(crate) fn update_prevalidated(&mut self, i: usize, update: impl FnOnce(&mut C)) {
        let chunk = &mut self.chunks[i - 1];
        let old = chunk.summary();
        update(chunk);
        self.index.update(i, old, chunk.summary());
    }

    /// Return the summary of chunks 1 through `i`.
    pub fn prefix(&self, i: usize) -> C::Summary {
        self.index.prefix(i)
    }

    /// Locate a chunk by an additive projection of its summary.
    ///
    /// Uses the same boundary and out-of-range rules as [`FenwickIndex::locate_by`].
    pub fn locate_by(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&C::Summary) -> u32,
    ) -> (usize, u32) {
        self.index.locate_by(at, strict, measure)
    }

    pub(crate) fn locate_with_prefix(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&C::Summary) -> u32,
    ) -> (usize, C::Summary) {
        let mut prefix = C::Summary::ZERO;
        let (slot, _) = self.index.locate_inner(at, strict, measure, |cell| {
            prefix = prefix.checked_add(*cell).expect("Fenwick summary overflow");
        });
        (slot, prefix)
    }

    /// Replace a chunk and return the old one, updating its prefix summaries.
    ///
    /// Panics on an invalid index or if the new total is unrepresentable.
    /// Both checks happen before the tree changes.
    pub fn replace(&mut self, i: usize, chunk: C) -> C {
        let old = self
            .get(i)
            .expect("Fenwick chunk index out of bounds")
            .summary();
        let new = chunk.summary();
        if old != new {
            self.prefix(self.len())
                .checked_sub(old)
                .and_then(|prefix| prefix.checked_add(new))
                .expect("Fenwick summary overflow");
            self.index.update(i, old, new);
        }
        std::mem::replace(&mut self.chunks[i - 1], chunk)
    }
}

/// A fixed-size Fenwick tree for nonnegative weights.
///
/// Entries are numbered from one. The prefix at zero is empty. The total
/// summary must fit in `S`. Use [`FenwickTree`] to own the indexed chunks.
pub struct FenwickIndex<S = u32> {
    cells: Box<[S]>,
}

impl<S: FenwickSummary> FenwickIndex<S> {
    /// Build the tree in linear time, visiting weights in entry order.
    ///
    /// Panics if the total summary is unrepresentable.
    pub fn new(len: usize, mut weight: impl FnMut(usize) -> S) -> Self {
        let mut cells = Vec::with_capacity(len + 1);
        cells.push(S::ZERO);
        let mut total = S::ZERO;
        cells.extend((1..=len).map(|i| {
            let value = weight(i);
            total = total.checked_add(value).expect("Fenwick weight overflow");
            value
        }));
        for i in 1..=len {
            let parent = i + lowbit(i);
            if parent <= len {
                cells[parent] = cells[parent]
                    .checked_add(cells[i])
                    .expect("Fenwick summary overflow");
            }
        }
        Self {
            cells: cells.into_boxed_slice(),
        }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.cells.len() - 1
    }

    /// Whether the tree has zero entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Total weight of entries 1 through `i`.
    ///
    /// Panics if `i` exceeds the number of entries.
    #[inline]
    pub fn prefix(&self, mut i: usize) -> S {
        assert!(i <= self.len(), "Fenwick prefix index out of bounds");
        let mut sum = S::ZERO;
        while i != 0 {
            sum = sum
                .checked_add(self.cells[i])
                .expect("Fenwick summary overflow");
            i -= lowbit(i);
        }
        sum
    }

    /// Replace the weight at entry `i` in logarithmic time.
    ///
    /// The caller must supply the current weight as `old` and keep the new
    /// total representable as `S`. Panics if `i` is outside `1..=len()`.
    pub fn update(&mut self, mut i: usize, old: S, new: S) {
        assert!(
            (1..=self.len()).contains(&i),
            "Fenwick entry index out of bounds"
        );
        if old == new {
            return;
        }
        while i < self.cells.len() {
            let cell = &mut self.cells[i];
            *cell = cell
                .checked_sub(old)
                .and_then(|prefix| prefix.checked_add(new))
                .expect("invalid Fenwick summary update");
            i += lowbit(i);
        }
    }

    /// Find the first entry whose projected inclusive prefix is at least
    /// `at`, or strictly greater when `strict` is true.
    ///
    /// The measure must preserve addition and its projected total must fit
    /// in `u32`.
    ///
    /// Returns the one-based index and the prefix immediately before it.
    /// If no entry qualifies, returns the last entry and its preceding
    /// prefix. Panics if the tree is empty.
    #[inline]
    pub fn locate_by(&self, at: u32, strict: bool, measure: impl Fn(&S) -> u32) -> (usize, u32) {
        self.locate_inner(at, strict, measure, |_| {})
    }

    #[inline]
    fn locate_inner(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&S) -> u32,
        mut advance: impl FnMut(&S),
    ) -> (usize, u32) {
        let mut i = 0;
        let mut base = 0;
        let len = self.len();
        assert!(len != 0, "cannot locate an entry in an empty Fenwick tree");
        let mut bit = 1 << len.ilog2();
        while bit != 0 {
            let next = i + bit;
            // The final entry is the fallback, even when its prefix does not qualify.
            if next < len {
                let cell = &self.cells[next];
                let end = base + measure(cell);
                if end < at || (strict && end == at) {
                    advance(cell);
                    i = next;
                    base = end;
                }
            }
            bit >>= 1;
        }
        (i + 1, base)
    }
}

impl FenwickIndex<u32> {
    /// Locate an entry by its cumulative weight.
    #[inline]
    pub fn locate(&self, at: u32, strict: bool) -> (usize, u32) {
        self.locate_by(at, strict, |&weight| weight)
    }
}

#[inline]
fn lowbit(i: usize) -> usize {
    i & i.wrapping_neg()
}

#[cfg(test)]
mod tests {
    use super::{FenwickChunk, FenwickIndex, FenwickSummary, FenwickTree};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Counts(u32, u32);

    impl FenwickSummary for Counts {
        const ZERO: Self = Self(0, 0);

        fn checked_add(self, other: Self) -> Option<Self> {
            Some(Self(
                self.0.checked_add(other.0)?,
                self.1.checked_add(other.1)?,
            ))
        }

        fn checked_sub(self, other: Self) -> Option<Self> {
            Some(Self(
                self.0.checked_sub(other.0)?,
                self.1.checked_sub(other.1)?,
            ))
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Text<'a>(&'a str);

    impl FenwickChunk for Text<'_> {
        type Summary = Counts;

        fn summary(&self) -> Counts {
            Counts(
                self.0.len() as u32,
                self.0.bytes().filter(|&byte| byte == b'\n').count() as u32,
            )
        }
    }

    #[test]
    fn chunk_replacement_updates_each_summary_projection() {
        let mut tree = FenwickTree::new(vec![Text("a\n"), Text("β"), Text("c\n")]);
        assert_eq!(tree.prefix(3), Counts(6, 2));
        assert_eq!(tree.locate_by(2, true, |counts| counts.0), (2, 2));
        assert_eq!(tree.locate_by(1, true, |counts| counts.1), (3, 1));

        assert_eq!(tree.replace(2, Text("\n\nβ")), Text("β"));
        assert_eq!(tree.prefix(3), Counts(8, 4));
        assert_eq!(tree.locate_by(1, true, |counts| counts.1), (2, 1));
        assert_eq!(tree.chunks(), &[Text("a\n"), Text("\n\nβ"), Text("c\n")]);
        assert_eq!(tree.get(0), None);
    }

    #[test]
    fn chunk_replacement_leaves_the_tree_intact_on_total_overflow() {
        struct Weight(u32);

        impl FenwickChunk for Weight {
            type Summary = u32;

            fn summary(&self) -> u32 {
                self.0
            }
        }

        let mut tree = FenwickTree::new(vec![Weight(1), Weight(1), Weight(1)]);
        let overflow = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tree.replace(3, Weight(u32::MAX));
        }));
        assert!(overflow.is_err());
        assert_eq!(tree.get(3).unwrap().0, 1);
        assert_eq!(tree.prefix(3), 3);
    }

    #[test]
    fn prefixes_and_lookup_match_a_flat_sequence() {
        let mut weights = [0, 3, 0, 2, 4, 0, 0];
        let mut tree = FenwickIndex::new(weights.len(), |i| weights[i - 1]);
        for (index, new) in [(1, 0), (1, 2), (4, 0), (7, 3), (5, 1)] {
            tree.update(index, weights[index - 1], new);
            weights[index - 1] = new;
            for i in 0..=weights.len() {
                assert_eq!(tree.prefix(i), weights[..i].iter().sum::<u32>());
            }
            for at in 0..=tree.prefix(tree.len()) + 1 {
                for strict in [false, true] {
                    let mut prefix = 0;
                    let index = weights
                        .iter()
                        .position(|&weight| {
                            let end = prefix + weight;
                            let found = if strict { end > at } else { end >= at };
                            if !found {
                                prefix = end;
                            }
                            found
                        })
                        .unwrap_or(weights.len() - 1);
                    assert_eq!(
                        tree.locate(at, strict),
                        (index + 1, weights[..index].iter().sum())
                    );
                }
            }
        }
    }

    #[test]
    fn empty_tree_has_only_the_zero_prefix() {
        let tree = FenwickIndex::<u32>::new(0, |_| unreachable!());
        assert!(tree.is_empty());
        assert_eq!(tree.prefix(0), 0);
    }
}
