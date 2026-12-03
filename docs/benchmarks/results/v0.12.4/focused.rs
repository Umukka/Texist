// Standalone benchmark example. See results.md for build instructions.
use std::{hint::black_box, time::Instant};
use texist::{
    backends::AdaptiveSumTreeRope2D as Rope,
    edit_history::record::{EditRecord, EditRecordBuilder},
    model::{
        AbsolutePosition, BoundsSpan, EditText, MatchSpan, Pattern, ReadTextSpan, TextEdit,
        TextQuery, TextTransaction, TextTransactionBuilder, unit::ByteUnit,
    },
};

fn span(from: u32, to: u32) -> MatchSpan {
    BoundsSpan::new(ByteUnit::position(from), ByteUnit::position(to))
}

fn measure(name: &str, batch: usize, mut run: impl FnMut()) {
    let mut samples = Vec::new();
    for sample in 0..11 {
        let start = Instant::now();
        for _ in 0..batch {
            run();
        }
        let ns = start.elapsed().as_nanos() as f64 / batch as f64;
        if sample >= 2 {
            samples.push(ns);
        }
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{name},{batch},{},{:.1},{:.1},{:.1}",
        samples.len(),
        samples[0],
        samples[4],
        samples[8]
    );
}

fn regex_cases() {
    let size = 20_000;
    let rope = Rope::from_text("a".repeat(size as usize));
    for (name, whole, expected) in [
        ("regex_overlap", false, span(size - 1, size)),
        ("regex_overlap_whole_word", true, span(0, size)),
    ] {
        let pattern = Pattern::new("a+", true, whole, true);
        assert_eq!(rope.find_last(span(0, size), pattern), Some(expected));
        measure(name, 1, || {
            black_box(rope.find_last(black_box(span(0, size)), black_box(pattern)));
        });
    }

    let text = format!("{} xz", "a ".repeat(1024));
    let range = span(0, text.len() as u32);
    let rope = Rope::from_text(text);
    let pattern = Pattern::new("a .*x", true, true, true);
    assert_eq!(rope.find_last(range.clone(), pattern), None);
    measure("regex_whole_word_rejected_ends", 1, || {
        black_box(rope.find_last(black_box(range.clone()), black_box(pattern)));
    });
}

fn word_cases() {
    for (name, segment, repetitions) in [
        ("word_lines", "let x = hello;\n", 72_000),
        ("word_single_line", "let x = hello; ", 72_000),
        ("word_no_ascii_break", "カタカナ العربية ", 40_000),
        ("word_minified", r#"{"x":123},"#, 108_000),
    ] {
        let prefix = segment.repeat(repetitions);
        let suffix = segment.repeat(repetitions / 16);
        let start = prefix.len() as u32 + 1;
        let range = span(start, start + 6);
        let rope = Rope::from_text(format!("{prefix}\ttarget\t{suffix}"));
        let pattern = Pattern::new("target", true, true, false);
        assert_eq!(rope.find_first(range.clone(), pattern), Some(range.clone()));
        measure(name, 21, || {
            black_box(rope.find_first(black_box(range.clone()), black_box(pattern)));
        });
    }
}

fn setup_history(groups: u32) -> (Rope, TextTransaction<ByteUnit>, Vec<Box<str>>) {
    let mut builder = TextTransactionBuilder::new();
    for i in 0..groups {
        let at = i * 2;
        builder.push(TextEdit::insert(ByteUnit::position(at), "X"));
        builder.push(TextEdit::replace(
            ByteUnit::position(at + 1),
            ByteUnit::offset(-1),
            "Y",
        ));
    }
    let transaction = builder.build().unwrap();
    let mut rope = Rope::from_text("ab".repeat(groups as usize));
    let removed = rope.apply_transaction(&transaction);
    (rope, transaction, removed)
}

fn manual<'a>(
    edits: impl Iterator<Item = (usize, TextEdit<'a, AbsolutePosition<ByteUnit>, ByteUnit>)>,
    removed: &[Box<str>],
) -> EditRecord {
    let mut builder = EditRecordBuilder::new();
    for (index, edit) in edits {
        let start = edit.base.min(edit.base.checked_shift(edit.offset).unwrap());
        builder.add_edit(start.raw as usize, edit.content, removed[index].as_ref());
    }
    builder.build().unwrap()
}

fn history_cases(mode: &str) {
    let (mut rope, transaction, removed) = setup_history(1);
    let record = manual(transaction.edits().rev(), &removed);
    for edit in record.undo_edits() {
        rope.apply_edit(edit);
    }
    for edit in manual(transaction.edits(), &removed).redo_edits() {
        rope.apply_edit(edit);
    }
    assert_eq!(rope.read_span(span(0, 3)), "Yab");

    if mode == "fixed" {
        let (mut rope, transaction, removed) = setup_history(1);
        let record = EditRecord::from_transaction(&transaction, &removed).unwrap();
        for edit in record.undo_edits() {
            rope.apply_edit(edit);
        }
        assert_eq!(rope.read_span(span(0, 2)), "ab");
        for edit in record.redo_edits() {
            rope.apply_edit(edit);
        }
        assert_eq!(rope.read_span(span(0, 3)), "XYb");
    }

    let (mut rope, transaction, removed) = setup_history(1024);
    let build_record = || {
        if mode == "fixed" {
            EditRecord::from_transaction(black_box(&transaction), black_box(&removed)).unwrap()
        } else {
            manual(black_box(&transaction).edits().rev(), black_box(&removed))
        }
    };
    measure("history_record_2048_edits", 21, || {
        black_box(build_record());
    });

    let record = build_record();
    measure("history_undo_redo_2048_edits", 7, || {
        for edit in black_box(&record).undo_edits() {
            black_box(rope.apply_edit(edit));
        }
        for edit in black_box(&record).redo_edits() {
            black_box(rope.apply_edit(edit));
        }
    });
    assert_eq!(rope.read_span(span(0, 3072)), "XYb".repeat(1024));
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap();
    println!("case,operations_per_sample,samples,min_ns,median_ns,max_ns");
    regex_cases();
    if args.next().as_deref() == Some("regex-only") {
        return;
    }
    word_cases();
    history_cases(&mode);
}
