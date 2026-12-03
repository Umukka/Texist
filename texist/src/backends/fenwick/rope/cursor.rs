//! Cursors shared by ropes with fixed slot identities.

use std::ops::{Deref, DerefMut};

use crate::{
    backends::{ChunkCounts, RopeRows, TextMetadata},
    fenwick::FenwickSummary,
    model::{
        AbsolutePosition, EditTextCursor, PositionError, ReadTextCursor, ReplaceTextError,
        SeekTextCursor, TextCursor, TextOffset,
        unit::{ByteUnit, GraphemeUnit, TextUnit},
    },
    sumtree::{SizeIn, Summary},
};

use super::RopeFenwickChunk;

#[derive(Clone, Copy)]
pub struct CursorLocation<R> {
    pub(super) byte: u32,
    pub(super) slot: usize,
    pub(super) slot_prefix: ChunkCounts<R>,
    pub(super) piece: usize,
    pub(super) prefix: ChunkCounts<R>,
}

#[doc(hidden)]
pub trait CursorRope<R: RopeRows> {
    fn cursor_pieces(&self, slot: usize) -> Option<&[RopeFenwickChunk<R>]>;
    fn cursor_slot_summary(&self, slot: usize) -> ChunkCounts<R>;
    fn cursor_total(&self) -> ChunkCounts<R>;
    fn cursor_locate<U: TextUnit>(
        &self,
        position: AbsolutePosition<U>,
    ) -> Result<CursorLocation<R>, PositionError>
    where
        TextMetadata: SizeIn<U>;
    fn cursor_copy(&self, first: CursorLocation<R>, end: u32, out: &mut String);
    fn cursor_replace(
        &mut self,
        first: CursorLocation<R>,
        end: u32,
        text: &str,
    ) -> Result<Box<str>, ReplaceTextError>;
}

/// A nearby-seek cursor over a Fenwick or Fixed SumTree rope.
///
/// The cursor borrows the rope. With a mutable borrow, edits through the
/// cursor land immediately after the inserted text.
pub struct SlotRopeCursor<B, R> {
    rope: B,
    location: CursorLocation<R>,
    total: ChunkCounts<R>,
}

impl<B: Deref, R: RopeRows> SlotRopeCursor<B, R>
where
    B::Target: CursorRope<R>,
{
    pub(super) fn new<U: TextUnit>(
        rope: B,
        position: AbsolutePosition<U>,
    ) -> Result<Self, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        let location = rope.cursor_locate(position)?;
        let total = rope.cursor_total();
        Ok(Self {
            rope,
            location,
            total,
        })
    }

    /// The current piece and its byte offset in the document.
    pub fn piece(&self) -> (&str, AbsolutePosition<ByteUnit>) {
        let at = self.location;
        (
            self.rope.cursor_pieces(at.slot).unwrap()[at.piece].as_ref(),
            ByteUnit::position(at.prefix.size()),
        )
    }

    /// Counts before the current piece.
    pub fn piece_prefix(&self) -> ChunkCounts<R> {
        self.location.prefix
    }

    /// Resolve the current position in another coordinate unit.
    pub fn position<U: TextUnit>(&self) -> AbsolutePosition<U>
    where
        TextMetadata: SizeIn<U>,
    {
        let (text, start) = self.piece();
        let local = &text[..(self.location.byte - start.raw) as usize];
        AbsolutePosition::new(
            SizeIn::<U>::size_in(&self.location.prefix)
                + U::try_measure_str(local).expect("valid piece prefix"),
        )
    }

    fn locate_near<U: TextUnit>(
        &self,
        position: AbsolutePosition<U>,
    ) -> Result<CursorLocation<R>, PositionError>
    where
        TextMetadata: SizeIn<U>,
    {
        if position.raw > SizeIn::<U>::size_in(&self.total) {
            return Err(PositionError::OutOfBounds);
        }
        let mut at = self.location;
        for _ in 0..8 {
            let pieces = self.rope.cursor_pieces(at.slot).unwrap();
            let piece = &pieces[at.piece];
            let base = SizeIn::<U>::size_in(&at.prefix);
            let end = base + SizeIn::<U>::size_in(&piece.counts);
            if position.raw <= base {
                let previous = if at.piece > 0 {
                    Some((at.slot, at.piece - 1))
                } else if at.slot > 1 {
                    let slot = at.slot - 1;
                    Some((slot, self.rope.cursor_pieces(slot).unwrap().len() - 1))
                } else {
                    None
                };
                if let Some((slot, piece)) = previous {
                    if slot != at.slot {
                        at.slot_prefix = at
                            .slot_prefix
                            .checked_sub(self.rope.cursor_slot_summary(slot))
                            .expect("valid slot prefix");
                    }
                    at.slot = slot;
                    at.piece = piece;
                    let previous = &self.rope.cursor_pieces(slot).unwrap()[piece];
                    at.prefix = at
                        .prefix
                        .checked_sub(previous.counts)
                        .expect("valid piece prefix");
                    continue;
                }
            } else if position.raw > end {
                at.prefix = at
                    .prefix
                    .checked_add(piece.counts)
                    .expect("valid piece prefix");
                if at.piece + 1 < pieces.len() {
                    at.piece += 1;
                } else {
                    at.slot += 1;
                    at.piece = 0;
                    at.slot_prefix = at.prefix;
                }
                continue;
            }
            let local = U::try_byte_position_in(piece.as_ref(), position.raw - base)
                .ok_or(PositionError::InvalidSplit)?;
            at.byte = at.prefix.size() + local;
            return Ok(at);
        }
        self.rope.cursor_locate(position)
    }
}

impl<B, R> TextCursor for SlotRopeCursor<B, R> {
    fn byte_position(&self) -> AbsolutePosition<ByteUnit> {
        ByteUnit::position(self.location.byte)
    }
}

impl<B: Deref, R: RopeRows, U: TextUnit> SeekTextCursor<U> for SlotRopeCursor<B, R>
where
    B::Target: CursorRope<R>,
    TextMetadata: SizeIn<U>,
{
    fn seek(&mut self, position: AbsolutePosition<U>) -> Result<(), PositionError> {
        self.location = self.locate_near(position)?;
        Ok(())
    }
}

impl<B: Deref, R: RopeRows, U: TextUnit> ReadTextCursor<U> for SlotRopeCursor<B, R>
where
    B::Target: CursorRope<R>,
    TextMetadata: SizeIn<U>,
{
    fn try_read_to(
        &mut self,
        end: AbsolutePosition<U>,
        out: &mut String,
    ) -> Result<(), PositionError> {
        let endpoint = self.locate_near(end)?;
        let (first, last) = if self.location.byte <= endpoint.byte {
            (self.location, endpoint.byte)
        } else {
            (endpoint, self.location.byte)
        };
        self.rope.cursor_copy(first, last, out);
        self.location = endpoint;
        Ok(())
    }
}

impl<B: DerefMut, R: RopeRows> EditTextCursor for SlotRopeCursor<B, R>
where
    B::Target: CursorRope<R>,
{
    fn try_replace(
        &mut self,
        offset: TextOffset<ByteUnit>,
        text: &str,
    ) -> Result<Box<str>, ReplaceTextError> {
        let start = self.location.byte;
        let end = start
            .checked_add_signed(offset.raw)
            .ok_or(PositionError::OutOfBounds)?;
        let (first, end) = if end < start {
            (self.locate_near(ByteUnit::position(end))?, start)
        } else {
            self.locate_near(ByteUnit::position(end))?;
            (self.location, end)
        };
        let observed = match self.rope.cursor_replace(first, end, text) {
            Ok(removed) => removed,
            Err(error) => {
                if matches!(error, ReplaceTextError::StorageLimit) {
                    self.total = self.rope.cursor_total();
                    self.location = self
                        .rope
                        .cursor_locate(ByteUnit::position(0))
                        .expect("document start is a valid byte position");
                }
                return Err(error);
            }
        };
        self.total = self.rope.cursor_total();
        // Earlier slots are unchanged. All inserted text lands in the
        // starting slot, so repair the cursor without an outer tree seek.
        let next = first.byte + text.len() as u32;
        let parts = self.rope.cursor_pieces(first.slot).unwrap();
        let (piece, local) = super::locate(
            parts,
            next - first.slot_prefix.size(),
            false,
            &Summary::size,
        );
        self.location = CursorLocation {
            byte: next,
            piece,
            prefix: first
                .slot_prefix
                .checked_add(local)
                .expect("valid piece prefix"),
            ..first
        };
        Ok(observed)
    }
}

impl<B: Deref, R: RopeRows> SeekTextCursor<GraphemeUnit> for SlotRopeCursor<B, R>
where
    B::Target: CursorRope<R> + crate::backends::query::QueryChunks,
{
    fn seek(&mut self, position: AbsolutePosition<GraphemeUnit>) -> Result<(), PositionError> {
        let byte = crate::backends::grapheme::byte_at(&*self.rope, position)?;
        SeekTextCursor::<ByteUnit>::seek(self, byte)
    }
}

impl<B: Deref, R: RopeRows> ReadTextCursor<GraphemeUnit> for SlotRopeCursor<B, R>
where
    B::Target: CursorRope<R> + crate::backends::query::QueryChunks,
{
    fn try_read_to(
        &mut self,
        end: AbsolutePosition<GraphemeUnit>,
        out: &mut String,
    ) -> Result<(), PositionError> {
        let byte = crate::backends::grapheme::byte_at(&*self.rope, end)?;
        ReadTextCursor::<ByteUnit>::try_read_to(self, byte, out)
    }
}
