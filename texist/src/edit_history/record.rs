use std::ops::Range;

use crate::model::{AbsolutePosition, TextEdit, TextOffset, unit::ByteUnit};

/// A group of replacements whose positions refer to one pre-edit document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRecord {
    inserts: Box<str>,
    edits: Box<[RecordEdit]>,
}

/// Incrementally assembles the inserted text and edits for an [`EditRecord`].
#[derive(Debug, Default)]
pub struct EditRecordBuilder {
    inserts: String,
    edits: Vec<RecordEdit>,
}

/// Private storage for one replacement in an [`EditRecord`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordEdit {
    at: usize,
    inserted: Range<usize>,
    deleted: Box<str>,
}

/// An edit could not be represented by the byte-coordinate edit API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditRecordError {
    /// An edit position cannot be represented by the model's byte coordinate.
    PositionOutOfRange { edit: usize },
    /// An edit's selected byte length cannot be represented by a signed offset.
    OffsetOutOfRange { edit: usize },
}

impl RecordEdit {
    fn new(at: usize, inserted: Range<usize>, deleted: impl Into<Box<str>>) -> Self {
        Self {
            at,
            inserted,
            deleted: deleted.into(),
        }
    }
}

impl EditRecord {
    /// Build the byte-coordinate edits that reapply this record.
    ///
    /// All stored positions refer to the document before the record. Edits are
    /// returned from right to left so earlier edits cannot shift later positions.
    /// For edits at the same position, stored order is preserved.
    pub fn try_redo_edits(
        &self,
    ) -> Result<Vec<TextEdit<'_, AbsolutePosition<ByteUnit>, ByteUnit>>, EditRecordError> {
        let mut order: Vec<_> = self.edits.iter().enumerate().collect();
        order.sort_by(|(left_index, left), (right_index, right)| {
            right.at.cmp(&left.at).then(left_index.cmp(right_index))
        });

        order
            .into_iter()
            .map(|(index, edit)| {
                let at = u32::try_from(edit.at)
                    .map_err(|_| EditRecordError::PositionOutOfRange { edit: index })?;
                let offset = i32::try_from(edit.deleted.len())
                    .map_err(|_| EditRecordError::OffsetOutOfRange { edit: index })?;
                let content = &self.inserts[edit.inserted.clone()];
                Ok(TextEdit::new(
                    AbsolutePosition::new(at),
                    TextOffset::new(offset),
                    content,
                ))
            })
            .collect()
    }

    /// Build the byte-coordinate edits that undo this record.
    ///
    /// Positions are adjusted for the size changes from edits to their left.
    /// The result is ordered right to left, reversing stored order for edits at
    /// the same position.
    pub fn try_undo_edits(
        &self,
    ) -> Result<Vec<TextEdit<'_, AbsolutePosition<ByteUnit>, ByteUnit>>, EditRecordError> {
        let mut ascending: Vec<_> = self.edits.iter().enumerate().collect();
        ascending.sort_by(|(left_index, left), (right_index, right)| {
            left.at.cmp(&right.at).then(left_index.cmp(right_index))
        });

        let mut undo_at = vec![0_u32; self.edits.len()];
        let mut start = 0;
        let mut prior_delta = 0_i128;
        while start < ascending.len() {
            let at = ascending[start].1.at;
            let mut end = start + 1;
            while end < ascending.len() && ascending[end].1.at == at {
                end += 1;
            }

            let group = &ascending[start..end];
            let mut suffix_delta = 0_i128;
            for &(index, edit) in group.iter().rev() {
                let adjusted = at as i128 + prior_delta + suffix_delta;
                undo_at[index] = u32::try_from(adjusted)
                    .map_err(|_| EditRecordError::PositionOutOfRange { edit: index })?;
                suffix_delta += edit.inserted.len() as i128 - edit.deleted.len() as i128;
            }
            prior_delta += suffix_delta;
            start = end;
        }

        let mut order: Vec<_> = self.edits.iter().enumerate().collect();
        order.sort_by(|(left_index, left), (right_index, right)| {
            right.at.cmp(&left.at).then(right_index.cmp(left_index))
        });

        order
            .into_iter()
            .map(|(index, edit)| {
                let inserted = &self.inserts[edit.inserted.clone()];
                let offset = i32::try_from(inserted.len())
                    .map_err(|_| EditRecordError::OffsetOutOfRange { edit: index })?;
                Ok(TextEdit::new(
                    AbsolutePosition::new(undo_at[index]),
                    TextOffset::new(offset),
                    &edit.deleted,
                ))
            })
            .collect()
    }

    /// Build edits that reapply this record, panicking if byte coordinates do
    /// not fit the text model's position and offset types.
    #[inline(always)]
    pub fn redo_edits(&self) -> Vec<TextEdit<'_, AbsolutePosition<ByteUnit>, ByteUnit>> {
        self.try_redo_edits()
            .expect("edit record cannot be represented as byte-coordinate edits")
    }

    /// Build edits that undo this record, panicking if adjusted byte coordinates
    /// do not fit the text model's position and offset types.
    #[inline(always)]
    pub fn undo_edits(&self) -> Vec<TextEdit<'_, AbsolutePosition<ByteUnit>, ByteUnit>> {
        self.try_undo_edits()
            .expect("edit record cannot be represented as byte-coordinate edits")
    }
}

impl EditRecordBuilder {
    /// Start an empty edit record.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one edit and append its inserted text to the record's shared storage.
    pub fn add_edit(
        &mut self,
        at: usize,
        inserted: &str,
        deleted: impl Into<Box<str>>,
    ) -> &mut Self {
        let start = self.inserts.len();
        self.inserts.push_str(inserted);
        let end = self.inserts.len();
        self.edits.push(RecordEdit::new(at, start..end, deleted));
        self
    }

    /// Add a batch whose edits share the same inserted text.
    ///
    /// Each item supplies the edit's pre-record byte position and its deleted
    /// text. The inserted text is stored once, and all batch edits refer to it.
    pub fn add_batch_edit<I, D>(&mut self, edits: I, inserted: &str) -> &mut Self
    where
        I: IntoIterator<Item = (usize, D)>,
        D: Into<Box<str>>,
    {
        let mut edits = edits.into_iter().peekable();
        if edits.peek().is_none() {
            return self;
        }

        let start = self.inserts.len();
        self.inserts.push_str(inserted);
        let inserted_range = start..self.inserts.len();
        for (at, deleted) in edits {
            self.edits
                .push(RecordEdit::new(at, inserted_range.clone(), deleted));
        }
        self
    }

    /// Finish assembling a record.
    pub fn freeze(self) -> EditRecord {
        EditRecord {
            inserts: self.inserts.into_boxed_str(),
            edits: self.edits.into_boxed_slice(),
        }
    }
}

impl std::fmt::Display for EditRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for EditRecordError {}
