//! Text pattern queries over absolute UTF-8 byte spans.

use super::{
    AbsolutePosition, BoundsSpan, EditText, TextOffset, TextTransactionBuilder, unit::ByteUnit,
};

/// The absolute UTF-8 byte span of a match in the original text.
pub type MatchSpan = BoundsSpan<AbsolutePosition<ByteUnit>>;

/// A borrowed search pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pattern<'a> {
    /// The literal text or regular expression to search for.
    pub text: &'a str,
    /// Whether to distinguish case. Case-insensitive literals require `case-fold`.
    pub case_sensitive: bool,
    /// Require Unicode word boundaries at both ends in the original document.
    pub whole_word: bool,
    /// Interpret the text as a regular expression. Requires the `regex` feature.
    pub regex: bool,
}

impl<'a> Pattern<'a> {
    /// Construct a pattern in the selected matching mode.
    pub const fn new(text: &'a str, case_sensitive: bool, whole_word: bool, regex: bool) -> Self {
        Self {
            text,
            case_sensitive,
            whole_word,
            regex,
        }
    }

    /// Construct a literal pattern.
    pub const fn exact(text: &'a str) -> Self {
        Self::new(text, true, false, false)
    }
}

/// Search a text model using absolute UTF-8 byte spans.
///
/// Search bounds are normalized and must identify valid scalar boundaries.
/// A match must fit entirely inside the search span. All returned coordinates
/// refer to the original text, including with case folding. An empty pattern
/// produces no matches.
///
/// Implementations may panic for invalid bounds or an unsupported or invalid
/// pattern. Each implementation supports literal matching.
pub trait TextQuery {
    /// Iterate over non-overlapping matches from left to right.
    fn matches<'a>(
        &'a self,
        span: MatchSpan,
        pattern: Pattern<'a>,
    ) -> impl Iterator<Item = MatchSpan> + 'a;

    /// Collect all non-overlapping matches in left-to-right order.
    fn find_all(&self, span: MatchSpan, pattern: Pattern<'_>) -> Box<[MatchSpan]> {
        self.matches(span, pattern).collect()
    }

    /// Return the leftmost match.
    fn find_first(&self, span: MatchSpan, pattern: Pattern<'_>) -> Option<MatchSpan> {
        self.matches(span, pattern).next()
    }

    /// Return the rightmost match.
    ///
    /// This match can overlap an earlier match. For example, searching for
    /// `aa` in `aaa` returns byte span `1..3`.
    /// Regex matches at a given start follow the regex engine's match preference.
    fn find_last(&self, span: MatchSpan, pattern: Pattern<'_>) -> Option<MatchSpan>;

    /// Count the non-overlapping matches yielded by `matches`.
    fn count_matches(&self, span: MatchSpan, pattern: Pattern<'_>) -> usize {
        self.matches(span, pattern).count()
    }

    /// Replace all non-overlapping matches in the original span and return their count.
    ///
    /// The replacement is literal text. Panics if a match cannot be represented
    /// as an edit or if the transaction fails.
    fn replace_all(&mut self, span: MatchSpan, pattern: Pattern<'_>, replacement: &str) -> usize
    where
        Self: EditText<ByteUnit>,
    {
        let mut builder = TextTransactionBuilder::new();
        let edits = self.matches(span, pattern).map(|matched| {
            let offset = i32::try_from(-i64::from(matched.end.raw - matched.start.raw))
                .expect("text match is too long for an edit");
            (matched.end, TextOffset::new(offset))
        });
        builder.push_shared(edits, replacement);
        let transaction = builder.build().expect("text matches must be disjoint");
        let count = transaction.len();
        if count != 0 {
            self.apply_transaction(&transaction);
        }
        count
    }
}
