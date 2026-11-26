pub(super) mod anchor;
pub(super) mod payloads;
pub(super) mod rope;
pub(super) mod slots;

use std::ops::Range;

use crate::backends::relocate::ChunkEdit;

fn validate_batch(
    size_before: u32,
    edits: &mut [(u32, u32)],
    inserted: u32,
) -> Result<u32, anchor::EditError> {
    if !edits.is_sorted() {
        edits.sort_unstable();
    }
    let mut size = size_before;
    let mut right = size;
    for &(start, end) in edits.iter().rev() {
        if end > size_before {
            return Err(anchor::EditError::OutOfBounds);
        }
        if end > right {
            return Err(anchor::EditError::OverlappingEdits);
        }
        size = (size - (end - start))
            .checked_add(inserted)
            .ok_or(anchor::EditError::SizeOverflow)?;
        right = start;
    }
    Ok(size)
}

struct SlotEdits {
    range: Range<u32>,
    inserted: u32,
    first: usize,
    last: usize,
    chunk_end: u32,
}

impl SlotEdits {
    fn edit(&self, index: usize, chunk_end: &mut u32, size: u32) -> ChunkEdit {
        let end = *chunk_end;
        let base = end - size;
        *chunk_end = base;
        ChunkEdit {
            start: self.range.start.max(base) - base,
            end: self.range.end.min(end) - base,
            inserted: if index == self.first {
                self.inserted
            } else {
                0
            },
            deleting: !self.range.is_empty(),
            starts_here: self.range.start >= base,
            ends_here: self.range.end <= end,
        }
    }
}

fn slot_edits(
    range: Range<u32>,
    inserted: u32,
    locate: impl Fn(u32, bool) -> (usize, u32),
    size: impl Fn(usize) -> u32,
) -> SlotEdits {
    let first = locate(range.start, false);
    slot_edits_from(range, inserted, first, locate, size)
}

fn slot_edits_from(
    range: Range<u32>,
    inserted: u32,
    (first, first_base): (usize, u32),
    locate: impl Fn(u32, bool) -> (usize, u32),
    size: impl Fn(usize) -> u32,
) -> SlotEdits {
    let first_end = first_base + size(first);
    let (last, chunk_end) = if !range.is_empty() && range.end >= first_end {
        let (last, base) = locate(range.end, true);
        (last, base + size(last))
    } else {
        (first, first_end)
    };
    SlotEdits {
        range,
        inserted,
        first,
        last,
        chunk_end,
    }
}
