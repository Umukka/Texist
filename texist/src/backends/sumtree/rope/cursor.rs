//! Editing near a known leaf in an adaptive rope.

use crate::{
    backends::{ChunkCounts, RopeRows, TextMetadata},
    model::{
        AbsolutePosition, BoundsSpan, CursorMutAt, EditTextCursor, PositionError, ReplaceTextError,
        SeekTextCursor, TextCursor, TextOffset,
        unit::{ByteUnit, GraphemeUnit, TextUnit},
    },
    sumtree::{LeafIndex, Segment, SizeIn, Summary},
};

use super::{AdaptiveSumTreeRope, MAX_LEAF_WEIGHT, MIN_LEAF_WEIGHT};

/// A cursor that reuses the current leaf for local edits to an adaptive rope.
///
/// Edits that require splitting or merging use the usual edit planner.
/// A successful edit leaves the cursor immediately after the replacement.
pub struct AdaptiveRopeMutationCursor<'a, S: Segment> {
    rope: &'a mut AdaptiveSumTreeRope<S>,
    leaf: LeafIndex,
    rank: usize,
    prefix: S::Summary,
    byte: u32,
}

impl<R: RopeRows, S, U: TextUnit> CursorMutAt<U> for AdaptiveSumTreeRope<S>
where
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
    TextMetadata: SizeIn<U>,
{
    type CursorMut<'a>
        = AdaptiveRopeMutationCursor<'a, S>
    where
        Self: 'a;

    fn cursor_mut_at(
        &mut self,
        position: AbsolutePosition<U>,
    ) -> Result<Self::CursorMut<'_>, PositionError> {
        let (leaf, base, rank, prefix) = self
            .index
            .locate_with_prefix(position.raw, true, SizeIn::<U>::size_in)
            .ok_or(PositionError::OutOfBounds)?;
        let local = U::try_byte_position_in(self.index.get(leaf).as_ref(), position.raw - base)
            .ok_or(PositionError::InvalidSplit)?;
        let byte = prefix.size() + local;
        Ok(AdaptiveRopeMutationCursor {
            rope: self,
            leaf,
            rank,
            prefix,
            byte,
        })
    }
}

impl<R: RopeRows, S> AdaptiveRopeMutationCursor<'_, S>
where
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
{
    /// The current leaf text and its starting byte offset.
    pub fn piece(&self) -> (&str, AbsolutePosition<ByteUnit>) {
        (
            self.rope.index.get(self.leaf).as_ref(),
            ByteUnit::position(self.prefix.size()),
        )
    }
}

impl<S: Segment> TextCursor for AdaptiveRopeMutationCursor<'_, S> {
    fn byte_position(&self) -> AbsolutePosition<ByteUnit> {
        ByteUnit::position(self.byte)
    }
}

impl<R: RopeRows, S, U: TextUnit> SeekTextCursor<U> for AdaptiveRopeMutationCursor<'_, S>
where
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
    TextMetadata: SizeIn<U>,
{
    fn seek(&mut self, position: AbsolutePosition<U>) -> Result<(), PositionError> {
        let index = &self.rope.index;
        let mut cursor = index.cursor_from_leaf(
            self.leaf,
            SizeIn::<U>::size_in(&self.prefix),
            self.rank,
            self.prefix,
            SizeIn::<U>::size_in,
        );
        let (leaf, local, rank) = cursor
            .seek_with_rank(position.raw, true)
            .ok_or(PositionError::OutOfBounds)?;
        let local = U::try_byte_position_in(index.get(leaf).as_ref(), local)
            .ok_or(PositionError::InvalidSplit)?;
        self.leaf = leaf;
        self.rank = rank;
        self.prefix = *cursor.prefix_summary();
        self.byte = self.prefix.size() + local;
        Ok(())
    }
}

impl<R: RopeRows, S> EditTextCursor for AdaptiveRopeMutationCursor<'_, S>
where
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
{
    fn try_replace(
        &mut self,
        offset: TextOffset<ByteUnit>,
        text: &str,
    ) -> Result<Box<str>, ReplaceTextError> {
        let end = self
            .byte
            .checked_add_signed(offset.raw)
            .ok_or(PositionError::OutOfBounds)?;
        let (start, end) = (self.byte.min(end), self.byte.max(end));
        let inserted = u32::try_from(text.len()).map_err(|_| ReplaceTextError::SizeOverflow)?;
        let total = self.rope.index.summary().size();
        if end > total {
            return Err(PositionError::OutOfBounds.into());
        }
        (total - (end - start))
            .checked_add(inserted)
            .ok_or(ReplaceTextError::SizeOverflow)?;

        let base = self.prefix.size();
        let chunk = self.rope.index.get(self.leaf).as_ref();
        let chunk_end = base + chunk.len() as u32;
        let leaf_count = self.rope.index.leaf_count();
        if start == end && text.is_empty() {
            return Ok(Box::from(""));
        }
        // Insertion at an internal seam belongs to the following leaf.
        if start >= base && end <= chunk_end && (start < chunk_end || self.rank + 1 == leaf_count) {
            let local = start - base..end - base;
            let removed = chunk
                .get(local.start as usize..local.end as usize)
                .ok_or(PositionError::InvalidSplit)?;
            let new_len = chunk.len() - removed.len() + text.len();
            if new_len <= MAX_LEAF_WEIGHT && (new_len >= MIN_LEAF_WEIGHT || leaf_count == 1) {
                let removed = Box::from(removed);
                self.rope.index.replace_in_chunk(self.leaf, local, text);
                self.byte = start + inserted;
                return Ok(removed);
            }
        }

        let result = self
            .rope
            .index
            .replace_returning_removed(
                BoundsSpan::new(ByteUnit::position(start), ByteUnit::position(end)),
                text,
            )
            .map_err(crate::backends::replace_error);
        let next = match &result {
            Ok(_) => start + inserted,
            Err(ReplaceTextError::StorageLimit) => 0,
            Err(_) => return result,
        };
        let (leaf, _, rank, prefix) = self
            .rope
            .index
            .locate_with_prefix(next, true, Summary::size)
            .expect("the replacement end is in bounds");
        self.leaf = leaf;
        self.rank = rank;
        self.prefix = prefix;
        self.byte = next;
        result
    }
}

impl<R: RopeRows, S> CursorMutAt<GraphemeUnit> for AdaptiveSumTreeRope<S>
where
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
{
    type CursorMut<'a> = AdaptiveRopeMutationCursor<'a, S> where Self: 'a;

    fn cursor_mut_at(
        &mut self,
        position: AbsolutePosition<GraphemeUnit>,
    ) -> Result<Self::CursorMut<'_>, PositionError> {
        let byte = crate::backends::grapheme::byte_at(self, position)?;
        CursorMutAt::<ByteUnit>::cursor_mut_at(self, byte)
    }
}

impl<R: RopeRows, S> SeekTextCursor<GraphemeUnit> for AdaptiveRopeMutationCursor<'_, S>
where
    S: Segment<Summary = ChunkCounts<R>> + From<String> + AsRef<str> + AsMut<String>,
{
    fn seek(&mut self, position: AbsolutePosition<GraphemeUnit>) -> Result<(), PositionError> {
        let byte = crate::backends::grapheme::byte_at(self.rope, position)?;
        SeekTextCursor::<ByteUnit>::seek(self, byte)
    }
}
