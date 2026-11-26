use texist::{
    backends::AdaptiveSumTreeRope1D,
    model::{
        BoundsSpan, EditText, PositionSliceBatch, ReadTextSpan, TextEditBatch, unit::CharUnit,
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut rope = AdaptiveSumTreeRope1D::from_text("a1 b2");
    let positions = [CharUnit::position(4), CharUnit::position(1)];
    let positions = PositionSliceBatch::new(&positions);
    let batch = TextEditBatch::new(&positions, CharUnit::offset(1), "XY");

    let removed = rope.try_apply_batch(batch)?;
    let removed: Vec<&str> = removed.iter().map(Box::as_ref).collect();
    assert_eq!(removed, ["2", "1"]);
    let whole = BoundsSpan::new(CharUnit::position(0), CharUnit::position(7));
    assert_eq!(rope.try_read_span(whole)?, "aXY bXY");
    Ok(())
}
