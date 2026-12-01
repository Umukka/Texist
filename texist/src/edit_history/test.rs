use super::{
    branching::BranchingEditHistory,
    linear::LinearEditHistory,
    record::{EditRecord, EditRecordBuilder},
};

fn record(inserted: &str) -> EditRecord {
    let mut builder = EditRecordBuilder::new();
    builder.add_edit(0, inserted, "removed");
    builder.freeze()
}

#[test]
fn edit_record_builds_ordered_redo_and_undo_edits() {
    let mut builder = EditRecordBuilder::new();
    builder.add_edit(2, "XY", "a");
    builder.add_edit(8, "!", "bc");
    let record = builder.freeze();

    let redo = record.redo_edits();
    assert_eq!(redo[0].base.raw, 8);
    assert_eq!(redo[0].offset.raw, 2);
    assert_eq!(redo[0].content, "!");
    assert_eq!(redo[1].base.raw, 2);
    assert_eq!(redo[1].offset.raw, 1);
    assert_eq!(redo[1].content, "XY");

    let undo = record.undo_edits();
    assert_eq!(undo[0].base.raw, 9);
    assert_eq!(undo[0].offset.raw, 1);
    assert_eq!(undo[0].content, "bc");
    assert_eq!(undo[1].base.raw, 2);
    assert_eq!(undo[1].offset.raw, 2);
    assert_eq!(undo[1].content, "a");
}

#[test]
fn undo_round_trips_edits_at_the_same_position() {
    let mut builder = EditRecordBuilder::new();
    builder.add_edit(0, "A", "");
    builder.add_edit(0, "BB", "");
    builder.add_edit(1, "!", "y");
    let record = builder.freeze();

    let mut text = String::from("xyz");
    for edit in record.redo_edits() {
        let start = edit.base.raw as usize;
        text.replace_range(start..start + edit.offset.raw as usize, edit.content);
    }
    assert_eq!(text, "BBAx!z");

    for edit in record.undo_edits() {
        let start = edit.base.raw as usize;
        text.replace_range(start..start + edit.offset.raw as usize, edit.content);
    }
    assert_eq!(text, "xyz");
}

#[test]
fn linear_history_moves_and_discards_redo_tail_on_new_record() {
    let mut history = LinearEditHistory::new();
    assert!(history.is_empty());
    assert!(!history.can_undo());
    assert!(!history.can_redo());

    history.record(record("first"));
    history.record(record("second"));
    assert_eq!(history.len(), 2);
    assert_eq!(history.head(), 2);

    assert_eq!(history.undo(), Some(&record("second")));
    assert_eq!(history.head(), 1);
    assert!(history.can_redo());
    assert_eq!(history.redo(), Some(&record("second")));
    assert_eq!(history.head(), 2);
    assert!(history.redo().is_none());

    assert_eq!(history.undo(), Some(&record("second")));
    history.record(record("replacement"));
    assert_eq!(history.len(), 2);
    assert_eq!(history.head(), 2);
    assert!(!history.can_redo());
    assert_eq!(history.records()[1], record("replacement"));
}

#[test]
fn branching_history_keeps_root_continuations_and_selects_a_branch() {
    let mut history = BranchingEditHistory::new();
    assert!(history.is_empty());
    assert_eq!(history.redo_choice_count(), 0);

    history.record(record("first"));
    assert_eq!(history.redo_choice_count(), 0);

    assert_eq!(history.undo(), Some(&record("first")));
    history.record(record("second"));
    assert_eq!(history.len(), 2);

    assert_eq!(history.undo(), Some(&record("second")));
    assert_eq!(history.redo_choice_count(), 2);

    assert!(history.redo(usize::MAX).is_none());
    assert_eq!(history.redo(0), Some(&record("first")));
    assert_eq!(history.redo_choice_count(), 0);
    assert!(history.redo(0).is_none());
}

#[test]
fn branching_history_preserves_sibling_continuations_and_undo_all() {
    let mut history = BranchingEditHistory::new();
    history.record(record("root child"));
    history.record(record("child"));

    assert_eq!(history.undo(), Some(&record("child")));
    assert_eq!(history.undo(), Some(&record("root child")));
    history.record(record("sibling"));

    assert_eq!(history.undo(), Some(&record("sibling")));
    assert_eq!(history.redo_choice_count(), 2);
    assert_eq!(history.redo(1), Some(&record("sibling")));
    assert_eq!(history.redo_choice_count(), 0);
    assert!(history.redo(0).is_none());

    let undone = history.undo_all();
    assert_eq!(undone.len(), 1);
    assert_eq!(undone[0], &record("sibling"));
    drop(undone);
    assert_eq!(history.redo_choice_count(), 2);
    assert_eq!(history.redo(0), Some(&record("root child")));
    assert_eq!(history.redo_choice_count(), 1);
}
