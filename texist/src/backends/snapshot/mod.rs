//! Text snapshot wrappers over the ordinary rope backends.

use std::{
    io::{self, Read, Write},
    ops::Range,
};

use super::{
    AdaptiveSumTreeRope1D, AdaptiveSumTreeRope2D, AnchoredAdaptiveSumTreeRope1D,
    AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope1D, AnchoredFixedSumTreeRope2D,
    AnchoredRopeFenwick1D, AnchoredRopeFenwick2D, FixedSumTreeRope1D, RopeBst1D, RopeBst2D,
    RopeFenwick1D, RopeFenwick2D, TextMetadata,
};

pub(in crate::backends) mod text;
pub use text::TextSnapshot;

use crate::{
    model::{
        AbsolutePosition, AnchorCreationError, BatchTextEditError, BoundsSpan, DestroyAnchorError,
        EditText, LoadFromReader, PositionError, PositionResolution, PositionSliceBatch,
        ReadTextSpan, ReplaceTextError, TextEdit, TextEditBatch, TextLength, TextOffset,
        TextPosition, TextPositionBatch, TextSize, TextTransaction, WriteText,
        anchor::{
            AnchorAffinity, AnchorDeleteBehaviour, AnchorModel, BatchCreateAnchors, CreateAnchor,
            DestroyAnchor, MoveAnchorBy, MoveAnchorByError, MoveAnchorTo, MoveAnchorToError,
        },
        unit::{ByteUnit, TextUnit},
    },
    sumtree::SizeIn,
};

fn source_bytes<U: TextUnit>(
    snapshot: &TextSnapshot,
    edit: &TextEdit<'_, AbsolutePosition<U>, U>,
) -> Result<Range<u32>, ReplaceTextError>
where
    TextMetadata: SizeIn<U>,
{
    let end = edit
        .base
        .checked_shift(edit.offset)
        .ok_or(ReplaceTextError::OutOfBounds)?;
    let first = snapshot.byte_at(edit.base)?;
    let last = if edit.offset.raw == 0 {
        first
    } else {
        snapshot.byte_at(end)?
    };
    Ok(first.min(last)..first.max(last))
}

// Standalone Adaptive SumTree can resolve a byte base into every supported
// unit. The other ropes accept absolute bases directly in the edit's unit.
macro_rules! live_base {
    (bytes, $base:expr, $offset:expr, $range:expr) => {
        ByteUnit::position(if $offset.raw < 0 {
            $range.end
        } else {
            $range.start
        })
    };
    (native, $base:expr, $offset:expr, $range:expr) => {
        $base
    };
}

macro_rules! snapshot_rope {
    ($wrapper:ident, $rope:ty, $unit:ident, $base_unit:ty, $base_kind:ident) => {
        #[doc = concat!("Opt-in, text-only snapshots of [`", stringify!($rope), "`].")]
        pub struct $wrapper {
            rope: $rope,
            text: TextSnapshot,
        }

        impl $wrapper {
            /// Construct a wrapper from UTF-8 text.
            pub fn from_text(text: impl Into<String>) -> Self {
                Self::from_rope(<$rope>::from_text(text))
            }

            /// Take ownership of an ordinary rope and capture its text.
            pub fn from_rope(rope: $rope) -> Self {
                let text = TextSnapshot::from_rope_text(&rope);
                Self { rope, text }
            }

            /// Capture the current text in constant time.
            pub fn snapshot(&self) -> TextSnapshot {
                self.text.clone()
            }

            /// Borrow the live rope for queries.
            pub fn as_rope(&self) -> &$rope {
                &self.rope
            }

            /// Recover the live rope while keeping existing snapshots valid.
            pub fn into_rope(self) -> $rope {
                self.rope
            }

            fn refresh_after_storage_limit(&mut self) {
                self.text = TextSnapshot::from_rope_text(&self.rope);
            }
        }

        impl crate::backends::query::QueryChunks for $wrapper {
            fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
                crate::backends::query::QueryChunks::raw_query_chunks(&self.rope, start)
            }
        }

        impl LoadFromReader for $wrapper {
            fn try_from_reader(reader: impl Read) -> io::Result<Self> {
                <$rope>::try_from_reader(reader).map(Self::from_rope)
            }
        }

        impl WriteText for $wrapper {
            fn try_write_to(&self, writer: impl Write) -> io::Result<()> {
                self.rope.try_write_to(writer)
            }
        }

        impl<P: TextPosition, U: TextUnit> PositionResolution<P, U> for $wrapper
        where
            $rope: PositionResolution<P, U>,
        {
            fn try_resolve_position(&self, pos: P) -> Result<AbsolutePosition<U>, PositionError> {
                self.rope.try_resolve_position(pos)
            }
        }

        impl<U: TextUnit> TextLength<U> for $wrapper
        where
            $rope: TextLength<U>,
        {
            fn size_in(&self) -> TextSize<U> {
                TextLength::<U>::size_in(&self.rope)
            }
        }

        impl<P: TextPosition, U: TextUnit> crate::model::ReadTextPosition<P, U> for $wrapper
        where
            $rope: crate::model::ReadTextPosition<P, U>,
        {
            fn try_read_position(&self, pos: P) -> Result<U, PositionError> {
                self.rope.try_read_position(pos)
            }
        }

        impl<S> ReadTextSpan<S> for $wrapper
        where
            $rope: ReadTextSpan<S>,
        {
            fn try_read_span_into(&self, span: S, out: &mut String) -> Result<(), PositionError> {
                self.rope.try_read_span_into(span, out)
            }
        }

        impl crate::backends::ReplaceByteSpan for $wrapper {
            fn replace_byte_span(
                &mut self,
                bounds: BoundsSpan<AbsolutePosition<ByteUnit>>,
                content: &str,
            ) -> Result<Box<str>, ReplaceTextError> {
                let bytes = bounds.start.raw..bounds.end.raw;
                let result = crate::backends::ReplaceByteSpan::replace_byte_span(
                    &mut self.rope, bounds, content,
                );
                match &result {
                    Ok(_) => self.text.replace_bytes(bytes, content),
                    Err(ReplaceTextError::StorageLimit) => self.refresh_after_storage_limit(),
                    Err(_) => {}
                }
                result
            }
        }

        impl<$unit: TextUnit> EditText<$unit> for $wrapper
        where
            TextMetadata: SizeIn<$unit>,
            $rope: EditText<$unit>
                + PositionResolution<AbsolutePosition<$base_unit>, $unit>
                + ReadTextSpan<BoundsSpan<AbsolutePosition<$unit>>>,
        {
            fn try_apply_edit<P: TextPosition>(
                &mut self,
                edit: TextEdit<'_, P, $unit>,
            ) -> Result<Box<str>, ReplaceTextError>
            where
                Self: PositionResolution<P, $unit>,
            {
                let edit = TextEdit::new(
                    self.try_resolve_position(edit.base)?,
                    edit.offset,
                    edit.content,
                );
                let bytes = source_bytes(&self.text, &edit)?;
                let base = live_base!($base_kind, edit.base, edit.offset, bytes);
                let result = EditText::<$unit>::try_apply_edit(
                    &mut self.rope,
                    TextEdit::new(base, edit.offset, edit.content),
                );
                match &result {
                    Ok(_) => self.text.replace_bytes(bytes, edit.content),
                    Err(ReplaceTextError::StorageLimit) => self.refresh_after_storage_limit(),
                    Err(_) => {}
                }
                result
            }

            fn try_apply_batch<B: TextPositionBatch>(
                &mut self,
                batch: TextEditBatch<'_, B, $unit>,
            ) -> Result<Vec<Box<str>>, BatchTextEditError>
            where
                Self: PositionResolution<B::Member, $unit>,
            {
                let count = batch.positions.len() as usize;
                let mut positions = Vec::with_capacity(count);
                let mut ranges = Vec::with_capacity(count);
                for i in 0..batch.positions.len() {
                    let base = self
                        .try_resolve_position(batch.positions.get(i))
                        .map_err(|error| BatchTextEditError::Edit(error.into()))?;
                    let edit = TextEdit::new(base, batch.offset, batch.content);
                    let bytes =
                        source_bytes(&self.text, &edit).map_err(BatchTextEditError::Edit)?;
                    positions.push(live_base!($base_kind, base, batch.offset, bytes));
                    ranges.push(bytes);
                }
                let positions = PositionSliceBatch::new(&positions);
                let result = EditText::<$unit>::try_apply_batch(
                    &mut self.rope,
                    TextEditBatch::new(&positions, batch.offset, batch.content),
                );
                match &result {
                    Ok(_) => {
                        ranges.sort_unstable_by_key(|range| (range.start, range.end));
                        for range in ranges.into_iter().rev() {
                            self.text.replace_bytes(range, batch.content);
                        }
                    }
                    Err(BatchTextEditError::Edit(ReplaceTextError::StorageLimit)) => {
                        self.refresh_after_storage_limit();
                    }
                    Err(_) => {}
                }
                result
            }

            fn try_apply_transaction(
                &mut self,
                transaction: &TextTransaction<$unit>,
            ) -> Result<Vec<Box<str>>, ReplaceTextError> {
                let mut edits = Vec::with_capacity(transaction.len());
                for (_, edit) in transaction.edits().rev() {
                    edits.push((source_bytes(&self.text, &edit)?, edit.content));
                }
                let result = self.rope.try_apply_transaction(transaction);
                match &result {
                    Ok(_) => {
                        for (range, content) in edits {
                            self.text.replace_bytes(range, content);
                        }
                    }
                    Err(ReplaceTextError::StorageLimit) => self.refresh_after_storage_limit(),
                    Err(_) => {}
                }
                result
            }
        }
    };
}

snapshot_rope!(
    SnapshotAdaptiveSumTreeRope1D,
    AdaptiveSumTreeRope1D,
    U,
    ByteUnit,
    bytes
);
snapshot_rope!(
    SnapshotAdaptiveSumTreeRope2D,
    AdaptiveSumTreeRope2D,
    U,
    ByteUnit,
    bytes
);
snapshot_rope!(SnapshotFixedSumTreeRope1D, FixedSumTreeRope1D, U, U, native);
snapshot_rope!(SnapshotRopeFenwick1D, RopeFenwick1D, U, U, native);
snapshot_rope!(SnapshotRopeFenwick2D, RopeFenwick2D, U, U, native);
snapshot_rope!(SnapshotRopeBst1D, RopeBst1D, U, U, native);
snapshot_rope!(SnapshotRopeBst2D, RopeBst2D, U, U, native);
snapshot_rope!(
    SnapshotAnchoredAdaptiveSumTreeRope1D,
    AnchoredAdaptiveSumTreeRope1D,
    U,
    U,
    native
);
snapshot_rope!(
    SnapshotAnchoredAdaptiveSumTreeRope2D,
    AnchoredAdaptiveSumTreeRope2D,
    U,
    U,
    native
);
snapshot_rope!(
    SnapshotAnchoredFixedSumTreeRope1D,
    AnchoredFixedSumTreeRope1D,
    U,
    U,
    native
);
snapshot_rope!(
    SnapshotAnchoredFixedSumTreeRope2D,
    AnchoredFixedSumTreeRope2D,
    U,
    U,
    native
);
snapshot_rope!(
    SnapshotAnchoredRopeFenwick1D,
    AnchoredRopeFenwick1D,
    U,
    U,
    native
);
snapshot_rope!(
    SnapshotAnchoredRopeFenwick2D,
    AnchoredRopeFenwick2D,
    U,
    U,
    native
);

macro_rules! live_anchors {
    ($wrapper:ty, $rope:ty, movable) => {
        live_anchors!($wrapper, $rope);

        impl<P: TextPosition> MoveAnchorTo<P> for $wrapper
        where
            $rope: MoveAnchorTo<P>,
        {
            fn try_move_anchor_to(
                &mut self,
                handle: Self::Anchor,
                target: P,
            ) -> Result<(), MoveAnchorToError> {
                self.rope.try_move_anchor_to(handle, target)
            }
        }

        impl<U: TextUnit> MoveAnchorBy<U> for $wrapper
        where
            $rope: MoveAnchorBy<U>,
        {
            fn try_move_anchor_by(
                &mut self,
                handle: Self::Anchor,
                offset: TextOffset<U>,
            ) -> Result<(), MoveAnchorByError> {
                self.rope.try_move_anchor_by(handle, offset)
            }
        }
    };
    ($wrapper:ty, $rope:ty) => {
        impl AnchorModel for $wrapper {
            type Anchor = <$rope as AnchorModel>::Anchor;
            type CoincidentAnchors = <$rope as AnchorModel>::CoincidentAnchors;
        }

        impl<P: TextPosition> CreateAnchor<P> for $wrapper
        where
            $rope: CreateAnchor<P>,
        {
            fn try_create_anchor(
                &mut self,
                pos: P,
                affinity: AnchorAffinity,
                delete_behaviour: AnchorDeleteBehaviour,
            ) -> Result<Self::Anchor, AnchorCreationError> {
                CreateAnchor::try_create_anchor(&mut self.rope, pos, affinity, delete_behaviour)
            }
        }

        impl<B: TextPositionBatch> BatchCreateAnchors<B> for $wrapper
        where
            $rope: BatchCreateAnchors<B>,
        {
            fn try_batch_create_anchors(
                &mut self,
                batch: &B,
                out: &mut [Self::Anchor],
                affinity: AnchorAffinity,
                delete_behaviour: AnchorDeleteBehaviour,
            ) -> Result<(), crate::model::BatchAnchorCreationError> {
                BatchCreateAnchors::try_batch_create_anchors(
                    &mut self.rope,
                    batch,
                    out,
                    affinity,
                    delete_behaviour,
                )
            }
        }

        impl DestroyAnchor for $wrapper {
            fn try_destroy_anchor(
                &mut self,
                anchor: Self::Anchor,
            ) -> Result<(), DestroyAnchorError> {
                DestroyAnchor::try_destroy_anchor(&mut self.rope, anchor)
            }
        }
    };
}

live_anchors!(SnapshotRopeBst1D, RopeBst1D);
live_anchors!(SnapshotRopeBst2D, RopeBst2D);
live_anchors!(
    SnapshotAnchoredAdaptiveSumTreeRope1D,
    AnchoredAdaptiveSumTreeRope1D,
    movable
);
live_anchors!(
    SnapshotAnchoredAdaptiveSumTreeRope2D,
    AnchoredAdaptiveSumTreeRope2D,
    movable
);
live_anchors!(
    SnapshotAnchoredFixedSumTreeRope1D,
    AnchoredFixedSumTreeRope1D,
    movable
);
live_anchors!(
    SnapshotAnchoredFixedSumTreeRope2D,
    AnchoredFixedSumTreeRope2D,
    movable
);
live_anchors!(
    SnapshotAnchoredRopeFenwick1D,
    AnchoredRopeFenwick1D,
    movable
);
live_anchors!(
    SnapshotAnchoredRopeFenwick2D,
    AnchoredRopeFenwick2D,
    movable
);
