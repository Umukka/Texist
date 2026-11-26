//! UTF-8 storage, edit planning, and coordinate lookup shared by sum tree ropes.

pub(super) mod edit;
mod read;

use std::marker::PhantomData;

use super::rope::MAX_LEAF_WEIGHT;
use crate::{
    backends::text::{ChunkCounts, RopeRows, TextMetadata, split_text},
    model::unit::TextUnit,
    sumtree::{AdaptiveSumTree, Segment, SizeIn},
};

/// Owned UTF-8 text in a standalone rope leaf.
pub struct SumTreeSegment<R> {
    text: String,
    rows: PhantomData<R>,
}

impl<R> AsRef<str> for SumTreeSegment<R> {
    fn as_ref(&self) -> &str {
        self.text.as_str()
    }
}

impl<R> From<String> for SumTreeSegment<R> {
    fn from(text: String) -> Self {
        Self {
            text,
            rows: PhantomData,
        }
    }
}

impl<R> AsMut<String> for SumTreeSegment<R> {
    fn as_mut(&mut self) -> &mut String {
        &mut self.text
    }
}

impl<R: RopeRows> Segment for SumTreeSegment<R> {
    type Summary = ChunkCounts<R>;

    fn summary(&self) -> ChunkCounts<R> {
        ChunkCounts::from_text(self.as_ref())
    }
}

impl<R: RopeRows, L: Segment<Summary = ChunkCounts<R>> + From<String>> AdaptiveSumTree<L> {
    /// Store the supplied text in balanced, UTF-8-aligned chunks.
    pub(in crate::backends) fn from_text(text: impl Into<String>) -> Self
    where
        Self: Sized,
    {
        let text = text.into();
        assert!(u32::try_from(text.len()).is_ok(), "text size overflow");
        Self::new(
            split_text(text, MAX_LEAF_WEIGHT)
                .into_iter()
                .map(L::from)
                .collect(),
        )
    }
}

impl<R: RopeRows, L: Segment<Summary = ChunkCounts<R>> + AsRef<str>> AdaptiveSumTree<L> {
    #[inline(always)]
    pub(in crate::backends) fn chunk_count(&self) -> usize {
        self.leaf_count()
    }

    pub(in crate::backends) fn size_in<U: TextUnit>(&self) -> u32
    where
        TextMetadata: SizeIn<U>,
    {
        self.summary().size_in()
    }
}
