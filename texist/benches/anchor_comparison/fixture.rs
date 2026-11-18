use std::{fmt::Write, ops::Range};

use editor_core::{AnchorBias, TextAnchor};
use texist::{
    anchor::bst::{Anchor, AnchorBst},
    bst::{BytePosition, SizeIn, TextSegment},
    model::{
        AbsolutePosition, BoundsSpan, SortedAbsolutePositionBatch,
        anchor::{AnchorAffinity, AnchorHandle, BatchCreateAnchors},
        unit::ByteUnit,
    },
};

pub type Position = AbsolutePosition<ByteUnit>;
pub type Bounds = BoundsSpan<Position>;

pub struct Document {
    pub text: String,
    pub functions: Vec<Function>,
}

pub struct Function {
    pub start: u32,
    pub row: u32,
    pub caret: u32,
    pub end: u32,
    pub calls: Vec<Range<u32>>,
}

impl Document {
    pub fn new(count: usize) -> Self {
        let mut text = String::new();
        let mut functions = Vec::with_capacity(count);
        let mut row = 0;
        for index in 0..count {
            let start = text.len() as u32;
            let first_row = row;
            writeln!(text, "fn score_{index}(input: i64) -> i64 {{").unwrap();
            writeln!(text, "    let base = input + {index};").unwrap();

            let mut calls = Vec::new();
            let count = if index % 9 == 0 { 3 } else { 1 };
            for call in 0..count {
                let helper = if index % 17 == 0 {
                    "normalize"
                } else {
                    "adjust"
                };
                let prefix = format!("    let stage_{call} = ");
                let at = (text.len() + prefix.len()) as u32;
                writeln!(text, "{prefix}{helper}(base, {});", call + 1).unwrap();
                if helper == "normalize" {
                    calls.push(at..at + helper.len() as u32);
                }
            }
            let caret = text.len() as u32 + "    stage_0".len() as u32;
            text.push_str("    stage_0\n}\n\n");
            functions.push(Function {
                start,
                row: first_row,
                caret,
                end: text.len() as u32 - 2,
                calls,
            });
            row += 5 + count as u32;
        }
        Self { text, functions }
    }

    pub fn len(&self) -> u32 {
        self.text.len() as u32
    }

    // One region per function, as used by a document outline or folding feature.
    pub fn outline_positions(&self) -> Vec<u32> {
        self.functions
            .iter()
            .flat_map(|function| [function.start, function.end])
            .collect()
    }
}

pub fn core_marks(positions: &[u32], bias: AnchorBias) -> Vec<TextAnchor> {
    positions
        .iter()
        .map(|&position| TextAnchor::new(position as usize, bias))
        .collect()
}

// Create cuts with shared descent and keep the result in source order.
pub fn texist_marks<S>(model: &mut AnchorBst<S>, sorted: &[u32]) -> Vec<Anchor>
where
    S: BytePosition<ByteUnit>,
    S::Summary: SizeIn<ByteUnit>,
{
    let batch = SortedAbsolutePositionBatch::from_sorted(
        sorted.iter().copied().map(Position::new).collect(),
    );
    let mut output = vec![Anchor::START_SENTINEL; sorted.len()];
    model.batch_create_anchors(&batch, &mut output, AnchorAffinity::After);
    output
}

pub fn resolve<S: TextSegment>(model: &AnchorBst<S>, anchor: Anchor) -> u32
where
    S::Summary: SizeIn<ByteUnit>,
{
    let position: Position =
        texist::model::anchor::PositionResolution::resolve_position(model, anchor);
    position.raw
}
