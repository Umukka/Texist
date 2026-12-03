//! UTF-8 ropes backed by fixed-identity chunk indexes.

mod cursor;
mod lines;
mod snapshot;

pub use cursor::SlotRopeCursor;
use cursor::{CursorLocation, CursorRope};
pub use snapshot::{FixedSumTreeSnapshot2D, SnapshotFixedSumTreeRope2D};

use super::{
    anchor::AnchoredFixedSumTree,
    payloads::{locate, locate_with_prefix, replace_parts_with},
    slots::{FenwickSlots, SlotStorage, SlotSummary, SumTreeSlots},
};
use crate::backends::{
    AnchorFenwick, AnchorFenwickAnchor, ChunkCounts, RopeRows, TextMetadata, batch_edit_error,
    text::split_text,
};
use crate::{
    fenwick::{FenwickChunk, FenwickSummary},
    model::{
        AbsolutePosition, BatchTextEditError, BoundsSpan, CursorAt, CursorMutAt, EditText, Extent,
        LoadFromReader, PositionError, ReadTextPosition, ReadTextSpan, ReplaceTextError, TextEdit,
        TextEditBatch, TextLength, TextOffset, TextPosition, TextPositionBatch, TextSize,
        WriteText,
        anchor::PositionResolution,
        unit::{ByteUnit, CharUnit, TextUnit, Utf16Unit},
    },
    sumtree::{Segment, SizeIn, Summary},
};
use std::{
    io::{self, Read, Write},
    marker::PhantomData,
    ops::Range,
};

const INITIAL_CHUNK_BYTES: u32 = 4096;

/// UTF-8 rope with anchors attached to fixed-identity chunks.
pub type AnchoredRopeFenwick<R> = AnchorFenwick<RopeFenwickChunk<R>>;
/// A Fenwick rope with byte, Unicode scalar, and UTF-16 indexing.
pub type AnchoredRopeFenwick1D = AnchoredRopeFenwick<()>;
/// A Fenwick rope that also indexes LF-delimited lines.
pub type AnchoredRopeFenwick2D = AnchoredRopeFenwick<u32>;

/// A UTF-8 rope with fixed slots and no anchor storage.
pub struct ChunkedRope<R, I> {
    chunks: I,
    rows: PhantomData<R>,
}

/// A rope indexed by a Fenwick tree.
pub type RopeFenwick<R> = ChunkedRope<R, FenwickSlots<RopeFenwickChunk<R>, ()>>;
/// A rope indexed by a fixed-depth sum tree.
pub type FixedSumTreeRope<R> = ChunkedRope<R, SumTreeSlots<RopeFenwickChunk<R>, ()>>;
/// A fixed-depth sum tree rope with byte, scalar, and UTF-16 coordinates.
pub type FixedSumTreeRope1D = FixedSumTreeRope<()>;
/// A fixed-depth sum tree rope that also indexes LF-delimited lines.
pub type FixedSumTreeRope2D = FixedSumTreeRope<u32>;
/// A fixed-depth sum tree rope with anchors attached to its leaf slots.
pub type AnchoredFixedSumTreeRope<R> = AnchoredFixedSumTree<RopeFenwickChunk<R>>;
/// A fixed-depth rope with anchors and byte, scalar, and UTF-16 coordinates.
pub type AnchoredFixedSumTreeRope1D = AnchoredFixedSumTreeRope<()>;
/// A fixed-depth rope with anchors and line indexing.
pub type AnchoredFixedSumTreeRope2D = AnchoredFixedSumTreeRope<u32>;

/// An anchorless Fenwick rope with byte, scalar, and UTF-16 coordinates.
pub type RopeFenwick1D = RopeFenwick<()>;
/// An anchorless Fenwick rope that also indexes LF-delimited lines.
pub type RopeFenwick2D = RopeFenwick<u32>;

impl<R: RopeRows, I: SlotStorage<RopeFenwickChunk<R>, ()>> ChunkedRope<R, I> {
    fn from_chunks(chunks: impl IntoIterator<Item = RopeFenwickChunk<R>>) -> Self {
        Self {
            chunks: I::new(chunks, || ()),
            rows: PhantomData,
        }
    }

    /// Return the number of fixed slots.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Borrow the text chunks in document order.
    pub fn chunks(&self) -> impl Iterator<Item = &RopeFenwickChunk<R>> {
        (1..=self.chunk_count()).flat_map(|index| self.chunk(index).unwrap())
    }

    fn chunk(&self, index: usize) -> Option<&[RopeFenwickChunk<R>]> {
        self.chunks.parts(index)
    }

    fn chunk_prefix(&self, index: usize) -> ChunkCounts<R> {
        self.chunks.prefix(index)
    }

    fn locate_by(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&ChunkCounts<R>) -> u32,
    ) -> (usize, u32) {
        self.chunks.locate(at, strict, measure)
    }

    fn locate_payload_by(
        &self,
        at: u32,
        strict: bool,
        measure: impl Fn(&ChunkCounts<R>) -> u32,
    ) -> (&RopeFenwickChunk<R>, ChunkCounts<R>) {
        let (slot, prefix) = self.chunks.locate_with_prefix(at, strict, &measure);
        locate_with_prefix(
            self.chunk(slot).unwrap(),
            at - measure(&prefix),
            strict,
            &measure,
            prefix,
        )
    }

    /// Return the byte length.
    pub fn size(&self) -> TextSize<ByteUnit> {
        ByteUnit::size(self.chunk_prefix(self.chunk_count()).size())
    }

    fn validate_batch(
        &self,
        edits: &mut [(u32, u32)],
        inserted: u32,
    ) -> Result<u32, super::anchor::EditError> {
        super::validate_batch(self.size().raw, edits, inserted)
    }

    fn slot_size(&self, index: usize) -> u32 {
        self.chunks.summary(index).size()
    }

    fn apply_slot_edits(
        &mut self,
        changes: super::SlotEdits,
        replace: impl Fn(&mut RopeFenwickChunk<R>, Range<u32>, bool) -> Vec<RopeFenwickChunk<R>>,
    ) {
        let mut chunk_end = changes.chunk_end;
        for index in (changes.first..=changes.last).rev() {
            let edit = changes.edit(index, &mut chunk_end, self.slot_size(index));
            self.chunks.update(index, |parts, summary| {
                replace_parts_with(
                    parts,
                    summary,
                    edit.start..edit.end,
                    edit.inserted,
                    |part, range, first| replace(part, range, index == changes.first && first),
                );
            });
        }
    }

    fn apply_local_batch(
        &mut self,
        index: usize,
        base: u32,
        edits: &[(u32, u32)],
        inserted: u32,
        replace: impl Fn(&mut RopeFenwickChunk<R>, Range<u32>, bool) -> Vec<RopeFenwickChunk<R>>,
    ) {
        self.chunks.update(index, |parts, summary| {
            for &(start, end) in edits.iter().rev() {
                replace_parts_with(parts, summary, start - base..end - base, inserted, &replace);
            }
        });
    }
}

/// UTF-8 text and its cached additive summary in one Fenwick rope chunk.
pub struct RopeFenwickChunk<R> {
    text: String,
    counts: ChunkCounts<R>,
}

impl<R: RopeRows> From<String> for RopeFenwickChunk<R> {
    fn from(text: String) -> Self {
        let counts = ChunkCounts::from_text(&text);
        Self { text, counts }
    }
}

impl<R> AsRef<str> for RopeFenwickChunk<R> {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl<R: RopeRows> FenwickChunk for RopeFenwickChunk<R> {
    type Summary = ChunkCounts<R>;

    fn summary(&self) -> Self::Summary {
        self.counts
    }
}

impl<R: RopeRows> Segment for RopeFenwickChunk<R> {
    type Summary = SlotSummary<Self>;

    fn summary(&self) -> Self::Summary {
        SlotSummary(self.counts)
    }
}

impl<R: RopeRows> super::payloads::FenwickPayload for RopeFenwickChunk<R> {
    fn byte_count(summary: &Self::Summary) -> u32 {
        summary.size()
    }

    fn is_split(&self, offset: u32) -> bool {
        self.text.is_char_boundary(offset as usize)
    }

    fn replace_bytes(&mut self, range: Range<u32>, replacement: Option<&Self>) {
        self.replace_text(
            range,
            replacement.map_or("", Self::as_ref),
            replacement.map_or(ChunkCounts::ZERO, |chunk| chunk.counts),
        );
    }

    fn split_oversized(&mut self) -> Option<Self> {
        let max = INITIAL_CHUNK_BYTES as usize;
        let len = self.text.len();
        if len <= max {
            return None;
        }
        let cut = if len > 2 * max {
            self.text.ceil_char_boundary(len - max)
        } else {
            self.text.ceil_char_boundary(len.div_ceil(2).max(len - max))
        };
        let right = Self::from(self.text.split_off(cut));
        if self.text.len() <= max && self.text.capacity() > max {
            self.text.shrink_to_fit();
        }
        self.counts = self
            .counts
            .checked_sub(right.counts)
            .expect("split summary mismatch");
        Some(right)
    }
}

impl<R: RopeRows> RopeFenwickChunk<R> {
    fn replace_text(&mut self, range: Range<u32>, text: &str, added: ChunkCounts<R>) {
        let range = range.start as usize..range.end as usize;
        let removed = ChunkCounts::from_text(&self.text[range.clone()]);
        self.counts = self
            .counts
            .checked_sub(removed)
            .and_then(|counts| counts.checked_add(added))
            .expect("invalid rope chunk size");
        self.text.replace_range(range, text);
    }

    fn replace_for_edit(
        &mut self,
        range: Range<u32>,
        text: &str,
        counts: Option<ChunkCounts<R>>,
    ) -> Vec<Self> {
        if let Some(counts) = counts {
            self.replace_text(range, text, counts);
            return Vec::new();
        }

        // Build the resulting pieces from the retained text and the paste.
        // Each piece owns and measures its final contents exactly once.
        let max = INITIAL_CHUNK_BYTES as usize;
        let prefix = &self.text[..range.start as usize];
        let suffix = &self.text[range.end as usize..];
        let mut remaining = prefix.len() + text.len() + suffix.len();
        let mut buffer = String::with_capacity(max);
        let mut first = None;
        let mut extra = Vec::with_capacity(remaining.div_ceil(max) - 1);
        for mut source in [prefix, text, suffix] {
            while !source.is_empty() {
                let cut = source.floor_char_boundary((max - buffer.len()).min(source.len()));
                if cut == 0 {
                    let piece = Self::from(std::mem::replace(
                        &mut buffer,
                        String::with_capacity(remaining.min(max)),
                    ));
                    if first.is_none() {
                        first = Some(piece);
                    } else {
                        extra.push(piece);
                    }
                } else {
                    buffer.push_str(&source[..cut]);
                    source = &source[cut..];
                    remaining -= cut;
                }
            }
        }
        extra.push(Self::from(buffer));
        *self = first.expect("a paste larger than the piece limit produces multiple pieces");
        extra
    }
}

macro_rules! coordinate_unit {
    ($rope:ident, $unit:ty) => {
        impl<R: RopeRows> TextLength<$unit> for $rope<R> {
            fn size_in(&self) -> TextSize<$unit> {
                self.native_size_in::<$unit>()
            }
        }

        impl<R: RopeRows> PositionResolution<AbsolutePosition<$unit>, $unit> for $rope<R> {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<$unit>,
            ) -> Result<AbsolutePosition<$unit>, PositionError> {
                (position.raw <= self.native_size_in::<$unit>().raw)
                    .then_some(position)
                    .ok_or(PositionError::OutOfBounds)
            }
        }

        impl<R: RopeRows> PositionResolution<AbsolutePosition<$unit>, ByteUnit> for $rope<R> {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<$unit>,
            ) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
                Ok(ByteUnit::position(self.byte_at(position)?))
            }
        }

        impl<R: RopeRows> PositionResolution<AbsolutePosition<ByteUnit>, $unit> for $rope<R> {
            fn try_resolve_position(
                &self,
                position: AbsolutePosition<ByteUnit>,
            ) -> Result<AbsolutePosition<$unit>, PositionError> {
                self.units_at_byte(position.raw)
            }
        }
    };
}

macro_rules! impl_rope {
    ($rope:ident) => {
        impl<R: RopeRows> $rope<R> {
            /// Initialize the rope with chunks of at most 4 KiB.
            pub fn from_text(text: impl Into<String>) -> Self {
                Self::with_chunk_size(text, ByteUnit::size(INITIAL_CHUNK_BYTES))
            }

            /// Partition text into UTF-8-aligned chunks of at most the supplied size.
            ///
            /// The size must be at least four bytes. Slots keep their identities.
            /// Payloads larger than 4 KiB split inside their slot.
            pub fn with_chunk_size(
                text: impl Into<String>,
                chunk_size: TextSize<ByteUnit>,
            ) -> Self {
                assert!(chunk_size.raw >= 4, "chunk size must fit any UTF-8 scalar");
                let text = text.into();
                assert!(u32::try_from(text.len()).is_ok(), "text size overflow");
                Self::from_chunks(
                    split_text(text, chunk_size.raw as usize)
                        .into_iter()
                        .map(RopeFenwickChunk::from),
                )
            }

            /// Return the length in the selected coordinate unit.
            pub fn size_in<U: TextUnit>(&self) -> TextSize<U>
            where
                Self: TextLength<U>,
            {
                TextLength::size_in(self)
            }

            fn native_size_in<U: TextUnit>(&self) -> TextSize<U>
            where
                TextMetadata: SizeIn<U>,
            {
                TextSize::new(self.chunk_prefix(self.chunk_count()).size_in())
            }

            fn byte_at<U: TextUnit>(
                &self,
                position: AbsolutePosition<U>,
            ) -> Result<u32, PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                self.byte_location(position).map(|(byte, _, _)| byte)
            }

            fn byte_location<U: TextUnit>(
                &self,
                position: AbsolutePosition<U>,
            ) -> Result<(u32, usize, u32), PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                let (byte, slot, base, _, _) = self.piece_location(position)?;
                Ok((byte, slot, base))
            }

            fn piece_location<U: TextUnit>(
                &self,
                position: AbsolutePosition<U>,
            ) -> Result<(u32, usize, u32, usize, ChunkCounts<R>), PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                let at = self.cursor_locate(position)?;
                Ok((at.byte, at.slot, at.slot_prefix.size(), at.piece, at.prefix))
            }

            fn units_at_byte<U: TextUnit>(
                &self,
                byte: u32,
            ) -> Result<AbsolutePosition<U>, PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                if byte > self.size().raw {
                    return Err(PositionError::OutOfBounds);
                }
                let (part, prefix) = self.locate_payload_by(byte, false, Summary::size);
                let local = part
                    .as_ref()
                    .get(..(byte - prefix.size()) as usize)
                    .ok_or(PositionError::InvalidSplit)?;
                Ok(AbsolutePosition::new(
                    SizeIn::<U>::size_in(&prefix) + U::try_measure_str(local).unwrap(),
                ))
            }

            fn selection_bytes<U: TextUnit>(
                &self,
                at: AbsolutePosition<U>,
                offset: TextOffset<U>,
            ) -> Result<(Range<u32>, (usize, u32)), PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                let end = at.checked_shift(offset).ok_or(PositionError::OutOfBounds)?;
                let span = BoundsSpan::new(at, end).normalized();
                let (start, slot, base) = self.byte_location(span.start)?;
                let end = if span.is_empty() {
                    start
                } else {
                    self.byte_at(span.end)?
                };
                Ok((start..end, (slot, base)))
            }

            fn read_bytes_into(&self, range: Range<u32>, out: &mut String) {
                if !range.is_empty() {
                    let first = self.locate_by(range.start, true, Summary::size);
                    self.read_bytes_from(range, first, 0, out);
                }
            }

            fn read_bytes_from(
                &self,
                range: Range<u32>,
                (mut index, mut base): (usize, u32),
                mut first_piece: usize,
                out: &mut String,
            ) {
                if range.is_empty() {
                    return;
                }
                while base < range.end {
                    for part in &self.chunk(index).unwrap()[first_piece..] {
                        let text = part.as_ref();
                        let end = base + text.len() as u32;
                        if end > range.start {
                            let start = range.start.saturating_sub(base);
                            let local_end = range.end.min(end) - base;
                            out.push_str(&text[start as usize..local_end as usize]);
                        }
                        base = end;
                        if base >= range.end {
                            return;
                        }
                    }
                    index += 1;
                    first_piece = 0;
                }
            }

            fn removed_text(&self, range: Range<u32>, first: (usize, u32)) -> Box<str> {
                let mut out = String::with_capacity(range.len());
                self.read_bytes_from(range, first, 0, &mut out);
                out.into_boxed_str()
            }

            fn edit_plan(
                &self,
                range: Range<u32>,
                inserted: u32,
                first: (usize, u32),
            ) -> super::SlotEdits {
                super::slot_edits_from(
                    range,
                    inserted,
                    first,
                    |at, strict| self.locate_by(at, strict, Summary::size),
                    |slot| self.slot_size(slot),
                )
            }
        }

        impl<R: RopeRows> crate::backends::query::QueryChunks for $rope<R> {
            fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
                assert!(
                    start <= self.native_size_in::<ByteUnit>().raw,
                    "search bound is out of bounds"
                );
                let measure = SizeIn::<ByteUnit>::size_in;
                let (slot, prefix) = self.chunks.locate_with_prefix(start, false, measure);
                let parts = self.chunk(slot).unwrap();
                let (piece, local) = locate(parts, start - measure(&prefix), false, &measure);
                let first = parts[piece..].iter();
                let rest =
                    (slot + 1..=self.chunk_count()).flat_map(|slot| self.chunk(slot).unwrap());
                (
                    measure(&prefix) + measure(&local),
                    first.chain(rest).map(AsRef::as_ref),
                )
            }
        }

        impl<R: RopeRows, U: TextUnit> CursorAt<U> for $rope<R>
        where
            TextMetadata: SizeIn<U>,
        {
            type Cursor<'a>
                = SlotRopeCursor<&'a Self, R>
            where
                Self: 'a;

            fn cursor_at(
                &self,
                position: AbsolutePosition<U>,
            ) -> Result<Self::Cursor<'_>, PositionError> {
                SlotRopeCursor::new(self, position)
            }
        }

        impl<R: RopeRows, U: TextUnit> CursorMutAt<U> for $rope<R>
        where
            TextMetadata: SizeIn<U>,
        {
            type CursorMut<'a>
                = SlotRopeCursor<&'a mut Self, R>
            where
                Self: 'a;

            fn cursor_mut_at(
                &mut self,
                position: AbsolutePosition<U>,
            ) -> Result<Self::CursorMut<'_>, PositionError> {
                SlotRopeCursor::new(self, position)
            }
        }

        impl<R: RopeRows> CursorAt<crate::model::unit::GraphemeUnit> for $rope<R> {
            type Cursor<'a> = SlotRopeCursor<&'a Self, R> where Self: 'a;

            fn cursor_at(
                &self,
                position: AbsolutePosition<crate::model::unit::GraphemeUnit>,
            ) -> Result<Self::Cursor<'_>, PositionError> {
                CursorAt::<ByteUnit>::cursor_at(self, crate::backends::grapheme::byte_at(self, position)?)
            }
        }

        impl<R: RopeRows> CursorMutAt<crate::model::unit::GraphemeUnit> for $rope<R> {
            type CursorMut<'a> = SlotRopeCursor<&'a mut Self, R> where Self: 'a;

            fn cursor_mut_at(
                &mut self,
                position: AbsolutePosition<crate::model::unit::GraphemeUnit>,
            ) -> Result<Self::CursorMut<'_>, PositionError> {
                let byte = crate::backends::grapheme::byte_at(self, position)?;
                CursorMutAt::<ByteUnit>::cursor_mut_at(self, byte)
            }
        }

        impl<R: RopeRows> CursorRope<R> for $rope<R> {
            fn cursor_pieces(&self, slot: usize) -> Option<&[RopeFenwickChunk<R>]> {
                self.chunk(slot)
            }

            fn cursor_slot_summary(&self, slot: usize) -> ChunkCounts<R> {
                self.chunks.summary(slot)
            }

            fn cursor_total(&self) -> ChunkCounts<R> {
                self.chunk_prefix(self.chunk_count())
            }

            fn cursor_locate<U: TextUnit>(
                &self,
                position: AbsolutePosition<U>,
            ) -> Result<CursorLocation<R>, PositionError>
            where
                TextMetadata: SizeIn<U>,
            {
                if position.raw > self.native_size_in::<U>().raw {
                    return Err(PositionError::OutOfBounds);
                }
                let measure = SizeIn::<U>::size_in;
                let (slot, prefix) = self.chunks.locate_with_prefix(position.raw, false, measure);
                let parts = self.chunk(slot).unwrap();
                let (piece, local_prefix) =
                    locate(parts, position.raw - measure(&prefix), false, &measure);
                let part_prefix = prefix
                    .checked_add(local_prefix)
                    .expect("payload prefix overflow");
                let local = U::try_byte_position_in(
                    parts[piece].as_ref(),
                    position.raw - measure(&part_prefix),
                )
                .ok_or(PositionError::InvalidSplit)?;
                Ok(CursorLocation {
                    byte: part_prefix.size() + local,
                    slot,
                    slot_prefix: prefix,
                    piece,
                    prefix: part_prefix,
                })
            }

            fn cursor_copy(&self, first: CursorLocation<R>, end: u32, out: &mut String) {
                self.read_bytes_from(
                    first.byte..end,
                    (first.slot, first.prefix.size()),
                    first.piece,
                    out,
                );
            }

            fn cursor_replace(
                &mut self,
                first: CursorLocation<R>,
                end: u32,
                text: &str,
            ) -> Result<Box<str>, ReplaceTextError> {
                let range = first.byte..end;
                let inserted =
                    u32::try_from(text.len()).map_err(|_| ReplaceTextError::SizeOverflow)?;
                (self.size().raw - (end - first.byte))
                    .checked_add(inserted)
                    .ok_or(ReplaceTextError::SizeOverflow)?;
                let mut removed = String::with_capacity(range.len());
                self.cursor_copy(first, end, &mut removed);
                if !range.is_empty() || inserted != 0 {
                    let added =
                        (inserted <= INITIAL_CHUNK_BYTES).then(|| ChunkCounts::from_text(text));
                    let plan =
                        self.edit_plan(range, inserted, (first.slot, first.slot_prefix.size()));
                    self.apply_slot_edits(plan, |part, range, first| {
                        if first {
                            part.replace_for_edit(range, text, added)
                        } else {
                            part.replace_for_edit(range, "", Some(ChunkCounts::ZERO))
                        }
                    });
                }
                Ok(removed.into_boxed_str())
            }
        }

        impl<R: RopeRows, U: TextUnit> ReadTextSpan<BoundsSpan<AbsolutePosition<U>>> for $rope<R>
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_read_span_into(
                &self,
                bounds: BoundsSpan<AbsolutePosition<U>>,
                out: &mut String,
            ) -> Result<(), PositionError> {
                if bounds.is_empty() {
                    return if bounds.end.raw <= self.native_size_in::<U>().raw {
                        Ok(())
                    } else {
                        Err(PositionError::OutOfBounds)
                    };
                }
                let bounds = bounds.normalized();
                let (start, slot, _, piece, prefix) = self.piece_location(bounds.start)?;
                let chunk = &self.chunk(slot).unwrap()[piece];
                let piece_start = SizeIn::<U>::size_in(&prefix);
                let end = if bounds.end.raw - piece_start <= SizeIn::<U>::size_in(&chunk.counts) {
                    let suffix = &chunk.as_ref()[(start - prefix.size()) as usize..];
                    start
                        + U::try_byte_position_in(suffix, bounds.end.raw - bounds.start.raw)
                            .ok_or(PositionError::InvalidSplit)?
                } else {
                    self.byte_at(bounds.end)?
                };
                self.read_bytes_from(start..end, (slot, prefix.size()), piece, out);
                Ok(())
            }
        }

        impl<R: RopeRows, U: TextUnit> ReadTextPosition<AbsolutePosition<U>, U> for $rope<R>
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_read_position(&self, position: AbsolutePosition<U>) -> Result<U, PositionError> {
                if position.raw >= self.native_size_in::<U>().raw {
                    return Err(PositionError::OutOfBounds);
                }
                let (part, prefix) =
                    self.locate_payload_by(position.raw, true, SizeIn::<U>::size_in);
                U::try_new_at_native_position_in(
                    part.as_ref(),
                    position.raw - SizeIn::<U>::size_in(&prefix),
                )
                .ok_or(PositionError::OutOfBounds)
            }
        }

        impl<R: RopeRows> crate::backends::ReplaceByteSpan for $rope<R> {
            fn replace_byte_span(
                &mut self,
                bounds: BoundsSpan<AbsolutePosition<ByteUnit>>,
                content: &str,
            ) -> Result<Box<str>, ReplaceTextError> {
                let first = self.cursor_locate::<ByteUnit>(bounds.start)?;
                self.cursor_replace(first, bounds.end.raw, content)
            }
        }

        impl<R: RopeRows, U: TextUnit> EditText<U> for $rope<R>
        where
            TextMetadata: SizeIn<U>,
        {
            fn try_apply_edit<P: TextPosition>(
                &mut self,
                edit: TextEdit<'_, P, U>,
            ) -> Result<Box<str>, ReplaceTextError>
            where
                Self: PositionResolution<P, U>,
            {
                let at = self.try_resolve_position(edit.base)?;
                let (range, first) = self.selection_bytes(at, edit.offset)?;
                let inserted = u32::try_from(edit.content.len())
                    .map_err(|_| ReplaceTextError::SizeOverflow)?;
                (self.size().raw - (range.end - range.start))
                    .checked_add(inserted)
                    .ok_or(ReplaceTextError::SizeOverflow)?;
                let removed = self.removed_text(range.clone(), first);
                if !range.is_empty() || inserted != 0 {
                    let added = (inserted <= INITIAL_CHUNK_BYTES)
                        .then(|| ChunkCounts::from_text(edit.content));
                    let plan = self.edit_plan(range, inserted, first);
                    self.apply_slot_edits(plan, |part, range, first| {
                        if first {
                            part.replace_for_edit(range, edit.content, added)
                        } else {
                            part.replace_for_edit(range, "", Some(ChunkCounts::ZERO))
                        }
                    });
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
                    self.size().raw,
                    |rope, position| rope.byte_at(position).map_err(Into::into),
                    crate::backends::ReplaceByteSpan::replace_byte_span,
                )
            }

            fn try_apply_batch<B: TextPositionBatch>(
                &mut self,
                edit: TextEditBatch<'_, B, U>,
            ) -> Result<Vec<Box<str>>, BatchTextEditError>
            where
                Self: PositionResolution<B::Member, U>,
            {
                let inserted = u32::try_from(edit.content.len())
                    .map_err(|_| BatchTextEditError::Edit(ReplaceTextError::SizeOverflow))?;
                let mut ranges = Vec::with_capacity(edit.positions.len() as usize);
                let mut removed = Vec::with_capacity(ranges.capacity());
                for i in 0..edit.positions.len() {
                    let (range, first) = self
                        .try_resolve_position(edit.positions.get(i))
                        .and_then(|at| self.selection_bytes(at, edit.offset))
                        .map_err(|error| BatchTextEditError::Edit(error.into()))?;
                    ranges.push((range.start, range.end));
                    removed.push(self.removed_text(range, first));
                }
                self.validate_batch(&mut ranges, inserted)
                    .map_err(|error| batch_edit_error(error.into()))?;
                let added =
                    (inserted <= INITIAL_CHUNK_BYTES).then(|| ChunkCounts::from_text(edit.content));
                let replace = |part: &mut RopeFenwickChunk<R>, range, first| {
                    if first {
                        part.replace_for_edit(range, edit.content, added)
                    } else {
                        part.replace_for_edit(range, "", Some(ChunkCounts::ZERO))
                    }
                };
                let mut remaining = ranges.as_slice();
                while let Some(&(start, end)) = remaining.last() {
                    let first = self.locate_by(start, false, Summary::size);
                    let (slot, base) = first;
                    if start > base && end < base + self.slot_size(slot) {
                        let begin = remaining.partition_point(|&(start, _)| start <= base);
                        if remaining.len() - begin > 1 {
                            self.apply_local_batch(
                                slot,
                                base,
                                &remaining[begin..],
                                inserted,
                                &replace,
                            );
                            remaining = &remaining[..begin];
                            continue;
                        }
                    }
                    if start != end || inserted != 0 {
                        let plan = self.edit_plan(start..end, inserted, first);
                        self.apply_slot_edits(plan, &replace);
                    }
                    remaining = &remaining[..remaining.len() - 1];
                }
                Ok(removed)
            }
        }

        impl<R: RopeRows> Default for $rope<R> {
            fn default() -> Self {
                Self::from_text("")
            }
        }

        impl<R: RopeRows> LoadFromReader for $rope<R> {
            fn try_from_reader(mut reader: impl Read) -> io::Result<Self> {
                let mut text = String::new();
                reader.read_to_string(&mut text)?;
                u32::try_from(text.len()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "text size overflow")
                })?;
                Ok(Self::from_text(text))
            }
        }

        impl<R: RopeRows> WriteText for $rope<R> {
            fn try_write_to(&self, mut writer: impl Write) -> io::Result<()> {
                for chunk in self.chunks() {
                    writer.write_all(chunk.as_ref().as_bytes())?;
                }
                Ok(())
            }
        }
    };
}

impl_rope!(AnchoredRopeFenwick);
impl_rope!(RopeFenwick);
impl_rope!(AnchoredFixedSumTreeRope);
impl_rope!(FixedSumTreeRope);

impl<R: RopeRows, I: SlotStorage<RopeFenwickChunk<R>, ()>> TextLength<ByteUnit>
    for ChunkedRope<R, I>
{
    fn size_in(&self) -> TextSize<ByteUnit> {
        self.size()
    }
}

impl<R: RopeRows, I: SlotStorage<RopeFenwickChunk<R>, ()>>
    PositionResolution<AbsolutePosition<ByteUnit>, ByteUnit> for ChunkedRope<R, I>
{
    fn try_resolve_position(
        &self,
        position: AbsolutePosition<ByteUnit>,
    ) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
        (position.raw <= self.size().raw)
            .then_some(position)
            .ok_or(PositionError::OutOfBounds)
    }
}

macro_rules! anchor_coordinates {
    ($rope:ident, $unit:ty) => {
        impl<R: RopeRows> PositionResolution<AnchorFenwickAnchor, $unit> for $rope<R> {
            fn try_resolve_position(
                &self,
                anchor: AnchorFenwickAnchor,
            ) -> Result<AbsolutePosition<$unit>, PositionError> {
                let byte = self
                    .try_resolve_anchor(anchor)
                    .map_err(crate::backends::BackendEditError::from)?;
                self.units_at_byte(byte.raw)
            }
        }

        impl<R: RopeRows, P: TextPosition> PositionResolution<Extent<P, $unit>, ByteUnit>
            for $rope<R>
        where
            Self: PositionResolution<P, $unit>,
        {
            fn try_resolve_position(
                &self,
                target: Extent<P, $unit>,
            ) -> Result<AbsolutePosition<ByteUnit>, PositionError> {
                let target = self
                    .try_resolve_position(target.base)?
                    .checked_shift(target.offset)
                    .ok_or(PositionError::OutOfBounds)?;
                Ok(ByteUnit::position(self.byte_at(target)?))
            }
        }
    };
}

anchor_coordinates!(AnchoredRopeFenwick, CharUnit);
anchor_coordinates!(AnchoredRopeFenwick, Utf16Unit);
anchor_coordinates!(AnchoredFixedSumTreeRope, CharUnit);
anchor_coordinates!(AnchoredFixedSumTreeRope, Utf16Unit);

coordinate_unit!(AnchoredRopeFenwick, CharUnit);
coordinate_unit!(AnchoredRopeFenwick, Utf16Unit);
coordinate_unit!(RopeFenwick, CharUnit);
coordinate_unit!(RopeFenwick, Utf16Unit);

coordinate_unit!(AnchoredFixedSumTreeRope, CharUnit);
coordinate_unit!(AnchoredFixedSumTreeRope, Utf16Unit);
coordinate_unit!(FixedSumTreeRope, CharUnit);
coordinate_unit!(FixedSumTreeRope, Utf16Unit);
