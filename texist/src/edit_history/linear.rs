use crate::edit_history::record::EditRecord;
use std::num::NonZeroUsize;

/// A linear edit history with one current position in its record sequence.
///
/// `head` is the number of records currently applied. Recording after an undo
/// drops the unapplied tail before appending the new record.
#[derive(Debug, Default)]
pub struct LinearEditHistory {
    records: Vec<EditRecord>,
    head: Option<NonZeroUsize>,
}

impl LinearEditHistory {
    /// Create an empty history.
    pub const fn new() -> Self {
        Self {
            records: Vec::new(),
            head: None,
        }
    }

    /// Return the number of records, including any records available to redo.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Return whether the history contains no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Return the number of records currently applied.
    pub fn head(&self) -> usize {
        self.head.map_or(0, NonZeroUsize::get)
    }

    /// Return whether an earlier record can be undone.
    pub fn can_undo(&self) -> bool {
        self.head.is_some()
    }

    /// Return whether a later record can be redone.
    pub fn can_redo(&self) -> bool {
        self.head() < self.records.len()
    }

    /// Return all stored records in chronological order.
    pub fn records(&self) -> &[EditRecord] {
        &self.records
    }

    /// Add a record, discarding the redo tail if the history was undone.
    pub fn record(&mut self, record: EditRecord) {
        self.records.truncate(self.head());
        self.records.push(record);
        self.head = NonZeroUsize::new(self.records.len());
    }

    /// Move the history one record backward and return the record to undo.
    pub fn undo(&mut self) -> Option<&EditRecord> {
        let next = self.head?.get() - 1;
        self.head = NonZeroUsize::new(next);
        self.records.get(next)
    }

    /// Return the next record to redo and move the history forward.
    pub fn redo(&mut self) -> Option<&EditRecord> {
        let next = self.head();
        let record = self.records.get(next)?;
        self.head = NonZeroUsize::new(next + 1);
        Some(record)
    }

    /// Remove all records and return to the initial history position.
    pub fn clear(&mut self) {
        self.records.clear();
        self.head = None;
    }
}
