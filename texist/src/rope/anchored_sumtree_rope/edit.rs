//! Text edits and anchor migration through leaf changes.

use super::{Anchor, AnchorEntry, AnchoredSumTreeRope, Leaf, LeafAnchors, MAX_LEAF_BYTES};
use crate::{
    anchor::relocate::ChunkEdit,
    bst::SizeIn,
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, ReadTextSpan, ReplaceTextError,
        TextEdit as ModelTextEdit, TextEditBatch, TextPosition, TextPositionBatch, TextSpanBatch,
        anchor::{AnchorAffinity, PositionResolution},
        unit::TextUnit,
    },
    rope::{
        batch_edit_error, replace_error,
        sumtree_storage::{
            ChunkCounts, RopeRows,
            edit::{PreparedEdit, TextEdit as PreparedTextEdit, replace_with_summary},
        },
        text::TextMetadata,
    },
    sumtree::{DeltaSummary, Summary},
};
use std::{mem, ops::Range};
use unyk::collections::SlabPool;

impl<R: RopeRows> AnchoredSumTreeRope<R> {
    pub(crate) fn try_replace<U: TextUnit>(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &str,
    ) -> Result<(), ReplaceTextError>
    where
        TextMetadata: SizeIn<U>,
    {
        if let Some(edit) = self
            .tree
            .prepare_edit_with_limit(span, text, MAX_LEAF_BYTES)
            .map_err(replace_error)?
        {
            self.apply_prepared(edit);
        }
        Ok(())
    }

    /// Validate all edits in snapshot coordinates before applying them right to left.
    pub(crate) fn try_batch_replace<U: TextUnit>(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) -> Result<(), BatchTextEditError>
    where
        TextMetadata: SizeIn<U>,
    {
        if spans.len() == 1 {
            return self
                .try_replace(spans.get(0), text)
                .map_err(BatchTextEditError::Edit);
        }
        let edits = self
            .tree
            .prepare_batch(spans, text)
            .map_err(batch_edit_error)?;
        let inserted = text.len() as i64;
        let inserted_summary = ChunkCounts::<R>::from_text(text);
        // Groups are planned against the snapshot. Right-to-left commit keeps
        // earlier leaf ranks and byte coordinates valid.
        for group in self
            .tree
            .batch_groups(&edits, text, MAX_LEAF_BYTES)
            .into_iter()
            .rev()
        {
            let mut shift = 0;
            let positions: Vec<_> = group
                .edits
                .iter()
                .cloned()
                .map(|span| {
                    shift += inserted - i64::from(span.end - span.start);
                    (span, shift)
                })
                .collect();
            let relocate = |byte, affinity| relocate_batch(&positions, byte, affinity);
            let mut removed = Vec::new();
            if group.chunks.len() == 1 {
                let index = self.tree.leaf_at(group.chunks.start);
                let base = self.tree.prefix(index).1.size();
                let old_size = self.tree.get(index).text.len();
                let new_size = (old_size as i64 + shift) as usize;
                if new_size <= MAX_LEAF_BYTES {
                    self.tree.update_delta(index, |leaf| {
                        self.slots[leaf.slot].relocate(
                            &mut self.anchors,
                            |position, affinity| {
                                relocate(base + position, affinity).map(|byte| byte - base)
                            },
                            &mut removed,
                        );
                        let mut ranges = group.edits.iter().rev();
                        let first = ranges.next().expect("nonempty batch group");
                        let mut delta = replace_with_summary(
                            &mut leaf.text,
                            first.start - base..first.end - base,
                            text,
                            &inserted_summary,
                        );
                        for range in ranges {
                            delta += replace_with_summary(
                                &mut leaf.text,
                                range.start - base..range.end - base,
                                text,
                                &inserted_summary,
                            );
                        }
                        delta
                    });
                    self.release_removed(removed);
                    continue;
                }
            }
            let plan = self.tree.reconstruct_group(group, text, MAX_LEAF_BYTES);
            if plan.leaves.len() == 1 && plan.chunks.len() == 1 {
                let index = self.tree.leaf_at(plan.leaves.start);
                let base = self.tree.prefix(index).1.size();
                let old = *self.tree.leaf_summary(index);
                let text = plan.chunks.into_iter().next().unwrap();
                let new = ChunkCounts::<R>::from_text(&text);
                self.tree.update_delta(index, |leaf| {
                    self.slots[leaf.slot].relocate(
                        &mut self.anchors,
                        |position, affinity| {
                            relocate(base + position, affinity).map(|byte| byte - base)
                        },
                        &mut removed,
                    );
                    leaf.text = text;
                    new.delta(&old)
                });
            } else {
                self.replace_leaves(plan.leaves, plan.chunks, relocate, &mut removed);
            }
            self.release_removed(removed);
        }
        Ok(())
    }

    fn apply_prepared(&mut self, edit: PreparedEdit<'_>) {
        let mut removed = Vec::new();
        match edit.action {
            PreparedTextEdit::InPlace(index, range, text) => {
                self.tree.update_delta(index, |leaf| {
                    let relocation = ChunkEdit::within(range.clone(), edit.inserted);
                    self.slots[leaf.slot].relocate(
                        &mut self.anchors,
                        |position, affinity| relocation.relocate(position, affinity),
                        &mut removed,
                    );
                    ChunkCounts::<R>::replace_text(&mut leaf.text, range, text)
                });
            }
            PreparedTextEdit::ReplaceChunks(range, chunks) => {
                let relocation = ChunkEdit::within(edit.bytes, edit.inserted);
                self.replace_leaves(
                    range,
                    chunks,
                    |byte, affinity| relocation.relocate(byte, affinity),
                    &mut removed,
                );
            }
        }
        self.release_removed(removed);
    }

    fn replace_leaves(
        &mut self,
        range: Range<usize>,
        chunks: Vec<String>,
        relocate: impl Fn(u32, AnchorAffinity) -> Option<u32>,
        removed: &mut Vec<Anchor>,
    ) {
        let base = self.tree.prefix(self.tree.leaf_at(range.start)).1.size();
        let mut end = base;
        let ends: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                end += chunk.len() as u32;
                end
            })
            .collect();
        let destination = |byte, affinity| {
            let before = |end| end < byte || (end == byte && affinity == AnchorAffinity::After);
            let rank = match ends.as_slice() {
                [_] => 0,
                [middle, _] => usize::from(before(*middle)),
                _ => ends.partition_point(|&end| before(end)).min(ends.len() - 1),
            };
            let start = if rank == 0 { base } else { ends[rank - 1] };
            (rank, byte - start)
        };

        let mut old_leaves = Vec::with_capacity(range.len());
        self.tree.visit(range.clone(), |_, leaf| {
            old_leaves.push((leaf.slot, leaf.text.len() as u32));
        });
        let first_slot = old_leaves[0].0;
        let replacement: Vec<_> = chunks
            .into_iter()
            .enumerate()
            .map(|(rank, text)| {
                let slot = if rank == 0 {
                    first_slot
                } else {
                    self.slots.acquire(LeafAnchors::default())
                };
                Leaf {
                    text,
                    slot,
                    rows: std::marker::PhantomData,
                }
            })
            .collect();

        let mut old_base = base;
        for &(source, size) in &old_leaves {
            let mut entries = mem::take(&mut self.slots[source].entries);
            let mut kept = 0;
            for dense in 0..entries.len() {
                let mut entry = entries[dense];
                let Some(byte) = relocate(old_base + entry.position, entry.affinity) else {
                    removed.push(entry.anchor);
                    continue;
                };
                let (rank, position) = destination(byte, entry.affinity);
                entry.position = position;
                let slot = replacement[rank].slot;
                let new_dense = if source == first_slot && slot == first_slot {
                    // Compact this buffer in place and keep its allocation.
                    entries[kept] = entry;
                    kept += 1;
                    kept - 1
                } else {
                    // The slot belongs to a replacement leaf and stays live
                    // until the tree replacement has finished.
                    let target = &mut unsafe { self.slots.get_unchecked_mut(slot) }.entries;
                    let dense = target.len();
                    target.push(entry);
                    dense
                };
                if source != slot || dense != new_dense {
                    // A dense entry owns this live handle. Removed entries
                    // are released only after the replacement is installed.
                    let location = unsafe { self.anchors.get_unchecked_mut(entry.anchor.0.get()) };
                    location.slot = slot;
                    location.dense = new_dense;
                }
            }
            if source == first_slot {
                entries.truncate(kept);
                self.slots[source].entries = entries;
            }
            old_base += size;
        }

        // Promotion can report an old slot before replacing it. Retire
        // storage only once every leaf has reached its final position.
        self.tree
            .replace_tracking(range, replacement, |index, leaf| {
                self.slots[leaf.slot].index = Some(index);
            });
        for (slot, _) in old_leaves.into_iter().skip(1) {
            self.slots.take_strict(slot);
        }
    }

    fn release_removed(&mut self, removed: Vec<Anchor>) {
        // Remove all selected entries first. A pair's other endpoint may
        // already have been removed by this edit or moved to a new leaf.
        let mut removed_pairs = Vec::new();
        for anchor in removed {
            if let Some(pair) = self.anchors.take_strict(anchor.0.get()).pair {
                removed_pairs.push(pair);
            }
        }
        for pair in removed_pairs {
            if let Some(span) = self.pairs.take(pair.0.get()) {
                self.remove_anchor(span.start);
                self.remove_anchor(span.end);
            }
        }
    }
}

impl LeafAnchors {
    fn relocate(
        &mut self,
        anchors: &mut SlabPool<AnchorEntry>,
        mut relocate: impl FnMut(u32, AnchorAffinity) -> Option<u32>,
        removed: &mut Vec<Anchor>,
    ) {
        let mut dense = 0;
        while let Some(entry) = self.entries.get_mut(dense) {
            if let Some(position) = relocate(entry.position, entry.affinity) {
                entry.position = position;
                dense += 1;
            } else {
                removed.push(self.swap_remove(dense, anchors).anchor);
            }
        }
    }
}

fn relocate_batch(edits: &[(Range<u32>, i64)], byte: u32, affinity: AnchorAffinity) -> Option<u32> {
    let after = affinity == AnchorAffinity::After;
    let count =
        edits.partition_point(|(span, _)| span.start < byte || (span.start == byte && after));
    match count.checked_sub(1).map(|index| &edits[index]) {
        Some((span, _)) if byte < span.end || (byte == span.end && !after) => None,
        Some((_, shift)) => Some((i64::from(byte) + shift) as u32),
        None => Some(byte),
    }
}

impl<R: RopeRows, U: TextUnit> EditText<U> for AnchoredSumTreeRope<R>
where
    TextMetadata: SizeIn<U>,
{
    fn try_apply_edit<P: TextPosition>(
        &mut self,
        edit: ModelTextEdit<'_, P, U>,
    ) -> Result<Box<str>, ReplaceTextError>
    where
        Self:
            PositionResolution<P, U> + crate::model::ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        let position = self
            .try_resolve_position(edit.base)
            .map_err(ReplaceTextError::from)?;
        let end = position
            .checked_shift(edit.offset)
            .ok_or(ReplaceTextError::OutOfBounds)?;
        let bounds = BoundsSpan::new(position, end);
        let deleted = self
            .try_read_span(bounds.clone())
            .map_err(ReplaceTextError::from)?;
        self.try_replace(bounds, edit.content)?;
        Ok(deleted.into_boxed_str())
    }

    fn try_apply_batch<B: TextPositionBatch>(
        &mut self,
        edit: TextEditBatch<'_, B, U>,
    ) -> Result<Vec<Box<str>>, BatchTextEditError>
    where
        Self: PositionResolution<B::Member, U>
            + crate::model::ReadTextSpan<BoundsSpan<AbsolutePosition<U>>>,
    {
        let count = edit.positions.len();
        let mut spans = Vec::with_capacity(count as usize);
        for index in 0..count {
            let position = self
                .try_resolve_position(edit.positions.get(index))
                .map_err(|error| BatchTextEditError::Edit(error.into()))?;
            let end = position
                .checked_shift(edit.offset)
                .ok_or(BatchTextEditError::Edit(ReplaceTextError::OutOfBounds))?;
            spans.push((BoundsSpan::new(position, end).normalized(), index as usize));
        }
        spans.sort_by_key(|(span, _)| (span.start.raw, span.end.raw));
        let mut deleted: Vec<Option<Box<str>>> = (0..count).map(|_| None).collect();
        for (span, index) in &spans {
            deleted[*index] = Some(
                self.try_read_span(span.clone())
                    .map_err(|error| BatchTextEditError::Edit(error.into()))?
                    .into_boxed_str(),
            );
        }
        let replacement_spans = spans.into_iter().map(|(span, _)| span).collect::<Vec<_>>();
        self.try_batch_replace(
            &crate::model::SpanSliceBatch::new(&replacement_spans),
            edit.content,
        )?;
        Ok(deleted.into_iter().map(Option::unwrap).collect())
    }
}
