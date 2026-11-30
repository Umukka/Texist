//! Owned snapshot edits with independently chosen replacement text.

use std::{fmt, ops::Range};

use super::{
    AbsolutePosition, BoundsSpan, ReplaceTextError, TextEdit, TextEditBatch, TextOffset,
    TextPositionBatch, unit::TextUnit,
};

/// A validated set of edits expressed in one original document's coordinates.
///
/// Replacement text is owned by the transaction and shared by edits added
/// together as a batch. The builder checks coordinate arithmetic and overlap.
/// The model must still check document bounds, scalar boundaries, and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextTransaction<U: TextUnit> {
    contents: Box<str>,
    edits: Box<[TransactionEdit<U>]>,
}

/// Accumulates snapshot edits and validates them when built.
#[derive(Debug)]
pub struct TextTransactionBuilder<U: TextUnit> {
    contents: String,
    edits: Vec<TransactionEdit<U>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TransactionEdit<U: TextUnit> {
    base: AbsolutePosition<U>,
    offset: TextOffset<U>,
    content: Range<usize>,
    input_index: usize,
}

/// A transaction could not be built from its input edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTransactionBuildError {
    /// The signed offset puts an endpoint outside the coordinate type.
    EndpointOutOfBounds { edit: usize },
    /// Two selections overlap, or an insertion lies strictly inside a selection.
    OverlappingEdits { first: usize, second: usize },
}

impl fmt::Display for TextTransactionBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EndpointOutOfBounds { edit } => {
                write!(f, "edit {edit} has an unrepresentable endpoint")
            }
            Self::OverlappingEdits { first, second } => {
                write!(f, "edits {first} and {second} overlap")
            }
        }
    }
}

impl std::error::Error for TextTransactionBuildError {}

impl<U: TextUnit> TextTransaction<U> {
    /// Number of edits in the transaction.
    pub fn len(&self) -> usize {
        self.edits.len()
    }

    /// Whether the transaction contains no edits.
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Yield each edit and its original input index in ascending document order.
    ///
    /// Insertions at the start of a replacement come before that replacement.
    /// Insertions at the same point are yielded in input order. Reversing the
    /// iterator gives the order for applying edits to unadjusted coordinates.
    pub fn edits(
        &self,
    ) -> impl DoubleEndedIterator<Item = (usize, TextEdit<'_, AbsolutePosition<U>, U>)>
    + ExactSizeIterator
    + '_ {
        self.edits.iter().map(|edit| {
            (
                edit.input_index,
                TextEdit::new(edit.base, edit.offset, &self.contents[edit.content.clone()]),
            )
        })
    }
}

impl<U: TextUnit> Default for TextTransactionBuilder<U> {
    fn default() -> Self {
        Self::new()
    }
}

impl<U: TextUnit> TextTransactionBuilder<U> {
    pub fn new() -> Self {
        Self {
            contents: String::new(),
            edits: Vec::new(),
        }
    }

    /// Copy one edit and its replacement text into the builder.
    pub fn push(&mut self, edit: TextEdit<'_, AbsolutePosition<U>, U>) {
        let content = self.store_content(edit.content);
        self.push_edit(edit.base, edit.offset, content);
    }

    /// Append a homogeneous batch, storing its shared replacement text once.
    pub fn push_batch<B>(&mut self, batch: TextEditBatch<'_, B, U>)
    where
        B: TextPositionBatch<Member = AbsolutePosition<U>>,
    {
        let edits =
            (0..batch.positions.len()).map(|index| (batch.positions.get(index), batch.offset));
        self.push_shared(edits, batch.content);
    }

    pub(super) fn push_shared(
        &mut self,
        edits: impl IntoIterator<Item = (AbsolutePosition<U>, TextOffset<U>)>,
        content: &str,
    ) {
        let mut edits = edits.into_iter();
        let Some((base, offset)) = edits.next() else {
            return;
        };
        let content = self.store_content(content);
        self.edits.reserve(edits.size_hint().0.saturating_add(1));
        self.push_edit(base, offset, content.clone());
        for (base, offset) in edits {
            self.push_edit(base, offset, content.clone());
        }
    }

    /// Validate selections against each other and construct the transaction.
    ///
    /// Adjacent selections and insertions at their endpoints are allowed.
    /// Edit indices in errors follow input order, with batches expanded in
    /// their position order.
    pub fn build(mut self) -> Result<TextTransaction<U>, TextTransactionBuildError> {
        for edit in &self.edits {
            if edit.base.checked_shift(edit.offset).is_none() {
                return Err(TextTransactionBuildError::EndpointOutOfBounds {
                    edit: edit.input_index,
                });
            }
        }

        self.edits.sort_unstable_by_key(|edit| {
            let (start, end) = edit.bounds();
            (start, end, edit.input_index)
        });
        for pair in self.edits.windows(2) {
            let (_, first_end) = pair[0].bounds();
            let (second_start, _) = pair[1].bounds();
            if second_start < first_end {
                return Err(TextTransactionBuildError::OverlappingEdits {
                    first: pair[0].input_index,
                    second: pair[1].input_index,
                });
            }
        }

        Ok(TextTransaction {
            contents: self.contents.into_boxed_str(),
            edits: self.edits.into_boxed_slice(),
        })
    }

    fn store_content(&mut self, text: &str) -> Range<usize> {
        let start = self.contents.len();
        self.contents.push_str(text);
        start..self.contents.len()
    }

    fn push_edit(
        &mut self,
        base: AbsolutePosition<U>,
        offset: TextOffset<U>,
        content: Range<usize>,
    ) {
        self.edits.push(TransactionEdit {
            base,
            offset,
            content,
            input_index: self.edits.len(),
        });
    }
}

impl<U: TextUnit> TransactionEdit<U> {
    fn bounds(&self) -> (u32, u32) {
        let base = self.base.raw;
        let other = self
            .base
            .checked_shift(self.offset)
            .expect("validated endpoint")
            .raw;
        (base.min(other), base.max(other))
    }
}

/// Resolve all original ranges and validate every intermediate byte length
/// before beginning right-to-left mutation. The builder supplies sorted,
/// disjoint edits, so application needs neither sorting nor overlap checks.
pub(crate) fn apply_text_transaction<M, U: TextUnit>(
    model: &mut M,
    transaction: &TextTransaction<U>,
    mut size: u32,
    mut resolve: impl FnMut(&M, AbsolutePosition<U>) -> Result<u32, ReplaceTextError>,
    mut replace: impl FnMut(
        &mut M,
        BoundsSpan<AbsolutePosition<super::unit::ByteUnit>>,
        &str,
    ) -> Result<Box<str>, ReplaceTextError>,
) -> Result<Vec<Box<str>>, ReplaceTextError> {
    use super::unit::ByteUnit;

    let mut prepared = Vec::with_capacity(transaction.len());
    for (index, edit) in transaction.edits().rev() {
        let other = edit
            .base
            .checked_shift(edit.offset)
            .expect("validated endpoint");
        let first = resolve(model, edit.base)?;
        let last = if edit.offset.raw == 0 {
            first
        } else {
            resolve(model, other)?
        };
        let (start, end) = (first.min(last), first.max(last));
        let inserted =
            u32::try_from(edit.content.len()).map_err(|_| ReplaceTextError::SizeOverflow)?;
        size = (size - (end - start))
            .checked_add(inserted)
            .ok_or(ReplaceTextError::SizeOverflow)?;
        prepared.push((
            index,
            BoundsSpan::new(ByteUnit::position(start), ByteUnit::position(end)),
            edit.content,
        ));
    }

    let mut removed = vec![Box::<str>::default(); prepared.len()];
    for (index, span, content) in prepared {
        if !span.is_empty() || !content.is_empty() {
            removed[index] = replace(model, span, content)?;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PositionSliceBatch, unit::ByteUnit};

    #[test]
    fn batch_contents_share_storage_and_edits_keep_their_input_indices() {
        let positions = [ByteUnit::position(10), ByteUnit::position(2)];
        let positions = PositionSliceBatch::new(&positions);
        let transaction = {
            let text = String::from("λ");
            let mut builder = TextTransactionBuilder::new();
            builder.push_batch(TextEditBatch::new(&positions, ByteUnit::offset(0), &text));
            builder.push(TextEdit::insert(ByteUnit::position(2), "!"));
            builder.push(TextEdit::replace(
                ByteUnit::position(5),
                ByteUnit::offset(-3),
                "🙂",
            ));
            builder.build().unwrap()
        };
        let edits: Vec<_> = transaction.edits().collect();
        assert_eq!(
            edits.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            [1, 2, 3, 0]
        );
        assert_eq!(
            edits
                .iter()
                .map(|(_, edit)| edit.content)
                .collect::<Vec<_>>(),
            ["λ", "!", "🙂", "λ"]
        );
        assert_eq!(edits[0].1.content.as_ptr(), edits[3].1.content.as_ptr());
        assert_eq!(edits[2].1.offset, ByteUnit::offset(-3));
    }

    #[test]
    fn builder_rejects_overlaps_and_unrepresentable_endpoints() {
        for offset in [0, 2] {
            let mut builder = TextTransactionBuilder::new();
            builder.push(TextEdit::delete(
                ByteUnit::position(5),
                ByteUnit::offset(-4),
            ));
            builder.push(TextEdit::replace(
                ByteUnit::position(4),
                ByteUnit::offset(offset),
                "x",
            ));
            assert_eq!(
                builder.build(),
                Err(TextTransactionBuildError::OverlappingEdits {
                    first: 0,
                    second: 1
                })
            );
        }

        for (base, offset) in [(0, -1), (u32::MAX, 1)] {
            let mut builder = TextTransactionBuilder::new();
            builder.push(TextEdit::delete(
                ByteUnit::position(base),
                ByteUnit::offset(offset),
            ));
            assert_eq!(
                builder.build(),
                Err(TextTransactionBuildError::EndpointOutOfBounds { edit: 0 })
            );
        }
    }

    #[test]
    fn size_overflow_is_rejected_before_any_replacement() {
        let mut builder = TextTransactionBuilder::new();
        builder.push(TextEdit::insert(ByteUnit::position(0), "a"));
        builder.push(TextEdit::insert(ByteUnit::position(1), "b"));
        let result = apply_text_transaction(
            &mut (),
            &builder.build().unwrap(),
            u32::MAX - 1,
            |_, position| Ok(position.raw),
            |_, _, _| panic!("preflight must finish before mutation"),
        );
        assert_eq!(result, Err(ReplaceTextError::SizeOverflow));
    }
}
