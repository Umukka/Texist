use std::ops::Range;

use crate::model::{AbsolutePosition, TextEdit, TextOffset, TextTransaction, unit::ByteUnit};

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

/// An edit record contains unrepresentable coordinates or overlapping edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditRecordError {
    /// An edit position cannot be represented by the model's byte coordinate.
    PositionOutOfRange { edit: usize },
    /// An edit's selected byte length cannot be represented by a signed offset.
    OffsetOutOfRange { edit: usize },
    /// An edit consumes source bytes that belong to a group to its right.
    OverlappingEdits { edit: usize, next: usize },
}

/// An applied transaction could not be converted into a replay record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionRecordError {
    /// The number of removed strings differs from the transaction's edit count.
    RemovedTextCount { expected: usize, actual: usize },
    /// A removed string's byte length differs from its original selection.
    RemovedTextLength {
        edit: usize,
        expected: usize,
        actual: usize,
    },
    /// The resulting record cannot be replayed with representable coordinates.
    Record(EditRecordError),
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
    /// Record a byte-coordinate transaction after applying it to a document.
    ///
    /// Pass the removed strings returned by the model in input order. The record
    /// preserves the transaction's application order for edits at the same position.
    pub fn from_transaction<T: AsRef<str>>(
        transaction: &TextTransaction<ByteUnit>,
        removed: &[T],
    ) -> Result<Self, TransactionRecordError> {
        if removed.len() != transaction.len() {
            return Err(TransactionRecordError::RemovedTextCount {
                expected: transaction.len(),
                actual: removed.len(),
            });
        }

        let mut builder = EditRecordBuilder::new();
        for (index, edit) in transaction.edits().rev() {
            let deleted = removed[index].as_ref();
            let expected = edit.offset.raw.unsigned_abs() as usize;
            if deleted.len() != expected {
                return Err(TransactionRecordError::RemovedTextLength {
                    edit: index,
                    expected,
                    actual: deleted.len(),
                });
            }
            let start = edit.base.raw.min(
                edit.base
                    .checked_shift(edit.offset)
                    .expect("validated endpoint")
                    .raw,
            );
            builder.add_edit(start as usize, edit.content, deleted);
        }
        builder.build().map_err(TransactionRecordError::Record)
    }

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
                at.checked_add(offset as u32)
                    .ok_or(EditRecordError::PositionOutOfRange { edit: index })?;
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
            // Inverses run in reverse order within the group. Each one
            // restores the text at the same position before the next inverse.
            let adjusted = at as i128 + prior_delta;
            for &(index, edit) in group {
                undo_at[index] = u32::try_from(adjusted)
                    .map_err(|_| EditRecordError::PositionOutOfRange { edit: index })?;
                prior_delta += edit.inserted.len() as i128 - edit.deleted.len() as i128;
            }
            start = end;
        }

        // The descending undo order is exactly the reverse of the
        // ascending (position, input index) order already computed above.
        ascending
            .into_iter()
            .rev()
            .map(|(index, edit)| {
                let inserted = &self.inserts[edit.inserted.clone()];
                let offset = i32::try_from(inserted.len())
                    .map_err(|_| EditRecordError::OffsetOutOfRange { edit: index })?;
                undo_at[index]
                    .checked_add(offset as u32)
                    .ok_or(EditRecordError::PositionOutOfRange { edit: index })?;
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

    /// Build a record after checking byte coordinates and source overlap.
    ///
    /// Same-position edits run in insertion order. Deleted text and UTF-8
    /// boundaries must be checked against the document by the caller.
    /// Use [`EditRecord::from_transaction`] to record an applied transaction.
    pub fn build(self) -> Result<EditRecord, EditRecordError> {
        let record = EditRecord {
            inserts: self.inserts.into_boxed_str(),
            edits: self.edits.into_boxed_slice(),
        };
        record.try_redo_edits()?;
        record.try_undo_edits()?;

        let mut order: Vec<_> = record.edits.iter().enumerate().collect();
        order.sort_by_key(|&(index, edit)| (edit.at, index));
        let mut groups = order.chunk_by(|a, b| a.1.at == b.1.at).peekable();
        while let Some(group) = groups.next() {
            let mut delta = 0_i128;
            for &(index, edit) in group {
                // Bytes inserted by earlier edits at this position can satisfy
                // part or all of this deletion without consuming source bytes.
                let source_end = edit.at as i128 + edit.deleted.len() as i128 - delta;
                if source_end > i128::from(u32::MAX) {
                    return Err(EditRecordError::PositionOutOfRange { edit: index });
                }
                if let Some(next) = groups.peek() {
                    let (next_index, next_edit) = next[0];
                    if source_end > next_edit.at as i128 {
                        return Err(EditRecordError::OverlappingEdits {
                            edit: index,
                            next: next_index,
                        });
                    }
                }
                delta += edit.inserted.len() as i128 - edit.deleted.len() as i128;
            }
        }
        Ok(record)
    }

    /// Build the record, panicking if its coordinates or edits are invalid.
    pub fn freeze(self) -> EditRecord {
        self.build().expect("invalid edit record")
    }
}

impl std::fmt::Display for EditRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for EditRecordError {}

impl std::fmt::Display for TransactionRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RemovedTextCount { expected, actual } => {
                write!(f, "expected {expected} removed strings, got {actual}")
            }
            Self::RemovedTextLength {
                edit,
                expected,
                actual,
            } => {
                write!(f, "edit {edit} removed {actual} bytes, expected {expected}")
            }
            Self::Record(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for TransactionRecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Record(error) => Some(error),
            _ => None,
        }
    }
}
