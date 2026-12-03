//! Pattern matching over bounded rope spans.

#[cfg(feature = "regex")]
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
    fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>);

    fn query_chunks(&self, start: u32) -> impl Iterator<Item = &str> {
        let (base, chunks) = self.raw_query_chunks(start);
        clip_first(chunks, start - base)
    }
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
        if pattern.case_sensitive && !pattern.regex && !pattern.whole_word {
            return exact_last(self, span.normalized(), pattern.text);
        }
        #[cfg(feature = "regex")]
        if pattern.regex {
            return regex_last(self, span.normalized(), pattern);
        }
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
    let pieces = bounded_pieces(rope, span.start.raw, span.end.raw);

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
            regex = Some(regex_matches(
                pieces,
                start,
                width,
                pattern,
                pattern.whole_word,
            ));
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
    let mut boundaries = WordBoundaries::default();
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
        if !boundaries.contains_match(rope, start, end) {
            return false;
        }
        previous_end = Some(end);
        true
    })
}

fn bounded_pieces<'a>(
    rope: &'a impl QueryChunks,
    start: u32,
    end: u32,
) -> impl Iterator<Item = &'a str> + 'a {
    let mut remaining = (end - start) as usize;
    let chunks = rope.query_chunks(start);
    // Constructing the iterator validates its start, even when it is empty.
    drop(rope.query_chunks(end));
    chunks.scan((), move |(), piece| {
        if remaining == 0 {
            return None;
        }
        let len = remaining.min(piece.len());
        remaining -= len;
        Some(&piece[..len])
    })
}

#[derive(Default)]
struct WordBoundaries {
    start: BoundaryWindow,
    end: BoundaryWindow,
}

impl WordBoundaries {
    fn contains_match(&mut self, rope: &impl QueryChunks, start: u32, end: u32) -> bool {
        self.start.contains(rope, start)
            && if self.start.covers(end) {
                self.start.has_boundary(end)
            } else {
                self.end.contains(rope, end)
            }
    }
}

#[derive(Default)]
struct BoundaryWindow {
    range: Option<std::ops::RangeInclusive<u32>>,
    offsets: Vec<u32>,
    text: String,
}

// Restart segmentation where the adjacent bytes guarantee a break and the
// preceding Unicode state cannot affect the next word. In particular, an
// arbitrary chunk boundary would lose context for regional-indicator pairs.
fn word_restart(previous: u8, next: u8) -> bool {
    previous == b'\n' || (previous.is_ascii_alphanumeric() && next == b' ')
}

impl BoundaryWindow {
    fn covers(&self, position: u32) -> bool {
        self.range
            .as_ref()
            .is_some_and(|range| range.contains(&position))
    }

    fn has_boundary(&self, position: u32) -> bool {
        self.offsets.binary_search(&position).is_ok()
    }

    fn contains(&mut self, rope: &impl QueryChunks, position: u32) -> bool {
        if !self.covers(position) {
            self.load(rope, position);
        }
        self.has_boundary(position)
    }

    #[cfg(feature = "regex")]
    fn previous(&mut self, rope: &impl QueryChunks, position: u32) -> Option<u32> {
        let before = position.checked_sub(1)?;
        if !self.covers(before) {
            self.load(rope, before);
        }
        let index = self.offsets.partition_point(|&offset| offset < position);
        index.checked_sub(1).map(|index| self.offsets[index])
    }

    fn load(&mut self, rope: &impl QueryChunks, position: u32) {
        const WINDOW_BYTES: u32 = 1024;
        let mut right = position;
        let start = loop {
            let left = right.saturating_sub(WINDOW_BYTES);
            // Read one byte of context so the window's left edge is eligible.
            let from = left.saturating_sub(1);
            let (base, chunks) = rope.raw_query_chunks(from);
            let bytes = chunks.flat_map(str::bytes).skip((from - base) as usize);
            let mut previous = 0;
            let mut restart = None;
            for (offset, next) in bytes.take((right - from) as usize + 1).enumerate() {
                let at = from + offset as u32;
                if at >= left && word_restart(previous, next) {
                    restart = Some(at);
                }
                previous = next;
            }
            if let Some(restart) = restart {
                break restart;
            }
            if left == 0 {
                break 0;
            }
            right = left;
        };

        self.text.clear();
        let mut end = start;
        let mut previous = 0;
        let minimum_end = position.saturating_add(WINDOW_BYTES);
        for piece in rope.query_chunks(start) {
            let stop = piece.bytes().enumerate().find_map(|(index, next)| {
                let restart = end + index as u32 >= minimum_end && word_restart(previous, next);
                previous = next;
                restart.then_some(index)
            });
            let len = stop.unwrap_or(piece.len());
            self.text.push_str(&piece[..len]);
            end += len as u32;
            if stop.is_some() {
                break;
            }
        }
        self.range = Some(start..=end);
        self.offsets.clear();
        self.offsets.extend(
            self.text
                .split_word_bound_indices()
                .map(|(offset, _)| start + offset as u32),
        );
        self.offsets.push(end);
    }
}

fn match_span(start: u32, end: u32) -> MatchSpan {
    MatchSpan::new(ByteUnit::position(start), ByteUnit::position(end))
}

fn exact_last(rope: &impl QueryChunks, span: MatchSpan, needle: &str) -> Option<MatchSpan> {
    let start = span.start.raw;
    let end = span.end.raw;
    drop(rope.query_chunks(start));
    drop(rope.query_chunks(end));
    if needle.is_empty() || needle.len() > (end - start) as usize {
        return None;
    }

    // Partition possible match starts into windows. Read enough bytes to
    // the right of each window to catch matches crossing its boundary.
    let finder = memchr::memmem::FinderRev::new(needle);
    let overlap = needle.len() as u32 - 1;
    let width = (overlap + 1).max(16 * 1024);
    let mut right = end - overlap;
    let mut buffer = Vec::new();
    while right > start {
        let left = right.saturating_sub(width).max(start);
        let len = (right + overlap - left) as usize;
        let (base, mut chunks) = rope.raw_query_chunks(left);
        let first = &chunks.next().unwrap().as_bytes()[(left - base) as usize..];
        let found = if first.len() >= len {
            finder.rfind(&first[..len])
        } else {
            buffer.clear();
            buffer.extend_from_slice(first);
            for chunk in chunks {
                let take = (len - buffer.len()).min(chunk.len());
                buffer.extend_from_slice(&chunk.as_bytes()[..take]);
                if buffer.len() == len {
                    break;
                }
            }
            finder.rfind(&buffer)
        };
        if let Some(offset) = found {
            let at = left + offset as u32;
            return Some(match_span(at, at + overlap + 1));
        }
        right = left;
    }
    None
}

fn exact_matches<'a>(
    pieces: impl Iterator<Item = &'a str> + 'a,
    start: u32,
    pattern: &'a str,
    overlapping: bool,
) -> impl Iterator<Item = MatchSpan> + 'a {
    // Bound seam work for unusually large needles.
    let use_kmp = pattern.len() > 64;
    let mut pieces = Some(pieces);
    let mut stream =
        use_kmp.then(|| exact_kmp(pieces.take().unwrap(), start, pattern, overlapping));
    let finder = memchr::memmem::Finder::new(pattern);
    let mut piece = &[][..];
    let mut seam = Vec::new();
    let mut tail = Vec::new();
    let mut base = start;
    let mut next = start;
    let mut seam_base = start;
    std::iter::from_fn(move || {
        if let Some(stream) = &mut stream {
            return stream.next();
        }
        if pattern.is_empty() {
            return None;
        }
        let overlap = pattern.len() - 1;
        loop {
            if next < base {
                let offset = next.saturating_sub(seam_base) as usize;
                if let Some(found) = seam.get(offset..).and_then(|bytes| finder.find(bytes)) {
                    let at = seam_base + (offset + found) as u32;
                    if at < base {
                        let end = at + pattern.len() as u32;
                        next = if overlapping { at + 1 } else { end };
                        return Some(match_span(at, end));
                    }
                }
            }
            let offset = next.saturating_sub(base) as usize;
            if let Some(found) = piece.get(offset..).and_then(|bytes| finder.find(bytes)) {
                let at = base + (offset + found) as u32;
                let end = at + pattern.len() as u32;
                next = if overlapping { at + 1 } else { end };
                return Some(match_span(at, end));
            }
            base += piece.len() as u32;
            piece = pieces.as_mut().unwrap().next()?.as_bytes();
            seam_base = base - tail.len() as u32;
            seam.clear();
            seam.extend_from_slice(&tail);
            seam.extend_from_slice(&piece[..piece.len().min(overlap)]);
            if piece.len() >= overlap {
                tail.clear();
                tail.extend_from_slice(&piece[piece.len() - overlap..]);
            } else {
                let discard = (tail.len() + piece.len()).saturating_sub(overlap);
                tail.drain(..discard);
                tail.extend_from_slice(piece);
            }
        }
    })
}

fn exact_kmp<'a>(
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
        .scan(start, |at, piece| {
            let base = *at;
            *at += piece.len() as u32;
            Some((base, piece))
        })
        .flat_map(|(base, piece)| {
            let ascii = piece.is_ascii();
            let mut bytes = piece.bytes().enumerate();
            let mut chars = piece.char_indices().flat_map(move |(offset, ch)| {
                let start = base + offset as u32;
                let end = start + ch.len_utf8() as u32;
                let mut folded = std::iter::once(ch).default_case_fold().peekable();
                let mut start = Some(start);
                std::iter::from_fn(move || {
                    let token = folded.next()?;
                    Some((token, start.take(), folded.peek().is_none().then_some(end)))
                })
            });
            std::iter::from_fn(move || {
                if ascii {
                    let (offset, byte) = bytes.next()?;
                    let at = base + offset as u32;
                    Some((
                        char::from(byte.to_ascii_lowercase()),
                        Some(at),
                        Some(at + 1),
                    ))
                } else {
                    chars.next()
                }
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
fn cached_regex(pattern: Pattern<'_>) -> regex::Regex {
    // Keep the last expression per thread without an unbounded pattern cache.
    thread_local! {
        static LAST: std::cell::RefCell<Option<(String, bool, regex::Regex)>> =
            const { std::cell::RefCell::new(None) };
    }
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if let Some((text, case_sensitive, compiled)) = &*last
            && text == pattern.text
            && *case_sensitive == pattern.case_sensitive
        {
            return compiled.clone();
        }
        let compiled = regex::RegexBuilder::new(pattern.text)
            .case_insensitive(!pattern.case_sensitive)
            .build()
            .unwrap_or_else(|error| panic!("invalid regex pattern: {error}"));
        *last = Some((
            pattern.text.to_owned(),
            pattern.case_sensitive,
            compiled.clone(),
        ));
        compiled
    })
}

#[cfg(feature = "regex")]
fn regex_haystack<'a>(mut pieces: impl Iterator<Item = &'a str>, width: usize) -> Cow<'a, str> {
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
}

#[cfg(feature = "regex")]
fn regex_last(rope: &impl QueryChunks, span: MatchSpan, pattern: Pattern<'_>) -> Option<MatchSpan> {
    let pieces = bounded_pieces(rope, span.start.raw, span.end.raw);
    if pattern.text.is_empty() {
        return None;
    }

    let base = span.start.raw;
    let regex = cached_regex(pattern);
    let text = regex_haystack(pieces, (span.end.raw - base) as usize);
    let first = regex.find(&text)?;
    let mut upper = text.len();
    let mut boundaries = WordBoundaries::default();
    // Most patterns resolve on the first lookup. Allow one retry for a match
    // inside a word, then scan forward to avoid repeatedly bisecting the
    // same haystack when many matches fail the whole-word check.
    for _ in 0..2 {
        if upper < first.start() {
            return None;
        }
        let found = rightmost_regex_match(&regex, &text, first, upper);
        let start = base + found.start() as u32;
        let end = base + found.end() as u32;
        if !pattern.whole_word || boundaries.contains_match(rope, start, end) {
            return Some(match_span(start, end));
        }

        // Skip starts that cannot pass the whole-word filter. Keep the
        // original haystack so anchors and look-around retain their context.
        upper = boundaries.start.previous(rope, start)?.checked_sub(base)? as usize;
    }

    // Preserve overlap and regex preference by advancing one scalar from
    // each match start. Keep the full haystack for span-relative assertions.
    let mut found = first;
    let mut last = None;
    while found.start() <= upper {
        let start = base + found.start() as u32;
        let end = base + found.end() as u32;
        if boundaries.contains_match(rope, start, end) {
            last = Some(match_span(start, end));
        }
        let next = scalar_after(&text, found.start());
        if next > upper {
            break;
        }
        let Some(candidate) = regex.find_at(&text, next) else {
            break;
        };
        found = candidate;
    }
    last
}

#[cfg(feature = "regex")]
fn rightmost_regex_match<'a>(
    regex: &regex::Regex,
    text: &'a str,
    mut found: regex::Match<'a>,
    mut upper: usize,
) -> regex::Match<'a> {
    // For a search offset at or before the rightmost start, find_at returns
    // a match with start <= upper. Beyond it there is no such match. Bisect
    // this predicate while keeping the engine's match preference at each start.
    while found.start() < upper {
        let mut probe = found.start() + (upper - found.start()).div_ceil(2);
        while !text.is_char_boundary(probe) {
            probe += 1;
        }
        if let Some(next) = regex
            .find_at(text, probe)
            .filter(|next| next.start() <= upper)
        {
            found = next;
        } else {
            upper = probe - 1;
            while !text.is_char_boundary(upper) {
                upper -= 1;
            }
        }
    }
    found
}

#[cfg(feature = "regex")]
fn regex_matches<'a>(
    pieces: impl Iterator<Item = &'a str>,
    start: u32,
    width: usize,
    pattern: Pattern<'_>,
    overlapping: bool,
) -> impl Iterator<Item = MatchSpan> {
    let regex = (!pattern.text.is_empty()).then(|| cached_regex(pattern));
    let haystack = if regex.is_some() {
        regex_haystack(pieces, width)
    } else {
        Cow::Borrowed("")
    };
    let mut next = 0;
    let mut previous_end = None;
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

#[cfg(feature = "regex")]
fn scalar_after(text: &str, at: usize) -> usize {
    text[at..]
        .chars()
        .next()
        .map_or(text.len() + 1, |ch| at + ch.len_utf8())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_boundary_windows_match_document_segmentation() {
        use crate::backends::RopeFenwick2D;

        let text =
            "a'. x  12'3 \r\n\u{301}🇦🇧🇨🇩🇪🇫 👩\u{200d}💻 אב״ג カタカナ a\u{2060}b ".repeat(64);
        let rope = RopeFenwick2D::with_chunk_size(&text, ByteUnit::size(11));
        let mut expected: Vec<_> = text.split_word_bound_indices().map(|(at, _)| at).collect();
        expected.push(text.len());

        let mut window = BoundaryWindow::default();
        for (at, _) in text.char_indices().chain([(text.len(), '\0')]) {
            assert_eq!(
                window.contains(&rope, at as u32),
                expected.binary_search(&at).is_ok(),
                "byte {at}"
            );
        }
    }

    #[test]
    fn whole_word_search_reads_only_near_a_small_selection() {
        struct CountedChunks {
            text: String,
            chunks_read: std::cell::Cell<usize>,
        }

        impl QueryChunks for CountedChunks {
            fn raw_query_chunks(&self, start: u32) -> (u32, impl Iterator<Item = &str>) {
                let base = start / 16 * 16;
                let pieces = self.text.as_bytes()[base as usize..].chunks(16);
                let pieces = pieces.map(|piece| {
                    self.chunks_read.set(self.chunks_read.get() + 1);
                    std::str::from_utf8(piece).unwrap()
                });
                (base, pieces)
            }
        }

        let rope = CountedChunks {
            text: "word ".repeat(100_000),
            chunks_read: std::cell::Cell::new(0),
        };
        let selection = match_span(400_000, 400_004);
        assert_eq!(
            rope.find_first(selection.clone(), Pattern::new("word", true, true, false)),
            Some(selection)
        );
        assert!(rope.chunks_read.get() < 256);
    }

    #[test]
    fn finder_matches_across_several_short_chunks() {
        let pieces = ["a", "", "b", "a", "b", "a"];
        let matches: Vec<_> = exact_matches(pieces.into_iter(), 0, "aba", true).collect();
        assert_eq!(matches, [match_span(0, 3), match_span(2, 5)]);
        let matches: Vec<_> = exact_matches(pieces.into_iter(), 0, "aba", false).collect();
        assert_eq!(matches, [match_span(0, 3)]);
    }

    #[cfg(feature = "case-fold")]
    #[test]
    fn ascii_and_unicode_fold_share_matcher_state() {
        let matches: Vec<_> =
            folded_matches(["xA", "K", "B"].into_iter(), 0, "akb", false).collect();
        assert_eq!(matches, [match_span(1, 6)]);
    }
}
