//! Immutable UTF-8 snapshots shared by the concrete rope wrappers.

use crate::{
    backends::{
        ChunkCounts, TextMetadata,
        text::{line_breaks_before, split_text},
    },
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

mod tree;
use tree::Node;

/// An immutable view of a snapshot-capable rope.
/// Clones share the root of a balanced tree of UTF-8 chunks.
#[derive(Clone)]
pub struct TextSnapshot {
    root: Arc<Node>,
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
    pub(in crate::backends) fn from_slots(
        slots: impl IntoIterator<Item = Arc<SnapshotSlot>>,
    ) -> Self {
        let slots: Vec<_> = slots.into_iter().collect();
        Self {
            root: Node::build(&slots)
                .unwrap_or_else(|| Node::leaf(SnapshotSlot::from_text(String::new()))),
        }
    }

    pub(in crate::backends) fn replace_slot(&mut self, index: usize, slot: Arc<SnapshotSlot>) {
        self.root = self.root.replace_slot(index, slot);
    }

    #[cfg(test)]
    pub(in crate::backends) fn shares_root(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.root, &other.root)
    }

    #[cfg(test)]
    pub(in crate::backends) fn chunks(&self) -> impl Iterator<Item = &str> {
        tree::Chunks::from_byte(&self.root, 0).map(|slot| slot.text.as_ref())
    }

    /// Return the length of the captured text in the requested coordinate unit.
    pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
    where
        Self: crate::model::TextLength<U>,
    {
        crate::model::TextLength::size_in(self)
    }

    fn locate(
        &self,
        mut position: u32,
        measure: impl Fn(&ChunkCounts) -> u32,
    ) -> (&SnapshotSlot, u32, u32, u32) {
        let mut node = &*self.root;
        let mut bytes = 0;
        let mut breaks = 0;
        loop {
            match &node.data {
                tree::Data::Leaf(slot) => return (slot, position, bytes, breaks),
                tree::Data::Branch(left, right) => {
                    let size = measure(&left.counts);
                    if position < size {
                        node = left;
                    } else {
                        position -= size;
                        bytes += left.counts.size();
                        breaks += left.counts.line_breaks();
                        node = right;
                    }
                }
            }
        }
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
        Self::from_slots(Self::split(text))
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
        if self.root.counts.size() == 0 {
            *self = Self::from_slots(Self::split(content.to_owned()));
            return;
        }
        let (first, start, first_base, _) = self.locate(bytes.start, Summary::size);
        let (last, end, last_base, _) = self.locate(bytes.end, Summary::size);
        let prefix = &first.text[..start as usize];
        let suffix = &last.text[end as usize..];
        let mut text = String::with_capacity(prefix.len() + content.len() + suffix.len());
        text.push_str(prefix);
        text.push_str(content);
        text.push_str(suffix);

        let (left, rest) = Node::split_at(Some(self.root.clone()), first_base);
        let (_, right) = Node::split_at(rest, last_base + last.counts.size() - first_base);
        let middle = if text.is_empty() {
            None
        } else {
            Node::build(&Self::split(text).collect::<Vec<_>>())
        };
        self.root = Node::join(Node::join(left, middle), right)
            .unwrap_or_else(|| Node::leaf(SnapshotSlot::from_text(String::new())));
    }

    fn append_bytes(&self, range: Range<u32>, out: &mut String) {
        let mut remaining = range.end - range.start;
        for chunk in self.chunks_from(range.start) {
            let take = (remaining as usize).min(chunk.len());
            out.push_str(&chunk[..take]);
            remaining -= take as u32;
            if remaining == 0 {
                break;
            }
        }
    }

    fn chunks_from(&self, start: u32) -> impl Iterator<Item = &str> {
        let (_, offset, _, _) = self.locate(start, Summary::size);
        crate::backends::query::clip_first(
            tree::Chunks::from_byte(&self.root, start).map(|slot| slot.text.as_ref()),
            offset,
        )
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
        TextSize::new(SizeIn::<U>::size_in(&self.root.counts))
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
        self.root.counts.line_breaks().saturating_add(1)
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
        let breaks = self.root.counts.line_breaks();
        if row > breaks {
            return Err(PositionError::OutOfBounds);
        }
        let start = if row == 0 {
            0
        } else {
            self.line_break_at(row - 1) + 1
        };
        let end = if row == breaks {
            self.root.counts.size()
        } else {
            self.line_break_at(row)
        };
        self.append_bytes(start..end, out);
        Ok(())
    }
}

impl VisitTextLines for TextSnapshot {}

impl crate::backends::query::QueryChunks for TextSnapshot {
    fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
        assert!(
            start <= self.root.counts.size(),
            "search bound is out of bounds"
        );
        let (_, _, base, _) = self.locate(start, Summary::size);
        (
            base,
            tree::Chunks::from_byte(&self.root, start).map(|slot| slot.text.as_ref()),
        )
    }
}

impl WriteText for TextSnapshot {
    fn try_write_to(&self, mut writer: impl Write) -> io::Result<()> {
        for slot in tree::Chunks::from_byte(&self.root, 0) {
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
        let mut live = TextSnapshot::from_slots(TextSnapshot::split(text));
        let old = live.clone();
        let before: Vec<_> = old.chunks().collect();
        let middle_start = before[0].len() as u32;
        live.replace_bytes(middle_start + 1..middle_start + 2, "é");
        assert!(!old.shares_root(&live));
        let after: Vec<_> = live.chunks().collect();
        assert!(std::ptr::eq(before[0], after[0]));
        assert!(!std::ptr::eq(before[1], after[1]));
        assert!(std::ptr::eq(before[2], after[2]));
        assert_eq!(old.root.counts.size(), 9000);
        assert_eq!(live.root.counts.size(), 9001);
        live.replace_bytes(0..9001, "");
        assert_eq!(live.chunks().collect::<Vec<_>>(), [""]);
        assert_eq!(old.root.counts.size(), 9000);
    }
}
