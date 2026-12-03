//! Leaf-local editing in BST ropes.

use crate::{
    backends::AnchorBst,
    model::{
        AbsolutePosition, CursorMutAt, EditText, EditTextCursor, PositionError, ReplaceTextError,
        SeekTextCursor, TextCursor, TextEdit, TextOffset,
        unit::{ByteUnit, GraphemeUnit, TextUnit},
    },
    sumtree::{NodeIndex, Segment, SizeIn, bst::TextSegment},
};

use super::{RopeSegment1D, RopeSegment2D};

/// An opt-in cursor that retains a BST rope leaf for repeated local edits.
///
/// Edits that touch a cut or exceed the leaf's capacity use the rope's
/// ordinary edit path. A successful edit leaves the cursor after the replacement.
pub struct BstRopeMutationCursor<'a, S: TextSegment, const MAX_WEIGHT: u32 = 1024> {
    rope: &'a mut AnchorBst<S, MAX_WEIGHT>,
    leaf: NodeIndex,
    base: u32,
    byte: u32,
}

impl<S: TextSegment, const MAX_WEIGHT: u32> TextCursor
    for BstRopeMutationCursor<'_, S, MAX_WEIGHT>
{
    /// The cursor's current absolute byte coordinate.
    fn byte_position(&self) -> AbsolutePosition<ByteUnit> {
        ByteUnit::position(self.byte)
    }
}

macro_rules! rope_cursor {
    ($segment:ty) => {
        impl<U: TextUnit, const MAX_WEIGHT: u32> CursorMutAt<U> for AnchorBst<$segment, MAX_WEIGHT>
        where
            <$segment as Segment>::Summary: SizeIn<U>,
        {
            type CursorMut<'a>
                = BstRopeMutationCursor<'a, $segment, MAX_WEIGHT>
            where
                Self: 'a;

            fn cursor_mut_at(
                &mut self,
                position: AbsolutePosition<U>,
            ) -> Result<Self::CursorMut<'_>, PositionError> {
                let (leaf, base, byte) = locate(self, position, <$segment>::as_str)?;
                Ok(BstRopeMutationCursor {
                    rope: self,
                    leaf,
                    base,
                    byte,
                })
            }
        }

        impl<const MAX_WEIGHT: u32> BstRopeMutationCursor<'_, $segment, MAX_WEIGHT> {
            /// The current leaf's text and absolute starting byte coordinate.
            pub fn piece(&self) -> (&str, AbsolutePosition<ByteUnit>) {
                (
                    self.rope.bst().cursor_segment(self.leaf).as_str(),
                    ByteUnit::position(self.base),
                )
            }
        }

        impl<U: TextUnit, const MAX_WEIGHT: u32> SeekTextCursor<U>
            for BstRopeMutationCursor<'_, $segment, MAX_WEIGHT>
        where
            <$segment as Segment>::Summary: SizeIn<U>,
        {
            fn seek(&mut self, position: AbsolutePosition<U>) -> Result<(), PositionError> {
                (self.leaf, self.base, self.byte) =
                    locate(self.rope, position, <$segment>::as_str)?;
                Ok(())
            }
        }

        impl<const MAX_WEIGHT: u32> CursorMutAt<GraphemeUnit> for AnchorBst<$segment, MAX_WEIGHT> {
            type CursorMut<'a> = BstRopeMutationCursor<'a, $segment, MAX_WEIGHT> where Self: 'a;

            fn cursor_mut_at(
                &mut self,
                position: AbsolutePosition<GraphemeUnit>,
            ) -> Result<Self::CursorMut<'_>, PositionError> {
                let byte = crate::backends::grapheme::byte_at(self, position)?;
                CursorMutAt::<ByteUnit>::cursor_mut_at(self, byte)
            }
        }

        impl<const MAX_WEIGHT: u32> SeekTextCursor<GraphemeUnit> for BstRopeMutationCursor<'_, $segment, MAX_WEIGHT> {
            fn seek(&mut self, position: AbsolutePosition<GraphemeUnit>) -> Result<(), PositionError> {
                let byte = crate::backends::grapheme::byte_at(self.rope, position)?;
                SeekTextCursor::<ByteUnit>::seek(self, byte)
            }
        }

        impl<const MAX_WEIGHT: u32> EditTextCursor
            for BstRopeMutationCursor<'_, $segment, MAX_WEIGHT>
        {
            fn try_replace(
                &mut self,
                offset: TextOffset<ByteUnit>,
                text: &str,
            ) -> Result<Box<str>, ReplaceTextError> {
                let other = self
                    .byte
                    .checked_add_signed(offset.raw)
                    .ok_or(ReplaceTextError::OutOfBounds)?;
                let (start, end) = (self.byte.min(other), self.byte.max(other));
                let total = self.rope.bst().byte_len();
                if end > total {
                    return Err(ReplaceTextError::OutOfBounds);
                }
                let inserted =
                    u32::try_from(text.len()).map_err(|_| ReplaceTextError::SizeOverflow)?;
                (total - (end - start))
                    .checked_add(inserted)
                    .ok_or(ReplaceTextError::SizeOverflow)?;

                let (piece, _) = self.piece();
                let leaf_end = self.base + piece.len() as u32;
                let index = self.leaf.get();
                // A path of only left or only right branches has no cut on that side.
                let leftmost = index.is_power_of_two();
                let rightmost = index.checked_add(1).is_none_or(u32::is_power_of_two);
                if (start > self.base || (start == self.base && leftmost))
                    && (end < leaf_end || (end == leaf_end && rightmost))
                {
                    let local = start - self.base..end - self.base;
                    let removed = piece
                        .get(local.start as usize..local.end as usize)
                        .ok_or(ReplaceTextError::InvalidSplit)?;
                    let weight = piece.len() as u32 - (end - start) + inserted;
                    if weight <= MAX_WEIGHT {
                        let removed = Box::from(removed);
                        if start != end || inserted != 0 {
                            self.rope.update_cursor_leaf(self.leaf, |segment| {
                                segment.replace_text(local, text);
                            });
                        }
                        self.byte = start + inserted;
                        return Ok(removed);
                    }
                }

                let edit = TextEdit::new(self.byte_position(), offset, text);
                match EditText::try_apply_edit(self.rope, edit) {
                    Ok(removed) => {
                        self.seek(ByteUnit::position(start + inserted))
                            .expect("replacement end is a valid byte position");
                        Ok(removed)
                    }
                    Err(error) => {
                        if matches!(error, ReplaceTextError::StorageLimit) {
                            self.seek(ByteUnit::position(0))
                                .expect("document start is a valid byte position");
                        }
                        Err(error)
                    }
                }
            }
        }
    };
}

fn locate<S: TextSegment, U: TextUnit, const MAX_WEIGHT: u32>(
    rope: &AnchorBst<S, MAX_WEIGHT>,
    position: AbsolutePosition<U>,
    text: fn(&S) -> &str,
) -> Result<(NodeIndex, u32, u32), PositionError>
where
    S::Summary: SizeIn<U>,
{
    let tree = rope.bst();
    let (leaf, local, base) = tree
        .cursor_leaf::<U>(position.raw)
        .ok_or(PositionError::OutOfBounds)?;
    let local = U::try_byte_position_in(text(tree.cursor_segment(leaf)), local)
        .ok_or(PositionError::InvalidSplit)?;
    Ok((leaf, base, base + local))
}

rope_cursor!(RopeSegment1D);
rope_cursor!(RopeSegment2D);
