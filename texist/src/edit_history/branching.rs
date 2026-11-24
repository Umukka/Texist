use crate::edit_history::record::EditRecord;
use std::num::NonZeroUsize;
use unyk::collections::{SlabPool, SmallVec};

/// An edit history that retains multiple continuations from earlier states.
///
/// Undo moves to a node's parent. Recording always creates a new child and
/// preserves existing continuations, so the history branches instead of
/// discarding redo paths. Nodes and their nonzero pool indices are private;
/// callers select redo branches by index in [`Self::redo_choices`].
#[derive(Default)]
pub struct BranchingEditHistory {
    nodes: SlabPool<EditNode>,
    /// `None` represents the initial state.
    head: Option<NonZeroUsize>,
}

/// One state in a branching edit history graph.
#[derive(Debug)]
struct EditNode {
    record: EditRecord,
    next: SmallVec<NonZeroUsize, 2>,
    prev: Option<NonZeroUsize>,
}

impl BranchingEditHistory {
    /// Create an empty branching history at its initial state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the number of recorded edit nodes.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Return whether no edit nodes have been recorded.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Return the number of redo choices from the current state.
    ///
    /// The initial state's choices are found by scanning the nodes because it
    /// has no node of its own to store child links.
    pub fn redo_choice_count(&self) -> usize {
        match self.head {
            None => self
                .nodes
                .iter()
                .filter(|(_, node)| node.prev.is_none())
                .count(),
            Some(head) => self.nodes.get_strict(head.get()).next.len(),
        }
    }

    /// Record an edit from the current state, preserving any other branches.
    pub fn record(&mut self, record: EditRecord) {
        let parent = self.head;
        let id = NonZeroUsize::new(self.nodes.acquire(EditNode {
            record,
            next: SmallVec::new(),
            prev: parent,
        }))
        .expect("SlabPool returned a zero handle");
        if let Some(parent) = parent {
            self.nodes.get_mut_strict(parent.get()).next.push(id);
        }
        self.head = Some(id);
    }

    /// Move to the parent state and return the record to undo.
    pub fn undo(&mut self) -> Option<&EditRecord> {
        let id = self.head?;
        self.head = self.nodes.get_strict(id.get()).prev;
        Some(&self.nodes.get_strict(id.get()).record)
    }

    /// Follow the redo choice at `index` and return its record.
    ///
    /// Choice indices range from zero to [`Self::redo_choice_count`), in pool
    /// order at the initial state and insertion order at other states. Returns
    /// `None` if the index is out of range.
    pub fn redo(&mut self, index: usize) -> Option<&EditRecord> {
        let id = match self.head {
            None => self
                .nodes
                .iter()
                .filter_map(|(id, node)| {
                    node.prev
                        .is_none()
                        .then(|| NonZeroUsize::new(id).expect("SlabPool returned a zero handle"))
                })
                .nth(index)?,
            Some(head) => *self.nodes.get_strict(head.get()).next.get(index)?,
        };
        self.head = Some(id);
        Some(&self.nodes.get_strict(id.get()).record)
    }

    /// Move to the initial state and return records to undo, newest first.
    pub fn undo_all(&mut self) -> Vec<&EditRecord> {
        let mut ids = Vec::new();
        let mut cursor = self.head;
        while let Some(id) = cursor {
            ids.push(id);
            cursor = self.nodes.get_strict(id.get()).prev;
        }
        self.head = None;
        ids.into_iter()
            .map(|id| &self.nodes.get_strict(id.get()).record)
            .collect()
    }

    /// Remove every edit node and return to the initial state.
    pub fn clear(&mut self) {
        *self = Self::new();
    }
}
