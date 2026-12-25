//! Where the bytes come from.
//!
//! A source is held in memory as a whole.  That is deliberate: TeX's input
//! files are small, offsets into them are what a `SourceSpan` points at, and
//! the wasm build has no filesystem anyway — it gets a content-addressed blob.
//! Streaming from a reader would buy nothing and cost the ability to seek.

use std::io;
use std::path::Path;

use crate::span::SourceId;

/// Name and source line of the synthetic end-of-input marker a tracked
/// source appends after its last real line.  The lexer recognizes the line
/// by its bytes before applying catcodes, so `\@sanitize` cannot turn the
/// marker into ordinary characters that a message would print.
pub const SYNTHETIC_EOF_NAME: &[u8] = b"prelumeofsentinelinternal";
pub const SYNTHETIC_EOF_LINE: &[u8] = b"\\prelumeofsentinelinternal";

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

    /// Whether this line is a source's synthetic end-of-input marker.
    ///
    /// The default is `false`; a source that appends a marker line can opt in
    /// so the lexer emits it as a control sequence without tokenizing its
    /// bytes under the current catcodes.
    fn synthetic_eof_marker(&self, _line: &[u8]) -> bool {
        false
    }

    /// Whether this is a file TeX names in the transcript.
    ///
    /// A token list or a `\scantokens` buffer is read like a file but is not
    /// one: `start_input` prints `(` and the name only for a real file
    /// (tex.web:10392), and the matching `)` comes from `end_file_reading`
    /// (tex.web:7572).
    fn is_file(&self) -> bool {
        false
    }
}

/// A file the transcript must name, in the order TeX opens and closes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileEvent {
    Open { id: SourceId, name: String },
    Close { id: SourceId },
}

/// Bytes in memory.
pub struct BytesSource {
    name: String,
    data: Vec<u8>,
    pos: usize,
    file: bool,
}

impl BytesSource {
    #[must_use]
    pub fn new(name: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            name: name.into(),
            data: data.into(),
            pos: 0,
            file: false,
        }
    }

    /// Bytes that are a file, so the transcript names them.
    #[must_use]
    pub fn file(name: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            file: true,
            ..Self::new(name, data)
        }
    }

    pub fn from_path(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let data = std::fs::read(path)?;
        Ok(Self::file(path.display().to_string(), data))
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
        // input_ln drops trailing blanks from each line (tex.web:955): they
        // are not tokens, even under catcodes that keep spaces (verbatim).
        while out.last() == Some(&b' ') {
            out.pop();
        }
        Ok(Some(start))
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn is_file(&self) -> bool {
        self.file
    }
}

// PORT STATUS: confidence=high todos=0 spec=none (I/O boundary)
