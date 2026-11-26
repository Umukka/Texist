//! Navigation, reading, and editing through a borrowed text cursor.

use super::{
    AbsolutePosition, PositionError, ReplaceTextError, TextOffset,
    unit::{ByteUnit, TextUnit},
};

/// A caret at a Unicode scalar boundary in a text model.
pub trait TextCursor {
    /// Return the current absolute byte coordinate.
    fn byte_position(&self) -> AbsolutePosition<ByteUnit>;
}

/// A text cursor that can seek in coordinate unit `U`.
pub trait SeekTextCursor<U: TextUnit>: TextCursor {
    /// Move to an absolute coordinate. On error the cursor stays in place.
    fn seek(&mut self, position: AbsolutePosition<U>) -> Result<(), PositionError>;
}

/// A text cursor that can read toward an endpoint in coordinate unit `U`.
pub trait ReadTextCursor<U: TextUnit>: SeekTextCursor<U> {
    /// Append the span between the caret and endpoint in document order.
    ///
    /// Move to the endpoint on success. On error the caret and output stay unchanged.
    fn try_read_to(
        &mut self,
        end: AbsolutePosition<U>,
        out: &mut String,
    ) -> Result<(), PositionError>;
}

/// A text cursor that edits relative to its current byte coordinate.
pub trait EditTextCursor: SeekTextCursor<ByteUnit> {
    /// Replace the range between the caret and the signed byte endpoint.
    ///
    /// Return the removed text in document order and move to the end of the
    /// replacement. An empty replacement moves to the start of the removed
    /// range. On a storage-limit error, the edit may be partially applied and
    /// the caret resets to the start of the document. Other errors leave it in place.
    fn try_replace(
        &mut self,
        offset: TextOffset<ByteUnit>,
        text: &str,
    ) -> Result<Box<str>, ReplaceTextError>;

    /// Insert text at the caret and move past it.
    fn try_insert(&mut self, text: &str) -> Result<(), ReplaceTextError> {
        self.try_replace(ByteUnit::offset(0), text).map(|_| ())
    }
}

/// A text model that can open a read cursor at a coordinate in `U`.
pub trait CursorAt<U: TextUnit> {
    /// The read cursor borrowed from this model.
    type Cursor<'a>: ReadTextCursor<U>
    where
        Self: 'a;

    /// Borrow the model and start a read cursor at a valid scalar boundary.
    fn cursor_at(&self, position: AbsolutePosition<U>) -> Result<Self::Cursor<'_>, PositionError>;
}

/// A text model that can open a mutation cursor at a coordinate in `U`.
pub trait CursorMutAt<U: TextUnit> {
    /// The mutation cursor borrowed from this model.
    type CursorMut<'a>: EditTextCursor + SeekTextCursor<U>
    where
        Self: 'a;

    /// Mutably borrow the model and start a cursor at a valid scalar boundary.
    fn cursor_mut_at(
        &mut self,
        position: AbsolutePosition<U>,
    ) -> Result<Self::CursorMut<'_>, PositionError>;
}
