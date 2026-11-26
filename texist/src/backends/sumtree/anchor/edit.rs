//! Text edits and anchor migration through leaf changes.

use super::{
    Anchor, AnchorEntry, AnchoredAdaptiveSumTree, AnchoredAdaptiveSumTreeRope, Leaf, LeafAnchors,
    MAX_LEAF_BYTES, SumTreeAnchorSegment,
};
#[cfg(test)]
use crate::model::TextSpanBatch;
use crate::{
    backends::{BackendEditError as EditError, relocate::ChunkEdit},
    backends::{
        SumTreeSegment, batch_edit_error, replace_error,
        sumtree::storage::edit::{
            BatchEdit, PreparedEdit, TextEdit as PreparedTextEdit, replace_with_summary,
        },
        text::{ChunkCounts, RopeRows, TextMetadata},
    },
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, EditText, ReplaceTextError,
        TextEdit as ModelTextEdit, TextEditBatch, TextPosition, TextPositionBatch, TextSize,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, PositionResolution},
        unit::{ByteUnit, TextUnit},
    },
    sumtree::{DeltaSummary, Segment, SizeIn, Summary},
};
use std::{mem, ops::Range};
use unyk::collections::{SlabPool, SmallVec};

impl<R: RopeRows> AnchoredAdaptiveSumTreeRope<R> {
    #[cfg(test)]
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
    #[cfg(test)]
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
        let (edits, _) = self
            .tree
            .prepare_batch_returning_removed(spans, text)
            .map_err(batch_edit_error)?;
        self.apply_batch(&edits, text);
        Ok(())
    }

    fn apply_batch(&mut self, edits: &[BatchEdit], text: &str) {
        let inserted = text.len() as i64;
        let inserted_summary = ChunkCounts::<R>::from_text(text);
        // Groups are planned against the snapshot. Right-to-left commit keeps
        // earlier leaf ranks and byte coordinates valid.
        for group in self
            .tree
            .batch_groups(edits, text, MAX_LEAF_BYTES)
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
            let relocate =
                |byte, affinity, behaviour| relocate_batch(&positions, byte, affinity, behaviour);
            let mut removed = Vec::new();
            if group.chunks.len() == 1 {
                let index = self.tree.leaf_at(group.chunks.start);
                let base = self.tree.prefix(index).1.size();
                let old_size = self.tree.get(index).as_ref().len();
                let new_size = (old_size as i64 + shift) as usize;
                if new_size <= MAX_LEAF_BYTES {
                    self.tree.update_delta(index, |leaf| {
                        self.slots[leaf.slot].relocate(
                            &mut self.anchors,
                            |position, affinity, behaviour| {
                                relocate(base + position, affinity, behaviour)
                                    .map(|byte| byte - base)
                            },
                            &mut removed,
                        );
                        let mut ranges = group.edits.iter().rev();
                        let first = ranges.next().expect("nonempty batch group");
                        let mut delta = replace_with_summary(
                            leaf.segment.as_mut(),
                            first.start - base..first.end - base,
                            text,
                            &inserted_summary,
                        );
                        for range in ranges {
                            delta += replace_with_summary(
                                leaf.segment.as_mut(),
                                range.start - base..range.end - base,
                                text,
                                &inserted_summary,
                            );
                        }
                        delta
                    });
                    self.repair_collapse_edges(group.chunks);
                    self.release_removed(removed);
                    continue;
                }
            }
            let plan = self.tree.reconstruct_group(group, text, MAX_LEAF_BYTES);
            if plan.leaves.len() == 1 && plan.chunks.len() == 1 {
                let index = self.tree.leaf_at(plan.leaves.start);
                let base = plan.base;
                let old = *self.tree.leaf_summary(index);
                let text = plan.chunks.into_iter().next().unwrap();
                let new = ChunkCounts::<R>::from_text(&text);
                self.tree.update_delta(index, |leaf| {
                    self.slots[leaf.slot].relocate(
                        &mut self.anchors,
                        |position, affinity, behaviour| {
                            relocate(base + position, affinity, behaviour).map(|byte| byte - base)
                        },
                        &mut removed,
                    );
                    leaf.segment = SumTreeSegment::from(text);
                    new.delta(&old)
                });
                self.repair_collapse_edges(plan.leaves);
            } else {
                self.replace_leaves(
                    plan.leaves,
                    plan.base,
                    plan.chunks.into_iter().map(SumTreeSegment::from).collect(),
                    |segment| segment.as_ref().len() as u32,
                    relocate,
                    &mut removed,
                );
            }
            self.release_removed(removed);
        }
    }

    fn apply_prepared(&mut self, edit: PreparedEdit<'_>) {
        let mut removed = Vec::new();
        match edit.action {
            PreparedTextEdit::InPlace(index, range, text) => {
                self.tree.update_delta(index, |leaf| {
                    let relocation = ChunkEdit::within(range.clone(), edit.inserted);
                    self.slots[leaf.slot].relocate(
                        &mut self.anchors,
                        |position, affinity, behaviour| {
                            relocation.relocate(position, affinity, behaviour)
                        },
                        &mut removed,
                    );
                    ChunkCounts::<R>::replace_text(leaf.segment.as_mut(), range, text)
                });
                if self.has_collapsing_anchors {
                    let rank = self.tree.prefix(index).0;
                    self.repair_collapse_edges(rank..rank + 1);
                }
            }
            PreparedTextEdit::ReplaceChunks(range, chunks, base) => {
                let relocation = ChunkEdit::within(edit.bytes, edit.inserted);
                self.replace_leaves(
                    range,
                    base,
                    chunks.into_iter().map(SumTreeSegment::from).collect(),
                    |segment| segment.as_ref().len() as u32,
                    |byte, affinity, behaviour| relocation.relocate(byte, affinity, behaviour),
                    &mut removed,
                );
            }
        }
        self.release_removed(removed);
    }
}

impl<S: Segment> AnchoredAdaptiveSumTree<S> {
    /// Replace a byte range using a caller-supplied segment edit.
    ///
    /// The callback sees the affected segments and a byte range relative to
    /// their combined start. Its result must preserve the unselected prefix
    /// and suffix and contain exactly the requested number of inserted bytes.
    /// Output segments must be nonempty, except for the single empty segment
    /// representing an empty document. A callback violating the size or
    /// segment layout contract causes a panic before the tree is changed.
    pub fn try_replace_with(
        &mut self,
        bounds: BoundsSpan<AbsolutePosition<ByteUnit>>,
        inserted: TextSize<ByteUnit>,
        edit: impl FnOnce(&[&S], Range<u32>) -> Vec<S>,
    ) -> Result<(), EditError>
    where
        S: SumTreeAnchorSegment<ByteUnit>,
    {
        let bounds = bounds.normalized();
        let bytes = bounds.start.raw..bounds.end.raw;
        let total = self.summary().size();
        if bytes.end > total {
            return Err(EditError::OutOfBounds);
        }
        (total - (bytes.end - bytes.start))
            .checked_add(inserted.raw)
            .ok_or(EditError::SizeOverflow)?;
        let (first, base, rank, _) =
            self.tree
                .locate_with_prefix_in_bounds(bytes.start, false, Summary::size);
        let (last, last_base, last_rank, _) =
            self.tree
                .locate_with_prefix_in_bounds(bytes.end, true, Summary::size);
        for (leaf, local) in [(first, bytes.start - base), (last, bytes.end - last_base)] {
            if self.tree.get(leaf).segment.byte_at(local) != Some(local) {
                return Err(EditError::InvalidSplit);
            }
        }
        if bytes.is_empty() && inserted.raw == 0 {
            return Ok(());
        }
        let ranks = rank..last_rank + 1;
        let old_end = last_base + self.tree.leaf_summary(last).size();
        let new_size = (bytes.start - base) + (old_end - bytes.end) + inserted.raw;
        let replacement = {
            let mut old = SmallVec::<&S, 1>::new();
            self.tree
                .visit(ranks.clone(), |_, leaf| old.push(&leaf.segment));
            edit(&old, bytes.start - base..bytes.end - base)
        };
        assert_eq!(
            Self::valid_segments(&replacement),
            Some(new_size),
            "invalid replacement segments"
        );
        let mut removed = Vec::new();
        if ranks.len() == 1 && replacement.len() == 1 {
            let relocation = ChunkEdit::within(bytes.start - base..bytes.end - base, inserted.raw);
            let segment = replacement.into_iter().next().unwrap();
            self.tree.update(first, |leaf| {
                self.slots[leaf.slot].relocate(
                    &mut self.anchors,
                    |position, affinity, behaviour| {
                        relocation.relocate(position, affinity, behaviour)
                    },
                    &mut removed,
                );
                leaf.segment = segment;
            });
            self.repair_collapse_edges(ranks);
        } else {
            let relocation = ChunkEdit::within(bytes, inserted.raw);
            self.replace_leaves(
                ranks,
                base,
                replacement,
                |segment| segment.summary().size(),
                |position, affinity, behaviour| relocation.relocate(position, affinity, behaviour),
                &mut removed,
            );
        }
        self.release_removed(removed);
        Ok(())
    }

    fn replace_leaves(
        &mut self,
        range: Range<usize>,
        base: u32,
        chunks: Vec<S>,
        byte_size: impl Fn(&S) -> u32,
        relocate: impl Fn(u32, AnchorAffinity, AnchorDeleteBehaviour) -> Option<u32>,
        removed: &mut Vec<Anchor>,
    ) {
        let mut end = base;
        let ends: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                end += byte_size(chunk);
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
        self.tree.visit(range.clone(), |index, leaf| {
            old_leaves.push((leaf.slot, self.tree.leaf_summary(index).size()));
        });
        let first_slot = old_leaves[0].0;
        let replacement: Vec<_> = chunks
            .into_iter()
            .enumerate()
            .map(|(rank, segment)| {
                let slot = if rank == 0 {
                    first_slot
                } else {
                    self.slots.acquire(LeafAnchors::default())
                };
                Leaf { segment, slot }
            })
            .collect();

        let mut old_base = base;
        for &(source, size) in &old_leaves {
            let mut entries = mem::take(&mut self.slots[source].entries);
            let mut kept = 0;
            for dense in 0..entries.len() {
                let mut entry = entries[dense];
                let Some(byte) = relocate(
                    old_base + entry.position,
                    entry.affinity,
                    entry.delete_behaviour,
                ) else {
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
        let new_range = range.start..range.start + replacement.len();
        self.tree
            .replace_tracking(range, replacement, |index, leaf| {
                self.slots[leaf.slot].index = Some(index);
            });
        for (slot, _) in old_leaves.into_iter().skip(1) {
            self.slots.take_strict(slot);
        }
        self.repair_collapse_edges(new_range);
    }

    // Anchor affinity at a leaf seam determines which leaf receives future
    // edits that touch it. A collapse can land on the outer edge of the
    // edited leaves, where ordinary redistribution cannot reach the neighbour.
    fn repair_collapse_edges(&mut self, ranks: Range<usize>) {
        if !self.has_collapsing_anchors {
            return;
        }
        if ranks.start > 0 {
            let first = self.tree.leaf_at(ranks.start);
            let previous = self.tree.leaf_at(ranks.start - 1);
            self.move_collapsed_seam_anchors(
                first,
                0,
                previous,
                self.tree.leaf_summary(previous).size(),
                AnchorAffinity::Before,
            );
        }
        if ranks.end < self.tree.leaf_count() {
            let last = self.tree.leaf_at(ranks.end - 1);
            let next = self.tree.leaf_at(ranks.end);
            self.move_collapsed_seam_anchors(
                last,
                self.tree.leaf_summary(last).size(),
                next,
                0,
                AnchorAffinity::After,
            );
        }
    }

    fn move_collapsed_seam_anchors(
        &mut self,
        source: crate::sumtree::LeafIndex,
        old_position: u32,
        target: crate::sumtree::LeafIndex,
        new_position: u32,
        affinity: AnchorAffinity,
    ) {
        let source = self.tree.get(source).slot;
        let target = self.tree.get(target).slot;
        let mut dense = 0;
        while let Some(entry) = self.slots[source].entries.get(dense) {
            if entry.position == old_position
                && entry.affinity == affinity
                && entry.delete_behaviour == AnchorDeleteBehaviour::Collapse
            {
                let mut moved = self.slots[source].swap_remove(dense, &mut self.anchors);
                moved.position = new_position;
                let location = &mut self.anchors[moved.anchor.0.get()];
                location.slot = target;
                location.dense = self.slots[target].entries.len();
                self.slots[target].entries.push(moved);
            } else {
                dense += 1;
            }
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
        mut relocate: impl FnMut(u32, AnchorAffinity, AnchorDeleteBehaviour) -> Option<u32>,
        removed: &mut Vec<Anchor>,
    ) {
        let mut dense = 0;
        while let Some(entry) = self.entries.get_mut(dense) {
            if let Some(position) = relocate(entry.position, entry.affinity, entry.delete_behaviour)
            {
                entry.position = position;
                dense += 1;
            } else {
                removed.push(self.swap_remove(dense, anchors).anchor);
            }
        }
    }
}

fn relocate_batch(
    edits: &[(Range<u32>, i64)],
    byte: u32,
    affinity: AnchorAffinity,
    behaviour: AnchorDeleteBehaviour,
) -> Option<u32> {
    let after = affinity == AnchorAffinity::After;
    let count =
        edits.partition_point(|(span, _)| span.start < byte || (span.start == byte && after));
    match count.checked_sub(1).map(|index| &edits[index]) {
        Some((span, shift)) if byte < span.end || (byte == span.end && !after) => match behaviour {
            AnchorDeleteBehaviour::Destroy => None,
            AnchorDeleteBehaviour::Collapse => {
                let mut seam = i64::from(span.end) + shift;
                if !after {
                    // Right-to-left edits can cover the collapsed Before anchor
                    // again at the end of an adjacent deletion.
                    let mut first = count - 1;
                    while first != 0 {
                        let previous = &edits[first - 1].0;
                        if previous.is_empty() || previous.end != edits[first].0.start {
                            break;
                        }
                        first -= 1;
                    }
                    let previous = first.checked_sub(1).map_or(0, |i| edits[i].1);
                    seam = i64::from(edits[first].0.start) + previous;
                }
                Some(seam as u32)
            }
        },
        Some((_, shift)) => Some((i64::from(byte) + shift) as u32),
        None => Some(byte),
    }
}

impl<R: RopeRows, U: TextUnit> EditText<U> for AnchoredAdaptiveSumTreeRope<R>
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
        let (prepared, removed) = self
            .tree
            .prepare_edit_returning_removed(bounds, edit.content, MAX_LEAF_BYTES)
            .map_err(replace_error)?;
        if let Some(prepared) = prepared {
            self.apply_prepared(prepared);
        }
        Ok(removed)
    }

    fn try_apply_transaction(
        &mut self,
        transaction: &crate::model::TextTransaction<U>,
    ) -> Result<Vec<Box<str>>, ReplaceTextError> {
        crate::model::apply_text_transaction(
            self,
            transaction,
            self.tree.size_in::<ByteUnit>(),
            |rope, position| {
                rope.tree
                    .transaction_byte_at(position)
                    .map_err(replace_error)
            },
            |rope, bounds, content| {
                let (prepared, removed) = rope
                    .tree
                    .prepare_edit_returning_removed::<ByteUnit>(bounds, content, MAX_LEAF_BYTES)
                    .map_err(replace_error)?;
                if let Some(prepared) = prepared {
                    rope.apply_prepared(prepared);
                }
                Ok(removed)
            },
        )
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
            spans.push(BoundsSpan::new(position, end));
        }
        if let [span] = spans.as_slice() {
            let (prepared, removed) = self
                .tree
                .prepare_edit_returning_removed(span.clone(), edit.content, MAX_LEAF_BYTES)
                .map_err(batch_edit_error)?;
            if let Some(prepared) = prepared {
                self.apply_prepared(prepared);
            }
            return Ok(vec![removed]);
        }
        let (edits, removed) = self
            .tree
            .prepare_batch_returning_removed(
                &crate::model::SpanSliceBatch::new(&spans),
                edit.content,
            )
            .map_err(batch_edit_error)?;
        self.apply_batch(&edits, edit.content);
        Ok(removed)
    }
}
