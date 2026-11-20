//! Plan and apply text edits and leaf splits.

use super::{ChunkCounts, MAX_LEAF_WEIGHT, RopeChunk, TextMetadata};
use crate::rope::text::split_at_bytes;
use crate::{
    bst::{EditError, SizeIn},
    model::{
        AbsolutePosition, BoundsSpan, TextSpanBatch,
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{LeafIndex, Segment, SumTree, Summary},
};
use std::ops::Range;

impl SumTree<RopeChunk> {
    /// Insert UTF-8 text at an absolute coordinate.
    pub(in crate::rope) fn insert<U: TextUnit>(
        &mut self,
        position: AbsolutePosition<U>,
        text: impl AsRef<str>,
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.try_insert(position, text)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Delete the text and covered anchors in normalized bounds.
    pub(in crate::rope) fn delete<U: TextUnit>(&mut self, span: BoundsSpan<AbsolutePosition<U>>)
    where
        TextMetadata: SizeIn<U>,
    {
        self.try_delete(span)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// Replace the text and update anchors in normalized bounds.
    pub(in crate::rope) fn replace_text<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) where
        TextMetadata: SizeIn<U>,
    {
        self.try_replace(span, text)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub(in crate::rope) fn try_insert<U: TextUnit>(
        &mut self,
        position: AbsolutePosition<U>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.try_replace(BoundsSpan::at(position), text)
    }

    pub(in crate::rope) fn try_delete<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.try_replace(span, "")
    }

    /// Replace normalized bounds and maintain the chunk size thresholds.
    pub(in crate::rope) fn try_replace<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        if let Some(edit) = self.prepare_edit(span, text.as_ref())? {
            self.apply_edit(edit);
        }
        Ok(())
    }

    /// Replace disjoint spans expressed in the original document coordinates.
    ///
    /// Spans may touch and may be supplied in any order. The replacement text is
    /// inserted once at every span. Text chunks are updated from right to left so
    /// earlier original coordinates remain valid during the operation.
    pub(in crate::rope) fn try_batch_replace<U: TextUnit>(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: impl AsRef<str>,
    ) -> Result<(), EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let text = text.as_ref();
        let ranges = self.prepare_batch(spans, text)?;
        self.apply_batch(&ranges, text);
        Ok(())
    }
}

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>> SumTree<L> {
    pub(in crate::rope) fn prepare_batch<U: TextUnit>(
        &self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) -> Result<Vec<BatchEdit>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let inserted = u32::try_from(text.len()).map_err(|_| EditError::SizeOverflow)?;
        let mut ranges = Vec::with_capacity(spans.len() as usize);
        for index in 0..spans.len() {
            let span = spans.get(index).normalized();
            let (start, end) = (span.start.raw, span.end.raw);
            let first = self.locate_split::<U>(start, true)?;
            let last = if start == end {
                first.clone()
            } else {
                self.locate_split::<U>(end, true)?
            };
            let bytes = first.absolute_byte()..last.absolute_byte();
            let end_rank = if bytes.is_empty() {
                first.rank + 1
            } else if last.byte == 0 {
                last.rank
            } else {
                last.rank + 1
            };
            ranges.push(BatchEdit {
                bytes,
                chunks: first.rank..end_rank,
            });
        }
        if !ranges.is_sorted_by_key(|edit| (edit.bytes.start, edit.bytes.end)) {
            ranges.sort_unstable_by_key(|edit| (edit.bytes.start, edit.bytes.end));
        }
        let mut size = self.size_in::<ByteUnit>();
        let mut right = size;
        for edit in ranges.iter().rev() {
            if edit.bytes.end > right {
                return Err(EditError::OverlappingEdits);
            }
            right = edit.bytes.start;
            size = (size - (edit.bytes.end - edit.bytes.start))
                .checked_add(inserted)
                .ok_or(EditError::SizeOverflow)?;
        }
        Ok(ranges)
    }
}

impl SumTree<RopeChunk> {
    pub(in crate::rope) fn apply_batch(&mut self, edits: &[BatchEdit], text: &str) {
        for plan in self
            .plan_batch(edits, text, MAX_LEAF_WEIGHT)
            .into_iter()
            .rev()
        {
            self.replace(plan.leaves, plan.chunks);
        }
    }
}

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>> SumTree<L> {
    pub(in crate::rope) fn plan_batch(
        &self,
        edits: &[BatchEdit],
        text: &str,
        max_leaf_bytes: usize,
    ) -> Vec<BatchReplacement> {
        let mut groups: Vec<BatchGroup> = Vec::new();
        for edit in edits {
            if edit.bytes.is_empty() && text.is_empty() {
                continue;
            }
            let start = edit.chunks.start;
            let end = edit.chunks.end;
            if let Some(group) = groups.last_mut()
                && start < group.chunks.end
            {
                group.chunks.end = group.chunks.end.max(end);
                group.edits.push(edit.bytes.clone());
            } else {
                groups.push(BatchGroup {
                    chunks: start..end,
                    edits: vec![edit.bytes.clone()],
                });
            }
        }
        if groups.is_empty() {
            return Vec::new();
        }

        loop {
            let mut expanded = false;
            for group in &mut groups {
                let old_size = self.group_bytes(&group.chunks).len();
                let removed: usize = group.edits.iter().map(Range::len).sum();
                let new_size = old_size - removed + text.len() * group.edits.len();
                if new_size >= max_leaf_bytes / 4 {
                    continue;
                }
                if group.chunks.start > 0 {
                    let neighbor = self
                        .get(self.leaf_at(group.chunks.start - 1))
                        .as_ref()
                        .len();
                    if new_size + neighbor <= max_leaf_bytes {
                        group.chunks.start -= 1;
                        expanded = true;
                        continue;
                    }
                }
                if group.chunks.end < self.chunk_count() {
                    let neighbor = self.get(self.leaf_at(group.chunks.end)).as_ref().len();
                    if new_size + neighbor <= max_leaf_bytes {
                        group.chunks.end += 1;
                        expanded = true;
                    }
                }
            }

            if !expanded {
                break;
            }
            let mut merged: Vec<BatchGroup> = Vec::with_capacity(groups.len());
            for mut group in groups {
                if let Some(previous) = merged.last_mut()
                    && group.chunks.start < previous.chunks.end
                {
                    previous.chunks.end = previous.chunks.end.max(group.chunks.end);
                    previous.edits.append(&mut group.edits);
                } else {
                    merged.push(group);
                }
            }
            groups = merged;
        }

        let mut replacements = Vec::with_capacity(groups.len());
        for group in groups {
            let bytes = self.group_bytes(&group.chunks);
            let mut replacement = String::with_capacity(
                bytes.len() - group.edits.iter().map(Range::len).sum::<usize>()
                    + text.len() * group.edits.len(),
            );
            let mut edits = group.edits.iter().peekable();
            let mut base = bytes.start;
            let mut cursor = base;
            self.visit(group.chunks.clone(), |_, chunk| {
                let original = chunk.as_ref();
                let end = base + original.len() as u32;
                while edits.peek().is_some_and(|edit| edit.start <= end) {
                    let edit = edits.next().unwrap();
                    replacement.push_str(
                        &original[(cursor - base) as usize..(edit.start - base) as usize],
                    );
                    replacement.push_str(text);
                    cursor = edit.end;
                }
                if cursor < end {
                    replacement.push_str(&original[(cursor - base) as usize..]);
                    cursor = end;
                }
                base = end;
            });
            debug_assert!(edits.next().is_none());
            replacements.push(BatchReplacement {
                leaves: group.chunks,
                chunks: split_text(replacement, max_leaf_bytes),
                edits: group.edits,
            });
        }
        replacements
    }

    fn group_bytes(&self, chunks: &Range<usize>) -> Range<u32> {
        let start = self.prefix(self.leaf_at(chunks.start)).1.size();
        let end = if chunks.end == self.chunk_count() {
            self.summary().size()
        } else {
            self.prefix(self.leaf_at(chunks.end)).1.size()
        };
        start..end
    }
}

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>> SumTree<L> {
    pub(in crate::rope) fn prepare_edit<'a, U: TextUnit>(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &'a str,
    ) -> Result<Option<PreparedEdit<'a>>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        self.prepare_edit_with_limit(span, text, MAX_LEAF_WEIGHT)
    }

    pub(in crate::rope) fn prepare_edit_with_limit<'a, U: TextUnit>(
        &self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &'a str,
        max_leaf_bytes: usize,
    ) -> Result<Option<PreparedEdit<'a>>, EditError>
    where
        TextMetadata: SizeIn<U>,
    {
        let span = span.normalized();
        let (start, end) = (span.start.raw, span.end.raw);
        let first = self.locate_split::<U>(start, true)?;
        let last = if start == end {
            if text.is_empty() {
                return Ok(None);
            }
            first.clone()
        } else {
            self.locate_end::<U>(&first, start, end)?
        };

        let low = first.rank;
        let high = last.rank;
        let byte_start = first.absolute_byte();
        let byte_end = last.absolute_byte();
        let inserted = u32::try_from(text.len()).map_err(|_| EditError::SizeOverflow)?;
        (self.summary().size() - (byte_end - byte_start))
            .checked_add(inserted)
            .ok_or(EditError::SizeOverflow)?;

        let first_text = self.get(first.chunk).as_ref();
        if low == high {
            let new_size = first_text.len() - (last.byte - first.byte) as usize + text.len();
            if new_size <= max_leaf_bytes
                && (new_size >= max_leaf_bytes / 4 || self.chunk_count() == 1)
            {
                return Ok(Some(PreparedEdit {
                    bytes: byte_start..byte_end,
                    inserted,
                    action: TextEdit::InPlace(first.chunk, first.byte..last.byte, text),
                }));
            }
        }

        let prefix = &first_text[..first.byte as usize];
        let suffix = &self.get(last.chunk).as_ref()[last.byte as usize..];
        let (range, chunks) =
            self.prepare_chunks(low..high + 1, prefix, text, suffix, max_leaf_bytes);
        Ok(Some(PreparedEdit {
            bytes: byte_start..byte_end,
            inserted,
            action: TextEdit::ReplaceChunks(range, chunks),
        }))
    }
}

impl SumTree<RopeChunk> {
    pub(in crate::rope) fn apply_edit(&mut self, edit: PreparedEdit<'_>) {
        match edit.action {
            TextEdit::InPlace(chunk, range, text) => {
                self.replace_in_chunk(chunk, range, text);
            }
            TextEdit::ReplaceChunks(range, chunks) => self.replace(range, chunks),
        }
    }
}

impl<L: Segment<Summary = ChunkCounts> + AsRef<str>> SumTree<L> {
    /// Prepare the replacement text without changing either tree.
    fn prepare_chunks(
        &self,
        mut range: Range<usize>,
        prefix: &str,
        text: &str,
        suffix: &str,
        max_leaf_bytes: usize,
    ) -> (Range<usize>, Vec<RopeChunk>) {
        let size = prefix.len() + text.len() + suffix.len();
        let mut left = "";
        let mut right = "";
        if size < max_leaf_bytes / 4 {
            if let Some(rank) = range.start.checked_sub(1) {
                let neighbor = self.get(self.leaf_at(rank)).as_ref();
                if size + neighbor.len() <= max_leaf_bytes {
                    left = neighbor;
                    range.start = rank;
                }
            }
            if left.is_empty() && range.end < self.chunk_count() {
                let neighbor = self.get(self.leaf_at(range.end)).as_ref();
                if size + neighbor.len() <= max_leaf_bytes {
                    right = neighbor;
                    range.end += 1;
                }
            }
        }

        let mut replacement = String::with_capacity(left.len() + size + right.len());
        for part in [left, prefix, text, suffix, right] {
            replacement.push_str(part);
        }
        (range, split_text(replacement, max_leaf_bytes))
    }
}

pub(in crate::rope) struct PreparedEdit<'a> {
    pub(in crate::rope) bytes: Range<u32>,
    pub(in crate::rope) inserted: u32,
    pub(in crate::rope) action: TextEdit<'a>,
}

pub(in crate::rope) struct BatchEdit {
    pub(in crate::rope) bytes: Range<u32>,
    chunks: Range<usize>,
}

pub(in crate::rope) struct BatchReplacement {
    pub(in crate::rope) leaves: Range<usize>,
    pub(in crate::rope) chunks: Vec<RopeChunk>,
    pub(in crate::rope) edits: Vec<Range<u32>>,
}

struct BatchGroup {
    chunks: Range<usize>,
    edits: Vec<Range<u32>>,
}

pub(in crate::rope) enum TextEdit<'a> {
    InPlace(LeafIndex, Range<u32>, &'a str),
    ReplaceChunks(Range<usize>, Vec<RopeChunk>),
}

pub(in crate::rope) fn split_text(text: String, max_leaf_bytes: usize) -> Vec<RopeChunk> {
    if text.len() <= max_leaf_bytes {
        return vec![RopeChunk { text }];
    }
    let cuts = crate::sumtree::split_offsets(text.len() as u32, max_leaf_bytes as u32, |cut| {
        text.floor_char_boundary(cut as usize) as u32
    });
    split_at_bytes(&text, &cuts, |part| RopeChunk {
        text: part.to_owned(),
    })
}

impl SumTree<RopeChunk> {
    fn replace_in_chunk(&mut self, chunk: LeafIndex, range: Range<u32>, text: &str) {
        self.update_delta(chunk, |chunk| {
            ChunkCounts::replace_text(&mut chunk.text, range, text)
        });
    }
}
