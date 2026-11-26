//! Load and write complete UTF-8 documents.

use std::io::{self, Read, Write};

/// Construct a text model by reading UTF-8 text from a standard reader.
pub trait LoadFromReader: Sized {
    /// Read the complete input and construct the model.
    fn try_from_reader(reader: impl Read) -> io::Result<Self>;
}

/// Write a model's complete UTF-8 document to a standard writer.
pub trait WriteText {
    /// Write the complete document, propagating writer errors.
    fn try_write_to(&self, writer: impl Write) -> io::Result<()>;
}
