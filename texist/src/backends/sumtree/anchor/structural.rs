//! Length-only segments for the adaptive anchored sum tree.

use crate::{
    backends::{BackendEditError as EditError, StructuralSegment1D},
    model::{
        AbsolutePosition, BatchStructuralOffsetEditError, BoundsSpan, Extent, PositionError,
        StructuralEdit, StructuralEditBatch, StructuralOffsetEditError, TextPosition,
        TextPositionBatch, TextSize,
        anchor::{PositionResolution, StructuralEditModel},
        unit::ByteUnit,
    },
    sumtree::{Segment, Summary},
};

use super::{AnchoredAdaptiveSumTree, SumTreeAnchorSegment};

type Position = AbsolutePosition<ByteUnit>;
type Size = TextSize<ByteUnit>;
const SEGMENT_BYTES: u32 = 2048;

/// An adaptive anchor index that stores document lengths and no text.
pub type AdaptiveSumTreeAnchor1D = AnchoredAdaptiveSumTree<StructuralSegment1D>;

impl SumTreeAnchorSegment<ByteUnit> for StructuralSegment1D {
    fn byte_at(&self, position: u32) -> Option<u32> {
        (position <= self.summary().size()).then_some(position)
    }

    fn units_at_byte(&self, byte: u32) -> Option<u32> {
        self.byte_at(byte)
    }
}

fn segments(size: u32, segment_size: u32) -> impl Iterator<Item = StructuralSegment1D> {
    (0..size.div_ceil(segment_size).max(1))
        .map(move |i| StructuralSegment1D::new((size - i * segment_size).min(segment_size)))
}

impl AdaptiveSumTreeAnchor1D {
    /// Initialize an anchor index with segments of up to 2 KiB.
    pub fn with_size(size: Size) -> Self {
        Self::from_segments(segments(size.raw, SEGMENT_BYTES))
    }

    /// Return the document's byte length.
    pub fn size(&self) -> Size {
        self.size_in()
    }

    fn replace_range(&mut self, start: u32, end: u32, inserted: Size) -> Result<(), EditError> {
        self.try_replace_with(
            BoundsSpan::new(ByteUnit::position(start), ByteUnit::position(end)),
            inserted,
            |old, range| {
                let retained = old
                    .iter()
                    .map(|segment| segment.summary().size())
                    .sum::<u32>()
                    - (range.end - range.start);
                segments(retained + inserted.raw, SEGMENT_BYTES).collect()
            },
        )
    }
}

impl Default for AdaptiveSumTreeAnchor1D {
    fn default() -> Self {
        Self::with_size(ByteUnit::size(0))
    }
}

impl<P: TextPosition> PositionResolution<Extent<P, ByteUnit>, ByteUnit> for AdaptiveSumTreeAnchor1D
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_resolve_position(&self, extent: Extent<P, ByteUnit>) -> Result<Position, PositionError> {
        let base = self.try_resolve_position(extent.base)?;
        let position = base
            .checked_shift(extent.offset)
            .ok_or(PositionError::OutOfBounds)?;
        (position.raw <= self.size().raw)
            .then_some(position)
            .ok_or(PositionError::OutOfBounds)
    }
}

impl<P: TextPosition> StructuralEditModel<P, ByteUnit> for AdaptiveSumTreeAnchor1D
where
    Self: PositionResolution<P, ByteUnit>,
{
    fn try_apply_structural_edit(
        &mut self,
        edit: StructuralEdit<P, ByteUnit>,
    ) -> Result<(), StructuralOffsetEditError> {
        let base = self.try_resolve_position(edit.base)?;
        let other = base
            .checked_shift(edit.offset)
            .ok_or(PositionError::OutOfBounds)?;
        self.replace_range(
            base.raw.min(other.raw),
            base.raw.max(other.raw),
            edit.new_size,
        )?;
        Ok(())
    }

    fn try_apply_structural_batch<B: TextPositionBatch<Member = P>>(
        &mut self,
        edit: StructuralEditBatch<'_, B, ByteUnit>,
    ) -> Result<(), BatchStructuralOffsetEditError> {
        let original_size = self.size().raw;
        let mut ranges = Vec::with_capacity(edit.positions.len() as usize);
        for i in 0..edit.positions.len() {
            let base = self.try_resolve_position(edit.positions.get(i))?;
            let other = base
                .checked_shift(edit.offset)
                .ok_or(PositionError::OutOfBounds)?;
            ranges.push((base.raw.min(other.raw), base.raw.max(other.raw)));
        }
        ranges.sort_unstable();
        let mut size = original_size;
        let mut right = original_size;
        for &(start, end) in ranges.iter().rev() {
            if end > original_size {
                return Err(EditError::OutOfBounds.into());
            }
            if end > right {
                return Err(EditError::OverlappingEdits.into());
            }
            size = (size - (end - start))
                .checked_add(edit.new_size.raw)
                .ok_or(EditError::SizeOverflow)?;
            right = start;
        }
        for (start, end) in ranges.into_iter().rev() {
            self.replace_range(start, end, edit.new_size)?;
        }
        Ok(())
    }
}
