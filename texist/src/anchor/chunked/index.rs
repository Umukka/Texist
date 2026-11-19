/// Fixed-size Fenwick tree with one-based indices. Cell zero is unused.
pub(super) struct Fenwick {
    cells: Box<[u32]>,
}

impl Fenwick {
    pub(super) fn new(len: usize, weight: impl FnMut(usize) -> u32) -> Self {
        let mut cells = Vec::with_capacity(len + 1);
        cells.push(0);
        cells.extend((1..=len).map(weight));
        for i in 1..=len {
            let parent = i + lowbit(i);
            if parent <= len {
                cells[parent] += cells[i];
            }
        }
        Self {
            cells: cells.into_boxed_slice(),
        }
    }

    /// Total weight of chunks 1 through i.
    #[inline]
    pub(super) fn prefix(&self, mut i: usize) -> u32 {
        debug_assert!(i < self.cells.len());
        let mut sum = 0;
        while i != 0 {
            // SAFETY: The input index is in bounds and each step decreases it.
            sum += unsafe { *self.cells.get_unchecked(i) };
            i -= lowbit(i);
        }
        sum
    }

    pub(super) fn update(&mut self, mut i: usize, old: u32, new: u32) {
        if old == new {
            return;
        }
        debug_assert!((1..self.cells.len()).contains(&i));
        while i < self.cells.len() {
            let cell = &mut self.cells[i];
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
        let len = self.cells.len() - 1;
        let mut bit = 1 << len.ilog2();
        while bit != 0 {
            let next = i + bit;
            if next < self.cells.len() {
                let end = base + self.cells[next];
                if end < at || (strict && end == at) {
                    i = next;
                    base = end;
                }
            }
            bit >>= 1;
        }
        if i == len {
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
