//! Pattern matching over bounded rope spans.

use std::borrow::Cow;
#[cfg(feature = "case-fold")]
use std::collections::VecDeque;

#[cfg(feature = "case-fold")]
use caseless::Caseless;
use unicode_segmentation::UnicodeSegmentation;

use crate::model::{MatchSpan, Pattern, TextQuery, unit::ByteUnit};

/// Borrow the suffix of the first piece followed by the remaining pieces.
/// The implementation validates the start coordinate, including at EOF.
pub(super) trait QueryChunks {
    fn query_chunks(&self, start: u32) -> impl Iterator<Item = &str>;
}

impl<T: QueryChunks> TextQuery for T {
    fn matches<'a>(
        &'a self,
        span: MatchSpan,
        pattern: Pattern<'a>,
    ) -> impl Iterator<Item = MatchSpan> + 'a {
        search(self, span, pattern, false)
    }

    fn find_last(&self, span: MatchSpan, pattern: Pattern<'_>) -> Option<MatchSpan> {
        search(self, span, pattern, true).last()
    }
}

fn search<'a>(
    rope: &'a impl QueryChunks,
    span: MatchSpan,
    pattern: Pattern<'a>,
    overlapping: bool,
) -> impl Iterator<Item = MatchSpan> + 'a {
    let span = span.normalized();
    let start = span.start.raw;
    let width = (span.end.raw - start) as usize;
    let mut remaining = width;
    let chunks = rope.query_chunks(start);
    // Constructing the iterator validates its start, even when it is empty.
    drop(rope.query_chunks(span.end.raw));
    let pieces = chunks.scan((), move |(), piece| {
        if remaining == 0 {
            return None;
        }
        let len = remaining.min(piece.len());
        remaining -= len;
        Some(&piece[..len])
    });

    let scan_overlaps = overlapping || pattern.whole_word;
    let mut exact;
    #[cfg(feature = "case-fold")]
    let mut folded = None;
    #[cfg(feature = "regex")]
    let mut regex = None;
    if pattern.regex {
        #[cfg(feature = "regex")]
        {
            exact = None;
            regex = Some(regex_matches(pieces, start, width, pattern, scan_overlaps));
        }
        #[cfg(not(feature = "regex"))]
        panic!("regex queries require the `regex` feature");
    } else if pattern.case_sensitive {
        let needle = if pattern.text.len() > width {
            ""
        } else {
            pattern.text
        };
        exact = Some(exact_matches(pieces, start, needle, scan_overlaps));
    } else {
        #[cfg(feature = "case-fold")]
        {
            exact = None;
            folded = Some(folded_matches(pieces, start, pattern.text, scan_overlaps));
        }
        #[cfg(not(feature = "case-fold"))]
        panic!("case-insensitive literal queries require the `case-fold` feature");
    }

    let candidates = std::iter::from_fn(move || {
        if let Some(matches) = &mut exact {
            return matches.next();
        }
        #[cfg(feature = "case-fold")]
        if let Some(matches) = &mut folded {
            return matches.next();
        }
        #[cfg(feature = "regex")]
        if let Some(matches) = &mut regex {
            return matches.next();
        }
        None
    });
    let mut boundaries = None;
    let mut previous_end = None;
    candidates.filter(move |matched| {
        if !pattern.whole_word {
            return true;
        }
        let start = matched.start.raw;
        let end = matched.end.raw;
        if !overlapping
            && previous_end
                .is_some_and(|previous| start < previous || (start == end && start == previous))
        {
            return false;
        }
        let boundaries = boundaries.get_or_insert_with(|| word_boundaries(rope, &span));
        if boundaries.binary_search(&start).is_err() || boundaries.binary_search(&end).is_err() {
            return false;
        }
        previous_end = Some(end);
        true
    })
}

fn word_boundaries(rope: &impl QueryChunks, span: &MatchSpan) -> Vec<u32> {
    // Segment the original document so a selection or leaf seam cannot create
    // a word boundary. Keep only the boundary coordinates in the search span.
    let mut pieces = rope.query_chunks(0).filter(|piece| !piece.is_empty());
    let first = pieces.next().unwrap_or_default();
    let text = if let Some(second) = pieces.next() {
        let mut text = String::from(first);
        text.push_str(second);
        text.extend(pieces);
        Cow::Owned(text)
    } else {
        Cow::Borrowed(first)
    };
    text.split_word_bound_indices()
        .map(|(offset, _)| offset as u32)
        .chain(std::iter::once(text.len() as u32))
        .skip_while(|&offset| offset < span.start.raw)
        .take_while(|&offset| offset <= span.end.raw)
        .collect()
}

fn exact_matches<'a>(
    pieces: impl Iterator<Item = &'a str> + 'a,
    start: u32,
    pattern: &'a str,
    overlapping: bool,
) -> impl Iterator<Item = MatchSpan> + 'a {
    let mut bytes = pieces.flat_map(str::bytes);
    let needle = pattern.as_bytes();
    let prefixes = build_prefixes(needle);
    let mut matched = 0;
    let mut end = start;
    std::iter::from_fn(move || {
        if needle.is_empty() {
            return None;
        }
        for byte in bytes.by_ref() {
            end += 1;
            matched = advance(needle, &prefixes, matched, byte);
            if matched == needle.len() {
                let start = end - needle.len() as u32;
                matched = if overlapping {
                    prefixes[matched - 1]
                } else {
                    0
                };
                return Some(MatchSpan::new(
                    ByteUnit::position(start),
                    ByteUnit::position(end),
                ));
            }
        }
        None
    })
}

#[cfg(feature = "case-fold")]
fn folded_matches<'a>(
    pieces: impl Iterator<Item = &'a str> + 'a,
    start: u32,
    pattern: &str,
    overlapping: bool,
) -> impl Iterator<Item = MatchSpan> + 'a {
    let needle: Vec<_> = pattern.chars().default_case_fold().collect();
    let prefixes = build_prefixes(&needle);
    let mut origins = VecDeque::with_capacity(needle.len());
    let mut tokens = pieces
        .flat_map(str::chars)
        .scan(start, |at, ch| {
            let start = *at;
            *at += ch.len_utf8() as u32;
            Some((ch, start, *at))
        })
        .flat_map(|(ch, start, end)| {
            let mut folded = std::iter::once(ch).default_case_fold().peekable();
            let mut start = Some(start);
            std::iter::from_fn(move || {
                let token = folded.next()?;
                Some((token, start.take(), folded.peek().is_none().then_some(end)))
            })
        });

    let mut matched = 0;
    std::iter::from_fn(move || {
        if needle.is_empty() {
            return None;
        }
        for (token, start, end) in tokens.by_ref() {
            if origins.len() == needle.len() {
                origins.pop_front();
            }
            origins.push_back(start);
            matched = advance(&needle, &prefixes, matched, token);
            if matched == needle.len() {
                matched = prefixes[matched - 1];
                // Accept a match only when it consumes whole source scalars.
                if let (Some(Some(start)), Some(end)) = (origins.front(), end) {
                    if !overlapping {
                        matched = 0;
                    }
                    return Some(MatchSpan::new(
                        ByteUnit::position(*start),
                        ByteUnit::position(end),
                    ));
                }
            }
        }
        None
    })
}

#[cfg(feature = "regex")]
fn regex_matches<'a>(
    mut pieces: impl Iterator<Item = &'a str>,
    start: u32,
    width: usize,
    pattern: Pattern<'_>,
    overlapping: bool,
) -> impl Iterator<Item = MatchSpan> {
    let regex = (!pattern.text.is_empty()).then(|| {
        regex::RegexBuilder::new(pattern.text)
            .case_insensitive(!pattern.case_sensitive)
            .build()
            .unwrap_or_else(|error| panic!("invalid regex pattern: {error}"))
    });
    let haystack = if regex.is_some() {
        let first = pieces.next().unwrap_or_default();
        if let Some(second) = pieces.next() {
            let mut text = String::with_capacity(width);
            text.push_str(first);
            text.push_str(second);
            text.extend(pieces);
            Cow::Owned(text)
        } else {
            Cow::Borrowed(first)
        }
    } else {
        Cow::Borrowed("")
    };
    let mut next = 0;
    let mut previous_end = None;
    let scalar_after = |text: &str, at: usize| {
        text[at..]
            .chars()
            .next()
            .map_or(text.len() + 1, |ch| at + ch.len_utf8())
    };
    std::iter::from_fn(move || {
        let regex = regex.as_ref()?;
        while next <= haystack.len() {
            let found = regex.find_at(&haystack, next)?;
            if overlapping || found.is_empty() {
                next = scalar_after(&haystack, found.start());
            } else {
                next = found.end();
            }
            // As in Regex::find_iter, skip an empty match immediately
            // following a previously reported match at the same boundary.
            if !overlapping && found.is_empty() && previous_end == Some(found.end()) {
                continue;
            }
            previous_end = Some(found.end());
            return Some(MatchSpan::new(
                ByteUnit::position(start + found.start() as u32),
                ByteUnit::position(start + found.end() as u32),
            ));
        }
        None
    })
}

fn build_prefixes<T: Copy + Eq>(needle: &[T]) -> Vec<usize> {
    // Each entry records the longest proper prefix that is also a suffix
    // at this element, allowing a search to resume without rereading text.
    let mut prefixes = vec![0; needle.len()];
    for i in 1..needle.len() {
        prefixes[i] = advance(needle, &prefixes, prefixes[i - 1], needle[i]);
    }
    prefixes
}

fn advance<T: Eq>(needle: &[T], prefixes: &[usize], mut matched: usize, token: T) -> usize {
    while matched != 0 && needle[matched] != token {
        matched = prefixes[matched - 1];
    }
    matched + usize::from(needle[matched] == token)
}

/// Clip the initial piece, validating the boundary before iteration begins.
pub(super) fn clip_first<'a>(
    mut pieces: impl Iterator<Item = &'a str>,
    offset: u32,
) -> impl Iterator<Item = &'a str> {
    let first = pieces.next().expect("search cursor must have a piece");
    let first = first
        .get(offset as usize..)
        .expect("search bound must be a Unicode scalar boundary");
    std::iter::once(first).chain(pieces)
}
