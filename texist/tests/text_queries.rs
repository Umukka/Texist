use texist::{
    backends::{
        AdaptiveSumTreeRope1D, AdaptiveSumTreeRope2D, AnchoredAdaptiveSumTreeRope1D,
        AnchoredAdaptiveSumTreeRope2D, AnchoredFixedSumTreeRope1D, AnchoredFixedSumTreeRope2D,
        AnchoredRopeFenwick1D, AnchoredRopeFenwick2D, FixedSumTreeRope1D, FixedSumTreeRope2D,
        RopeBst1D, RopeBst2D, RopeFenwick1D, RopeFenwick2D, SnapshotFixedSumTreeRope2D,
        SnapshotRopeBst2D,
    },
    model::{
        BoundsSpan, MatchSpan, Pattern, PositionResolution, ReadTextSpan, TextQuery,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor},
        unit::ByteUnit,
    },
};

fn span(start: u32, end: u32) -> MatchSpan {
    BoundsSpan::new(ByteUnit::position(start), ByteUnit::position(end))
}

fn check_exact(text: &impl TextQuery, source: &str, needle: &str) {
    let n = source.len() as u32;
    let needle = Pattern::exact(needle);
    let expected: Box<_> = source
        .match_indices(needle.text)
        .map(|(at, found)| span(at as u32, (at + found.len()) as u32))
        .collect();
    assert_eq!(text.find_all(span(n, 0), needle), expected);
    assert_eq!(text.count_matches(span(0, n), needle), 2);
    assert_eq!(
        text.find_first(span(0, n), needle).as_ref(),
        expected.first()
    );
    assert_eq!(text.find_last(span(0, n), needle).as_ref(), expected.last());
    assert_eq!(
        text.find_first(span(0, expected[0].end.raw - 1), needle),
        None
    );
    assert_eq!(text.find_first(span(n, n), needle), None);
    assert_eq!(text.count_matches(span(0, n), Pattern::exact("")), 0);
}

#[test]
fn exact_search_crosses_leaf_boundaries_in_every_rope_family() {
    let needle = format!("{}🙂b", "x".repeat(4500));
    let source = format!(">λ{needle}\n{needle}!");

    macro_rules! check {
        ($($rope:ty),+ $(,)?) => {$(
            check_exact(&<$rope>::from_text(source.as_str()), &source, &needle);
        )+};
    }
    check!(
        AdaptiveSumTreeRope1D,
        AdaptiveSumTreeRope2D,
        AnchoredAdaptiveSumTreeRope1D,
        AnchoredAdaptiveSumTreeRope2D,
        AnchoredFixedSumTreeRope1D,
        AnchoredFixedSumTreeRope2D,
        AnchoredRopeFenwick1D,
        AnchoredRopeFenwick2D,
        FixedSumTreeRope1D,
        FixedSumTreeRope2D,
        RopeBst1D,
        RopeBst2D,
        RopeFenwick1D,
        RopeFenwick2D,
        SnapshotFixedSumTreeRope2D,
        SnapshotRopeBst2D,
    );
    let snapshot = SnapshotRopeBst2D::from_text(source.as_str()).snapshot();
    check_exact(&snapshot, &source, &needle);
}

#[test]
fn last_match_can_overlap_and_replacement_preserves_anchor_rules() {
    let mut rope = RopeBst2D::from_text("zaaaza");
    let anchor = rope.create_anchor(
        ByteUnit::position(2),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Collapse,
    );
    let needle = Pattern::exact("aa");
    assert_eq!(rope.find_all(span(1, 4), needle).as_ref(), &[span(1, 3)]);
    assert_eq!(rope.find_last(span(1, 4), needle), Some(span(2, 4)));
    assert_eq!(rope.replace_all(span(1, 4), needle, "é"), 1);
    assert_eq!(rope.read_span(span(0, 6)), "zéaza");
    assert_eq!(rope.resolve_position(anchor), ByteUnit::position(3));
}

#[test]
#[should_panic]
fn searches_validate_both_boundaries_even_without_a_match() {
    let rope = RopeFenwick2D::from_text("a🙂b");
    let _ = rope.find_first(span(0, 2), Pattern::exact("too long"));
}

#[cfg(feature = "case-fold")]
#[test]
fn case_fold_matches_whole_source_scalars_and_maps_expansions() {
    let mut rope = RopeFenwick2D::with_chunk_size("xStraße STRASSE ß Σςσ İ", ByteUnit::size(4));
    let all = span(0, rope.size().raw);
    let fold = |text| Pattern::new(text, false, false, false);
    assert_eq!(
        rope.find_all(all.clone(), fold("strasse")).as_ref(),
        &[span(1, 8), span(9, 16)]
    );
    assert_eq!(rope.find_all(span(17, 19), fold("s")).len(), 0);
    assert_eq!(
        rope.find_first(span(17, 19), fold("SS")),
        Some(span(17, 19))
    );
    assert_eq!(rope.count_matches(all.clone(), fold("σ")), 3);
    assert_eq!(rope.find_first(span(27, 29), fold("i")), None);
    assert_eq!(
        rope.find_first(span(27, 29), fold("i\u{307}")),
        Some(span(27, 29))
    );
    assert_eq!(rope.replace_all(all, fold("strasse"), "*"), 2);
    assert_eq!(rope.read_span(span(0, rope.size().raw)), "x* * ß Σςσ İ");
}

#[cfg(feature = "regex")]
#[test]
fn regex_matches_are_span_relative_and_follow_utf8_iteration_rules() {
    let mut rope = RopeFenwick2D::with_chunk_size("prefix aaa🙂 suffix", ByteUnit::size(4));
    let search = span(7, 14);
    let pattern = |text| Pattern::new(text, true, false, true);
    assert_eq!(
        rope.find_first(search.clone(), pattern("^aa")),
        Some(span(7, 9))
    );
    assert_eq!(
        rope.find_last(search.clone(), pattern("aa")),
        Some(span(8, 10))
    );
    assert_eq!(
        rope.find_first(search.clone(), pattern("a+🙂$")),
        Some(span(7, 14))
    );
    assert_eq!(
        rope.find_all(search.clone(), pattern("^|$")).as_ref(),
        &[span(7, 7), span(14, 14)]
    );
    for expression in ["a*?", "a*", ".*?", "🙂|$", r"\b", r"\B", ""] {
        let results: Vec<_> = if expression.is_empty() {
            Vec::new()
        } else {
            regex::Regex::new(expression)
                .unwrap()
                .find_iter("aaa🙂")
                .map(|found| span(7 + found.start() as u32, 7 + found.end() as u32))
                .collect()
        };
        assert_eq!(
            rope.find_all(search.clone(), pattern(expression)).as_ref(),
            results,
            "{expression}"
        );
    }
    assert_eq!(rope.replace_all(search, pattern("^|$"), "|"), 2);
    assert_eq!(
        rope.read_span(span(0, rope.size().raw)),
        "prefix |aaa🙂| suffix"
    );
}

#[test]
fn whole_word_uses_document_boundaries_across_leaves() {
    let text = "word (word)\tword\npassword word_ word's word";
    let rope = RopeFenwick2D::with_chunk_size(text, ByteUnit::size(4));
    let needle = Pattern::new("word", true, true, false);
    let end = text.len() as u32;
    assert_eq!(
        rope.find_all(span(0, end), needle).as_ref(),
        &[span(0, 4), span(6, 10), span(12, 16), span(end - 4, end)]
    );
    assert_eq!(rope.find_first(span(21, 25), needle), None);
    let rope = RopeBst2D::from_text("word\u{301} word");
    assert_eq!(rope.find_all(span(0, 11), needle).as_ref(), &[span(7, 11)]);
}

#[test]
fn whole_word_rejection_does_not_hide_the_next_overlapping_candidate() {
    let rope = RopeBst2D::from_text("xa a a");
    let needle = Pattern::new("a a", true, true, false);
    assert_eq!(rope.find_all(span(0, 6), needle).as_ref(), &[span(3, 6)]);
}

#[cfg(feature = "case-fold")]
#[test]
fn whole_word_can_be_case_insensitive() {
    let rope = RopeBst2D::from_text("xSTRASSE (Straße)");
    let needle = Pattern::new("strasse", false, true, false);
    assert_eq!(rope.find_all(span(0, 18), needle).as_ref(), &[span(10, 17)]);
}

#[cfg(feature = "regex")]
#[test]
fn regex_respects_both_pattern_flags() {
    let rope = RopeBst2D::from_text("xWORD (WoRd)");
    let needle = Pattern::new("w.rd", false, true, true);
    assert_eq!(rope.find_all(span(0, 12), needle).as_ref(), &[span(7, 11)]);
}

#[cfg(feature = "regex")]
#[test]
fn rightmost_regex_agrees_with_engine_at_each_scalar_start() {
    use unicode_segmentation::UnicodeSegmentation;

    let text = "outside\naaa🙂 ab a\n";
    let rope = RopeFenwick2D::with_chunk_size(text, ByteUnit::size(4));
    let mut boundaries: Vec<_> = text.split_word_bound_indices().map(|(at, _)| at).collect();
    boundaries.push(text.len());
    for (from, to) in [(0, text.len()), (8, text.len() - 1), (8, 8)] {
        let haystack = &text[from..to];
        for expression in [
            "a+", "aa", ".*?", "a|ab", "ab|a", "^a", "(?m)^a", r"\b", r"\B", "$", "🙂|$", "a.*z",
        ] {
            let regex = regex::Regex::new(expression).unwrap();
            for whole_word in [false, true] {
                let expected = haystack
                    .char_indices()
                    .map(|(at, _)| at)
                    .chain([haystack.len()])
                    .rev()
                    .find_map(|at| {
                        let found = regex.find_at(haystack, at)?;
                        let start = from + found.start();
                        let end = from + found.end();
                        (found.start() == at
                            && (!whole_word
                                || (boundaries.contains(&start) && boundaries.contains(&end))))
                        .then(|| span(start as u32, end as u32))
                    });
                let pattern = Pattern::new(expression, true, whole_word, true);
                assert_eq!(
                    rope.find_last(span(from as u32, to as u32), pattern),
                    expected,
                    "{expression}, whole_word={whole_word}, span={from}..{to}"
                );
            }
        }
    }
}

#[cfg(feature = "regex")]
#[test]
fn rightmost_regex_handles_long_runs_of_overlapping_matches() {
    let size = 20_000;
    let rope = RopeBst2D::from_text("a".repeat(size as usize));
    assert_eq!(
        rope.find_last(span(0, size), Pattern::new("a+", true, false, true)),
        Some(span(size - 1, size))
    );
    assert_eq!(
        rope.find_last(span(0, size), Pattern::new("a+", true, true, true)),
        Some(span(0, size))
    );
}

#[cfg(feature = "regex")]
#[test]
fn rightmost_whole_word_regex_finds_earlier_matches_after_rejections() {
    let text = "ok ok a a a a xz";
    let rope = RopeFenwick2D::with_chunk_size(text, ByteUnit::size(4));
    let range = span(0, text.len() as u32);
    assert_eq!(
        rope.find_last(range.clone(), Pattern::new("ok|a .*x", true, true, true)),
        Some(span(3, 5))
    );
    assert_eq!(
        rope.find_last(range, Pattern::new("a .*x", true, true, true)),
        None
    );
}
