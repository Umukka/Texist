use texist::{
    backends::AdaptiveSumTreeRope2D,
    model::{TextLineCount, VisitTextLines},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rope = AdaptiveSumTreeRope2D::from_text("header\n🙂 first\nsecond\n");
    let mut text = String::new();
    let mut line_ranges = Vec::new();

    let first_visible_row = 1;
    let end = (first_visible_row + 3).min(rope.line_count());
    rope.try_read_lines_into(first_visible_row..end, &mut text, &mut line_ranges)?;

    let lines: Vec<&str> = line_ranges
        .iter()
        .map(|range| &text[range.clone()])
        .collect();
    assert_eq!(lines, ["🙂 first", "second", ""]);
    for (row, line) in (first_visible_row..end).zip(lines) {
        println!("{:>3} | {line}", row + 1);
    }

    // Clear the outputs before filling them for the next frame.
    text.clear();
    line_ranges.clear();
    Ok(())
}
