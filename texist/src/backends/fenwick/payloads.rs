use std::ops::Range;

use unyk::collections::SmallVec;

use crate::fenwick::{FenwickChunk, FenwickSummary};

/// Editable payload kept in a fixed-identity chunk slot.
///
/// The byte count must be additive. Other summary components must remain
/// representable for any edit that stays within the supported byte length.
pub trait FenwickPayload: FenwickChunk {
    /// Read the additive byte count from a chunk or prefix summary.
    fn byte_count(summary: &Self::Summary) -> u32;

    /// Whether a local byte offset can be used as an edit endpoint.
    fn is_split(&self, offset: u32) -> bool {
        offset <= Self::byte_count(&self.summary())
    }

    /// Replace a local byte range. An absent replacement deletes the range.
    ///
    /// The model validates the endpoints and resulting byte length before calling
    /// this method. The new summary must represent the resulting payload.
    fn replace_bytes(&mut self, range: Range<u32>, replacement: Option<&Self>);

    /// Split off a bounded, nonempty suffix from an oversized payload.
    ///
    /// Leave a strictly smaller nonempty prefix in `self`. The two
    /// summaries must add up to the original. Return `None` when the
    /// payload fits its size policy or does not need to be split.
    fn split_oversized(&mut self) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }
}

/// Ordered payloads in a single Fenwick slot, with a cached total summary.
pub(super) struct Payloads<C: FenwickPayload> {
    parts: SmallVec<C, 1>,
    summary: C::Summary,
}

impl<C: FenwickPayload> Payloads<C> {
    pub(super) fn new(chunk: C) -> Self {
        let summary = chunk.summary();
        Self {
            parts: initial_parts(chunk),
            summary,
        }
    }

    pub(super) fn parts(&self) -> &[C] {
        &self.parts
    }

    pub(super) fn summary(&self) -> C::Summary {
        self.summary
    }

    pub(super) fn update(&mut self, edit: impl FnOnce(&mut SmallVec<C, 1>, &mut C::Summary)) {
        edit(&mut self.parts, &mut self.summary);
    }
}

pub(super) fn initial_parts<C: FenwickPayload>(chunk: C) -> SmallVec<C, 1> {
    let mut parts = SmallVec::new();
    parts.push(chunk);
    split_oversized(&mut parts, 0);
    parts
}

/// Locate a part and retain its prefix in every summary dimension.
pub(super) fn locate<C: FenwickPayload>(
    parts: &[C],
    at: u32,
    strict: bool,
    measure: &impl Fn(&C::Summary) -> u32,
) -> (usize, C::Summary) {
    let mut prefix = C::Summary::ZERO;
    let last = parts.len() - 1;
    for (index, part) in parts[..last].iter().enumerate() {
        let end = prefix
            .checked_add(part.summary())
            .expect("payload summary overflow");
        let offset = measure(&end);
        if offset > at || (!strict && offset == at) {
            return (index, prefix);
        }
        prefix = end;
    }
    (last, prefix)
}

pub(super) fn locate_with_prefix<'a, C: FenwickPayload>(
    parts: &'a [C],
    at: u32,
    strict: bool,
    measure: &impl Fn(&C::Summary) -> u32,
    prefix: C::Summary,
) -> (&'a C, C::Summary) {
    let (index, local_prefix) = locate(parts, at, strict, measure);
    let prefix = prefix
        .checked_add(local_prefix)
        .expect("payload prefix overflow");
    (&parts[index], prefix)
}

pub(super) fn is_split<C: FenwickPayload>(parts: &[C], byte: u32) -> bool {
    let (index, prefix) = locate(parts, byte, false, &C::byte_count);
    parts[index].is_split(byte - C::byte_count(&prefix))
}

pub(super) fn replace_parts<C: FenwickPayload>(
    parts: &mut SmallVec<C, 1>,
    summary: &mut C::Summary,
    range: Range<u32>,
    replacement: Option<&C>,
) {
    let inserted = replacement.map_or(0, |chunk| C::byte_count(&chunk.summary()));
    replace_parts_with(parts, summary, range, inserted, |part, range, first| {
        part.replace_bytes(range, if first { replacement } else { None });
        Vec::new()
    });
}

pub(super) fn replace_parts_with<C: FenwickPayload>(
    parts: &mut SmallVec<C, 1>,
    summary: &mut C::Summary,
    range: Range<u32>,
    inserted: u32,
    edit: impl Fn(&mut C, Range<u32>, bool) -> Vec<C>,
) {
    if range.is_empty() && inserted == 0 {
        return;
    }
    let (first, first_prefix) = locate(parts, range.start, false, &C::byte_count);
    let first_end = C::byte_count(&first_prefix) + C::byte_count(&parts[first].summary());
    let (last, prefix) = if range.end <= first_end {
        (first, first_prefix)
    } else {
        locate(parts, range.end, false, &C::byte_count)
    };
    let mut end = C::byte_count(&prefix) + C::byte_count(&parts[last].summary());
    let mut emptied = false;
    let mut extra_parts = Vec::new();
    for index in (first..=last).rev() {
        let part = &mut parts[index];
        let old = part.summary();
        let base = end - C::byte_count(&old);
        let start = range.start.saturating_sub(base);
        let stop = range.end.min(end) - base;
        let extra = edit(part, start..stop, index == first);
        debug_assert!(index == first || extra.is_empty());
        if index == first {
            extra_parts = extra;
        }
        let new = part.summary();
        *summary = summary
            .checked_sub(old)
            .and_then(|total| total.checked_add(new))
            .expect("invalid payload summary update");
        emptied |= C::byte_count(&new) == 0;
        end = base;
    }
    if extra_parts.is_empty() {
        split_oversized(parts, first);
    } else {
        for part in &extra_parts {
            *summary = summary
                .checked_add(part.summary())
                .expect("invalid payload summary update");
        }
        let tail = parts.split_off(first + 1);
        parts.extend(extra_parts);
        parts.extend(tail);
    }
    if emptied && parts.len() > 1 {
        if C::byte_count(summary) == 0 {
            parts.truncate(1);
        } else {
            parts.retain(|part| C::byte_count(&part.summary()) != 0);
        }
        if parts.len() == 1 {
            parts.shrink_to_fit();
        }
    }
}

fn split_oversized<C: FenwickPayload>(parts: &mut SmallVec<C, 1>, index: usize) {
    let Some(right) = parts[index].split_oversized() else {
        return;
    };
    let Some(next) = parts[index].split_oversized() else {
        parts.insert(index + 1, right);
        return;
    };
    let tail = parts.split_off(index + 1);
    let mut pieces = vec![right, next];
    while let Some(piece) = parts[index].split_oversized() {
        pieces.push(piece);
    }
    // Each split removes a suffix from the remaining prefix, so the suffixes
    // are collected from right to left.
    parts.extend(pieces.into_iter().rev());
    parts.extend(tail);
}
