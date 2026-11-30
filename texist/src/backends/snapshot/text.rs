//! Immutable UTF-8 snapshots shared by the concrete rope wrappers.

use crate::{
    backends::{
        ChunkCounts, TextMetadata,
        text::{line_breaks_before, split_text},
    },
    fenwick::FenwickSummary,
    model::{
        AbsolutePosition, BoundsSpan, PositionError, ReadTextSpan, Row, TextLength, TextLineCount,
        TextLineIndex, TextSize, VisitTextLines, WriteText, unit::TextUnit,
    },
    sumtree::{SizeIn, Summary},
};
use std::{
    io::{self, Write},
    ops::Range,
    sync::Arc,
};

const SNAPSHOT_CHUNK_BYTES: usize = 4096;

/// An immutable, independently owned view of a snapshot-capable rope.
///
/// Cloning a snapshot shares its slot directory. Reads scan slot summaries to
/// locate endpoints and read text directly from the shared slots.
#[derive(Clone)]
pub struct TextSnapshot {
    pub(in crate::backends) slots: Arc<Vec<Arc<SnapshotSlot>>>,
    pub(in crate::backends) total: ChunkCounts,
}

pub(in crate::backends) struct SnapshotSlot {
    text: Box<str>,
    counts: ChunkCounts,
}

impl SnapshotSlot {
    pub(in crate::backends) fn new(text: String, counts: ChunkCounts) -> Arc<Self> {
        Arc::new(Self {
            text: text.into_boxed_str(),
            counts,
        })
    }

    fn from_text(text: String) -> Arc<Self> {
        let counts = ChunkCounts::from_text(&text);
        Self::new(text, counts)
    }
}

impl TextSnapshot {
    /// Return the length of the captured text in the requested coordinate unit.
    pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
    where
        TextMetadata: SizeIn<U>,
    {
        TextSize::new(SizeIn::<U>::size_in(&self.total))
    }

    fn locate(
        &self,
        mut position: u32,
        measure: impl Fn(&ChunkCounts) -> u32,
    ) -> (&SnapshotSlot, u32, u32, u32) {
        let mut bytes = 0;
        let mut breaks = 0;
        for (i, slot) in self.slots.iter().enumerate() {
            let size = measure(&slot.counts);
            if position < size || i + 1 == self.slots.len() {
                return (slot, position, bytes, breaks);
            }
            position -= size;
            bytes += slot.counts.size();
            breaks += slot.counts.line_breaks();
        }
        unreachable!("a snapshot always has a slot")
    }

    pub(in crate::backends) fn byte_at<U: TextUnit>(
        &self,
        at: AbsolutePosition<U>,
    ) -> Result<u32, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        if at.raw > self.size_in::<U>().raw {
            return Err(PositionError::OutOfBounds);
        }
        let (slot, local, bytes, _) = self.locate(at.raw, SizeIn::<U>::size_in);
        U::try_byte_position_in(&slot.text, local)
            .map(|offset| bytes + offset)
            .ok_or(PositionError::InvalidSplit)
    }

    pub(in crate::backends) fn from_rope_text(rope: &impl WriteText) -> Self {
        let mut bytes = Vec::new();
        rope.try_write_to(&mut bytes)
            .expect("writing to a Vec cannot fail");
        let text = String::from_utf8(bytes).expect("rope contains UTF-8");
        let total = ChunkCounts::from_text(&text);
        let slots = Self::split(text).collect();
        Self {
            slots: Arc::new(slots),
            total,
        }
    }

    fn split(text: String) -> impl Iterator<Item = Arc<SnapshotSlot>> {
        split_text(text, SNAPSHOT_CHUNK_BYTES)
            .into_iter()
            .map(SnapshotSlot::from_text)
    }

    pub(in crate::backends) fn replace_bytes(&mut self, bytes: Range<u32>, content: &str) {
        if bytes.is_empty() && content.is_empty() {
            return;
        }
        let mut first = 0;
        let mut base = 0;
        for slot in self.slots.iter() {
            let end = base + slot.counts.size();
            if bytes.start <= end {
                break;
            }
            first += 1;
            base = end;
        }
        let mut last = first;
        let mut last_base = base;
        let mut replaced = ChunkCounts::default();
        for slot in &self.slots[first..] {
            replaced = replaced.combine(&slot.counts);
            let end = last_base + slot.counts.size();
            if bytes.end <= end {
                break;
            }
            last += 1;
            last_base = end;
        }
        let start = (bytes.start - base) as usize;
        let end = (bytes.end - last_base) as usize;
        let left = &self.slots[first].text[..start];
        let right = &self.slots[last].text[end..];
        let mut text = String::with_capacity(left.len() + content.len() + right.len());
        text.push_str(left);
        text.push_str(content);
        text.push_str(right);
        let counts = ChunkCounts::from_text(&text);
        let slots = Arc::make_mut(&mut self.slots);
        if text.is_empty() && last - first + 1 < slots.len() {
            slots.drain(first..=last);
        } else {
            drop(slots.splice(first..=last, Self::split(text)));
        }
        self.total = self.total.checked_sub(replaced).unwrap().combine(&counts);
    }

    fn append_bytes(&self, range: Range<u32>, out: &mut String) {
        let mut base = 0;
        for slot in &*self.slots {
            let end = base + slot.counts.size();
            let start = range.start.max(base);
            let last = range.end.min(end);
            if start < last {
                out.push_str(&slot.text[(start - base) as usize..(last - base) as usize]);
            }
            if end >= range.end {
                break;
            }
            base = end;
        }
    }

    fn line_break_at(&self, ordinal: u32) -> u32 {
        let (slot, local, bytes, _) = self.locate(ordinal, ChunkCounts::line_breaks);
        bytes
            + memchr::memchr_iter(b'\n', slot.text.as_bytes())
                .nth(local as usize)
                .expect("line summary matches slot text") as u32
    }
}

impl<U: TextUnit> TextLength<U> for TextSnapshot
where
    TextMetadata: SizeIn<U>,
{
    fn size_in(&self) -> TextSize<U> {
        self.size_in::<U>()
    }
}

impl<U: TextUnit> ReadTextSpan<BoundsSpan<AbsolutePosition<U>>> for TextSnapshot
where
    TextMetadata: SizeIn<U>,
{
    fn try_read_span_into(
        &self,
        bounds: BoundsSpan<AbsolutePosition<U>>,
        out: &mut String,
    ) -> Result<(), PositionError> {
        let bounds = bounds.normalized();
        // An empty span is a no-op, matching Fixed SumTree span reads.
        if !bounds.is_empty() {
            let start = self.byte_at(bounds.start)?;
            let end = self.byte_at(bounds.end)?;
            self.append_bytes(start..end, out);
        }
        Ok(())
    }
}

impl TextLineCount for TextSnapshot {
    fn line_count(&self) -> u32 {
        self.total.line_breaks().saturating_add(1)
    }
}

impl<U: TextUnit> TextLineIndex<U> for TextSnapshot
where
    TextMetadata: SizeIn<U>,
{
    fn try_line_at(&self, position: AbsolutePosition<U>) -> Result<Row, PositionError> {
        if position.raw > self.size_in::<U>().raw {
            return Err(PositionError::OutOfBounds);
        }
        let (slot, local, _, breaks) = self.locate(position.raw, SizeIn::<U>::size_in);
        Ok(Row::new(
            breaks + line_breaks_before::<U>(&slot.text, local),
        ))
    }
}

impl ReadTextSpan<Row> for TextSnapshot {
    fn try_read_span_into(&self, row: Row, out: &mut String) -> Result<(), PositionError> {
        let row = row.get();
        let breaks = self.total.line_breaks();
        if row > breaks {
            return Err(PositionError::OutOfBounds);
        }
        let start = if row == 0 {
            0
        } else {
            self.line_break_at(row - 1) + 1
        };
        let end = if row == breaks {
            self.total.size()
        } else {
            self.line_break_at(row)
        };
        self.append_bytes(start..end, out);
        Ok(())
    }
}

impl VisitTextLines for TextSnapshot {}

impl crate::backends::query::QueryChunks for TextSnapshot {
    fn query_chunks(&self, start: u32) -> impl Iterator<Item = &str> {
        assert!(start <= self.total.size(), "search bound is out of bounds");
        let mut remaining = start;
        let first = self
            .slots
            .iter()
            .take_while(|slot| {
                if remaining < slot.counts.size() {
                    return false;
                }
                remaining -= slot.counts.size();
                true
            })
            .count();
        let first = first.min(self.slots.len() - 1);
        let offset = if start == self.total.size() {
            self.slots[first].counts.size()
        } else {
            remaining
        };
        crate::backends::query::clip_first(
            self.slots[first..].iter().map(|slot| slot.text.as_ref()),
            offset,
        )
    }
}

impl WriteText for TextSnapshot {
    fn try_write_to(&self, mut writer: impl Write) -> io::Result<()> {
        for slot in &*self.slots {
            writer.write_all(slot.text.as_bytes())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_replacement_keeps_other_chunks_shared() {
        let text = "x".repeat(9000);
        let total = ChunkCounts::from_text(&text);
        let mut live = TextSnapshot {
            slots: Arc::new(TextSnapshot::split(text).collect()),
            total,
        };
        let old = live.clone();
        let middle_start = old.slots[0].counts.size();
        live.replace_bytes(middle_start + 1..middle_start + 2, "é");
        assert!(!Arc::ptr_eq(&old.slots, &live.slots));
        assert!(Arc::ptr_eq(&old.slots[0], &live.slots[0]));
        assert!(!Arc::ptr_eq(&old.slots[1], &live.slots[1]));
        assert!(Arc::ptr_eq(&old.slots[2], live.slots.last().unwrap()));
        assert_eq!(old.total.size(), 9000);
        assert_eq!(live.total.size(), 9001);
        live.replace_bytes(0..9001, "");
        assert_eq!(live.slots.len(), 1);
        assert!(live.slots[0].text.is_empty());
        assert_eq!(old.total.size(), 9000);
    }
}
