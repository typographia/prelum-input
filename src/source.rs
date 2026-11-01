//! Where the bytes come from.
//!
//! A source is held in memory as a whole.  That is deliberate: TeX's input
//! files are small, offsets into them are what a `SourceSpan` points at, and
//! the wasm build has no filesystem anyway — it gets a content-addressed blob.
//! Streaming from a reader would buy nothing and cost the ability to seek.

use std::io;
use std::path::Path;

/// A file, a string, or a blob from a `FileProvider`.
pub trait Source {
    /// Read the next line, without its terminator.
    ///
    /// Returns the byte offset the line starts at, or `None` at end of input.
    /// `\r\n`, `\n` and `\r` all terminate a line; the terminator is not
    /// part of the line, because TeX appends `\endlinechar` itself.
    fn read_line(&mut self, out: &mut Vec<u8>) -> io::Result<Option<u32>>;

    /// A name for diagnostics.
    fn name(&self) -> &str;
}

/// Bytes in memory.
pub struct BytesSource {
    name: String,
    data: Vec<u8>,
    pos: usize,
}

impl BytesSource {
    #[must_use]
    pub fn new(name: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            name: name.into(),
            data: data.into(),
            pos: 0,
        }
    }

    pub fn from_path(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let data = std::fs::read(path)?;
        Ok(Self::new(path.display().to_string(), data))
    }

    /// The whole content, for diagnostics and tests.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

impl Source for BytesSource {
    fn read_line(&mut self, out: &mut Vec<u8>) -> io::Result<Option<u32>> {
        if self.pos >= self.data.len() {
            return Ok(None);
        }
        let start = u32::try_from(self.pos).unwrap_or(u32::MAX);
        out.clear();
        while self.pos < self.data.len() {
            let b = self.data[self.pos];
            self.pos += 1;
            match b {
                b'\n' => break,
                b'\r' => {
                    if self.pos < self.data.len() && self.data[self.pos] == b'\n' {
                        self.pos += 1;
                    }
                    break;
                }
                _ => out.push(b),
            }
        }
        Ok(Some(start))
    }

    fn name(&self) -> &str {
        &self.name
    }
}

// PORT STATUS: confidence=high todos=0 spec=none (I/O boundary)
