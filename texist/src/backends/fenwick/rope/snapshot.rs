//! Opt-in, text-only snapshots of a standalone Fixed SumTree rope.

use std::{
    io::{self, Read},
    ops::RangeInclusive,
    sync::Arc,
};

use super::{FixedSumTreeRope2D, SlotStorage, TextMetadata};
use crate::backends::snapshot::{TextSnapshot, text::SnapshotSlot};

pub use crate::backends::snapshot::TextSnapshot as FixedSumTreeSnapshot2D;
use crate::{
    model::{
        AbsolutePosition, BatchTextEditError, EditText, LoadFromReader, PositionError,
        PositionResolution, PositionSliceBatch, ReadTextSpan, ReplaceTextError, TextEdit,
        TextEditBatch, TextOffset, TextPosition, TextPositionBatch, TextTransaction,
        unit::TextUnit,
    },
    sumtree::SizeIn,
};

/// A standalone Fixed SumTree rope with opt-in copy-on-write text snapshots.
///
/// The live rope maintains its normal index. A second, read-only representation
/// shares fixed slots with snapshots. Edits copy affected slot text and
/// rebuild the paths to those slots, sharing the rest of the tree.
pub struct SnapshotFixedSumTreeRope2D {
    rope: FixedSumTreeRope2D,
    snapshot: FixedSumTreeSnapshot2D,
}

impl SnapshotFixedSumTreeRope2D {
    /// Create a snapshot-capable rope from UTF-8 text.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self::from_rope(FixedSumTreeRope2D::from_text(text))
    }

    /// Take ownership of an existing standalone rope and capture its text slots.
    pub fn from_rope(rope: FixedSumTreeRope2D) -> Self {
        let snapshot = Self::capture_text(&rope);
        Self { rope, snapshot }
    }

    /// Capture the current text and coordinate state in constant time.
    pub fn snapshot(&self) -> FixedSumTreeSnapshot2D {
        self.snapshot.clone()
    }

    /// Borrow the live rope for indexed reads and queries.
    pub fn as_rope(&self) -> &FixedSumTreeRope2D {
        &self.rope
    }

    /// Recover the live rope. Existing snapshots can still be read.
    pub fn into_rope(self) -> FixedSumTreeRope2D {
        self.rope
    }

    fn capture_slot(rope: &FixedSumTreeRope2D, index: usize) -> Arc<SnapshotSlot> {
        let parts = rope.chunk(index).expect("live fixed slot");
        let mut text = String::with_capacity(rope.slot_size(index) as usize);
        for part in parts {
            text.push_str(part.as_ref());
        }
        SnapshotSlot::new(text, rope.chunks.summary(index))
    }

    fn capture_text(rope: &FixedSumTreeRope2D) -> TextSnapshot {
        TextSnapshot::from_slots(
            (1..=rope.chunk_count()).map(|index| Self::capture_slot(rope, index)),
        )
    }

    fn affected_slots<U: TextUnit>(
        &self,
        position: AbsolutePosition<U>,
        offset: TextOffset<U>,
        content: &str,
    ) -> Result<Option<RangeInclusive<usize>>, ReplaceTextError>
    where
        TextMetadata: SizeIn<U>,
    {
        let (range, first) = self.rope.selection_bytes(position, offset)?;
        if range.is_empty() && content.is_empty() {
            return Ok(None);
        }
        // The replacement length affects the slot contents, but only the
        // source range and first location determine which slots are touched.
        let plan = self.rope.edit_plan(range, 0, first);
        Ok(Some(plan.first..=plan.last))
    }

    fn refresh_slots(&mut self, mut dirty: Vec<RangeInclusive<usize>>) {
        if dirty.is_empty() {
            return;
        }
        dirty.sort_unstable_by_key(|range| *range.start());
        let mut next = 1;
        for range in dirty {
            let last = *range.end();
            for index in (*range.start()).max(next)..=last {
                self.snapshot
                    .replace_slot(index - 1, Self::capture_slot(&self.rope, index));
            }
            next = next.max(last + 1);
        }
    }

    fn finish_edit<T, E>(
        &mut self,
        result: Result<T, E>,
        dirty: Vec<RangeInclusive<usize>>,
        is_storage_limit: impl FnOnce(&E) -> bool,
    ) -> Result<T, E> {
        match &result {
            Ok(_) => self.refresh_slots(dirty),
            Err(error) if is_storage_limit(error) => {
                self.snapshot = Self::capture_text(&self.rope);
            }
            Err(_) => {}
        }
        result
    }
}

impl crate::backends::query::QueryChunks for SnapshotFixedSumTreeRope2D {
    fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
        crate::backends::query::QueryChunks::raw_query_chunks(&self.rope, start)
    }
}

impl LoadFromReader for SnapshotFixedSumTreeRope2D {
    fn try_from_reader(reader: impl Read) -> io::Result<Self> {
        FixedSumTreeRope2D::try_from_reader(reader).map(Self::from_rope)
    }
}

impl<P: TextPosition, U: TextUnit> PositionResolution<P, U> for SnapshotFixedSumTreeRope2D
where
    FixedSumTreeRope2D: PositionResolution<P, U>,
{
    fn try_resolve_position(&self, pos: P) -> Result<AbsolutePosition<U>, PositionError> {
        self.rope.try_resolve_position(pos)
    }
}

impl<U: TextUnit> crate::model::TextLength<U> for SnapshotFixedSumTreeRope2D
where
    FixedSumTreeRope2D: crate::model::TextLength<U>,
{
    fn size_in(&self) -> crate::model::TextSize<U> {
        self.rope.size_in()
    }
}

impl<P: TextPosition, U: TextUnit> crate::model::ReadTextPosition<P, U> for SnapshotFixedSumTreeRope2D
where
    FixedSumTreeRope2D: crate::model::ReadTextPosition<P, U>,
{
    fn try_read_position(&self, pos: P) -> Result<U, PositionError> {
        self.rope.try_read_position(pos)
    }
}

impl<S> ReadTextSpan<S> for SnapshotFixedSumTreeRope2D
where
    FixedSumTreeRope2D: ReadTextSpan<S>,
{
    fn try_read_span_into(&self, span: S, out: &mut String) -> Result<(), PositionError> {
        self.rope.try_read_span_into(span, out)
    }
}

impl crate::backends::ReplaceByteSpan for SnapshotFixedSumTreeRope2D {
    fn replace_byte_span(
        &mut self,
        bounds: crate::model::BoundsSpan<AbsolutePosition<crate::model::unit::ByteUnit>>,
        content: &str,
    ) -> Result<Box<str>, ReplaceTextError> {
        use super::cursor::CursorRope;
        use crate::sumtree::Summary;

        let first = self.rope.cursor_locate(bounds.start)?;
        let plan = self.rope.edit_plan(
            bounds.start.raw..bounds.end.raw,
            0,
            (first.slot, first.slot_prefix.size()),
        );
        let result = self.rope.cursor_replace(first, bounds.end.raw, content);
        self.finish_edit(result, vec![plan.first..=plan.last], |error| {
            matches!(error, ReplaceTextError::StorageLimit)
        })
    }
}

impl<U: TextUnit> EditText<U> for SnapshotFixedSumTreeRope2D
where
    TextMetadata: SizeIn<U>,
    FixedSumTreeRope2D: PositionResolution<AbsolutePosition<U>, U>,
{
    fn try_apply_edit<P: TextPosition>(
        &mut self,
        edit: TextEdit<'_, P, U>,
    ) -> Result<Box<str>, ReplaceTextError>
    where
        Self: PositionResolution<P, U>,
    {
        let base = self.try_resolve_position(edit.base)?;
        let dirty = self.affected_slots(base, edit.offset, edit.content)?;
        let result = self
            .rope
            .try_apply_edit(TextEdit::new(base, edit.offset, edit.content));
        self.finish_edit(result, dirty.into_iter().collect(), |error| {
            matches!(error, ReplaceTextError::StorageLimit)
        })
    }

    fn try_apply_batch<B: TextPositionBatch>(
        &mut self,
        batch: TextEditBatch<'_, B, U>,
    ) -> Result<Vec<Box<str>>, BatchTextEditError>
    where
        Self: PositionResolution<B::Member, U>,
    {
        let mut positions = Vec::with_capacity(batch.positions.len() as usize);
        let mut dirty = Vec::new();
        for index in 0..batch.positions.len() {
            let base = self
                .try_resolve_position(batch.positions.get(index))
                .map_err(|error| BatchTextEditError::Edit(error.into()))?;
            dirty.extend(
                self.affected_slots(base, batch.offset, batch.content)
                    .map_err(BatchTextEditError::Edit)?,
            );
            positions.push(base);
        }
        let positions = PositionSliceBatch::new(&positions);
        let result =
            self.rope
                .try_apply_batch(TextEditBatch::new(&positions, batch.offset, batch.content));
        self.finish_edit(result, dirty, |error| {
            matches!(
                error,
                BatchTextEditError::Edit(ReplaceTextError::StorageLimit)
            )
        })
    }

    fn try_apply_transaction(
        &mut self,
        transaction: &TextTransaction<U>,
    ) -> Result<Vec<Box<str>>, ReplaceTextError> {
        let mut dirty = Vec::new();
        for (_, edit) in transaction.edits() {
            dirty.extend(self.affected_slots(edit.base, edit.offset, edit.content)?);
        }
        let result = self.rope.try_apply_transaction(transaction);
        self.finish_edit(result, dirty, |error| {
            matches!(error, ReplaceTextError::StorageLimit)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::unit::{ByteUnit, CharUnit, Utf16Unit};
    use crate::model::{BoundsSpan, Row, TextLineCount, TextLineIndex, WriteText};

    fn text(snapshot: &FixedSumTreeSnapshot2D) -> String {
        snapshot.read_span(BoundsSpan::new(
            ByteUnit::position(0),
            ByteUnit::position(snapshot.size_in::<ByteUnit>().raw),
        ))
    }

    #[test]
    fn snapshots_share_untouched_slots_and_keep_old_line_coordinates() {
        let source = "aa\n🙂\r\nbbbb\néé\n";
        let rope = FixedSumTreeRope2D::with_chunk_size(source, ByteUnit::size(4));
        let mut rope = SnapshotFixedSumTreeRope2D::from_rope(rope);
        let old = rope.snapshot();
        assert!(old.shares_root(&rope.snapshot()));
        assert_eq!(
            &*rope.apply_edit(TextEdit::replace(
                CharUnit::position(0),
                CharUnit::offset(1),
                "Z",
            )),
            "a"
        );
        let new = rope.snapshot();
        assert!(!old.shares_root(&new));
        for (before, after) in old.chunks().zip(new.chunks()).skip(1) {
            assert!(std::ptr::eq(before, after));
        }
        assert_eq!(text(&old), source);
        assert_eq!(text(&new), source.replacen('a', "Z", 1));
        assert_eq!(old.line_count(), 5);
        assert_eq!(old.line_at(Utf16Unit::position(4)), Row::new(1));
        assert_eq!(old.read_span(Row::new(1)), "🙂\r");
        assert_eq!(old.read_span(Row::new(4)), "");
        let mut written = Vec::new();
        old.try_write_to(&mut written).unwrap();
        assert_eq!(written, source.as_bytes());
    }

    #[test]
    fn mirror_tracks_cross_slot_batches_and_transactions() {
        let source = "abcdefghijklmnopqrstuvwx\n";
        let rope = FixedSumTreeRope2D::with_chunk_size(source, ByteUnit::size(4));
        let mut rope = SnapshotFixedSumTreeRope2D::from_rope(rope);
        let original = rope.snapshot();
        let p = ByteUnit::position;
        let o = ByteUnit::offset;
        let positions = [p(13), p(1), p(7)];
        rope.apply_batch(TextEditBatch::new(
            &PositionSliceBatch::new(&positions),
            o(6),
            "",
        ));
        let after_batch = rope.snapshot();
        assert_eq!(text(&after_batch), "atuvwx\n");

        let mut builder = crate::model::TextTransactionBuilder::new();
        builder.push(TextEdit::delete(p(4), o(2)));
        builder.push(TextEdit::insert(p(1), "🙂\n"));
        builder.push(TextEdit::insert(p(6), "z"));
        rope.apply_transaction(&builder.build().unwrap());
        let after_transaction = rope.snapshot();
        assert_eq!(text(&after_transaction), "a🙂\ntuvz\n");
        assert_eq!(text(&after_batch), "atuvwx\n");
        assert_eq!(text(&original), source);

        let mut builder = crate::model::TextTransactionBuilder::new();
        builder.push(TextEdit::delete(p(6), o(2)));
        builder.push(TextEdit::insert(p(2), "x"));
        assert_eq!(
            rope.try_apply_transaction(&builder.build().unwrap()),
            Err(ReplaceTextError::InvalidSplit),
        );
        assert!(after_transaction.shares_root(&rope.snapshot()));
    }
}
