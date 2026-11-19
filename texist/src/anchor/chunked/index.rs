use unyk::collections::SlabArray;

/// One-based Fenwick tree. The logical length excludes any unused slab slots.
pub(super) struct Fenwick {
    cells: SlabArray<u32>,
    len: usize,
}

impl Fenwick {
    pub(super) fn new(len: usize, mut weight: impl FnMut(usize) -> u32) -> Self {
        let mut cells = SlabArray::with_first(0);
        while cells.len() < len {
            cells.grow_with_default();
        }
        for i in 1..=len {
            *cells.get_mut_strict(i) = weight(i);
        }
        for i in 1..=len {
            let parent = i + lowbit(i);
            if parent <= len {
                *cells.get_mut_strict(parent) += *cells.get_strict(i);
            }
        }
        Self { cells, len }
    }

    /// Total weight of chunks 1 through i.
    #[inline]
    pub(super) fn prefix(&self, mut i: usize) -> u32 {
        debug_assert!(i <= self.len);
        let mut sum = 0;
        while i != 0 {
            // SAFETY: Each step starts at a nonzero index and clears a bit.
            sum += unsafe { *self.cells.get_unchecked(i) };
            i -= lowbit(i);
        }
        sum
    }

    pub(super) fn update(&mut self, mut i: usize, old: u32, new: u32) {
        if old == new {
            return;
        }
        debug_assert!((1..=self.len).contains(&i));
        while i <= self.len {
            // SAFETY: i starts in the logical tree and each step increases it.
            let cell = unsafe { self.cells.get_mut_unchecked(i) };
            *cell = *cell - old + new;
            i += lowbit(i);
        }
    }

    /// The first chunk whose end is >= at, or > at when strict.
    /// If there is no such chunk, return the last chunk and its base.
    #[inline]
    pub(super) fn locate(&self, at: u32, strict: bool) -> (usize, u32) {
        let mut i = 0;
        let mut base = 0;
        let mut bit = 1 << self.len.ilog2();
        while bit != 0 {
            let next = i + bit;
            if next <= self.len {
                // SAFETY: bit is nonzero, and next is bounded by the logical length.
                let end = base + unsafe { *self.cells.get_unchecked(next) };
                if end < at || (strict && end == at) {
                    i = next;
                    base = end;
                }
            }
            bit >>= 1;
        }
        if i == self.len {
            (i, self.prefix(i - 1))
        } else {
            (i + 1, base)
        }
    }
}

#[inline]
fn lowbit(i: usize) -> usize {
    i & i.wrapping_neg()
}
