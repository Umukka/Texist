//! Text edits and anchor migration through leaf changes.

use super::{Anchor, AnchorEntry, Leaf, LeafAnchors, LeafAplSumTreeRope, MAX_LEAF_BYTES};
use crate::{
    anchor::relocate::ChunkEdit,
    bst::SizeIn,
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, ReplaceTextError,
        TextSpanBatch, anchor::AnchorAffinity, unit::TextUnit,
    },
    rope::{
        batch_edit_error, replace_error,
        sumtree_storage::{
            ChunkCounts, RopeChunk,
            edit::{PreparedEdit, TextEdit},
        },
        text::TextMetadata,
    },
    sumtree::{DeltaSummary, Summary},
};
use std::{mem, ops::Range};
use unyk::collections::SlabPool;

impl LeafAplSumTreeRope {
    pub fn try_replace<U: TextUnit>(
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
    pub fn try_batch_replace<U: TextUnit>(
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
        for plan in self
            .tree
            .plan_batch(&edits, text, MAX_LEAF_BYTES)
            .into_iter()
            .rev()
        {
            let mut shift = 0;
            let positions: Vec<_> = plan
                .edits
                .into_iter()
                .map(|span| {
                    shift += inserted - i64::from(span.end - span.start);
                    (span, shift)
                })
                .collect();
            let relocate = |byte, affinity| relocate_batch(&positions, byte, affinity);
            let mut removed = Vec::new();
            if plan.leaves.len() == 1 && plan.chunks.len() == 1 {
                let index = self.tree.leaf_at(plan.leaves.start);
                let base = self.tree.prefix(index).1.size();
                let old = *self.tree.leaf_summary(index);
                let RopeChunk { text } = plan.chunks.into_iter().next().unwrap();
                let new = ChunkCounts::from_text(&text);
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
            TextEdit::InPlace(index, range, text) => {
                self.tree.update_delta(index, |leaf| {
                    let relocation = ChunkEdit::within(range.clone(), edit.inserted);
                    self.slots[leaf.slot].relocate(
                        &mut self.anchors,
                        |position, affinity| relocation.relocate(position, affinity),
                        &mut removed,
                    );
                    ChunkCounts::replace_text(&mut leaf.text, range, text)
                });
            }
            TextEdit::ReplaceChunks(range, chunks) => {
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
        chunks: Vec<RopeChunk>,
        relocate: impl Fn(u32, AnchorAffinity) -> Option<u32>,
        removed: &mut Vec<Anchor>,
    ) {
        let base = self.tree.prefix(self.tree.leaf_at(range.start)).1.size();
        let mut end = base;
        let ends: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                end += chunk.text.len() as u32;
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
            .map(|(rank, RopeChunk { text })| {
                let slot = if rank == 0 {
                    first_slot
                } else {
                    self.slots.acquire(LeafAnchors::default())
                };
                Leaf { text, slot }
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

impl<U: TextUnit> EditText<U> for LeafAplSumTreeRope
where
    TextMetadata: SizeIn<U>,
{
    fn try_replace(
        &mut self,
        span: BoundsSpan<AbsolutePosition<U>>,
        text: &str,
    ) -> Result<(), ReplaceTextError> {
        self.try_replace(span, text)
    }

    fn try_batch_replace(
        &mut self,
        spans: &impl TextSpanBatch<Member = BoundsSpan<AbsolutePosition<U>>>,
        text: &str,
    ) -> Result<(), BatchTextEditError> {
        self.try_batch_replace(spans, text)
    }
}
