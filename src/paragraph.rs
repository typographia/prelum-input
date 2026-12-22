//! Paragraph slicing and content-defined chunking.
//!
//! A paragraph region is a byte range between structurally safe paragraph
//! boundaries: a blank line (only spaces/tabs on the line) at base structural
//! depth or an explicit `\par` control word at base structural depth.  The
//! splitter is pure and deterministic and works on raw source bytes.
//!
//! Structural tracking is intentionally lexical and conservative:
//!
//! - `{` / `}` maintain a brace depth; `\{` and `\}` are escapes and do not
//!   change it.  Unmatched braces keep the depth above zero, so no paragraph
//!   cut is reported until they balance (or to EOF if they never do).
//! - `%` outside verbatim starts a comment that runs to the end of the line;
//!   braces, `\par`, and blank lines inside comments are ignored.  A line with
//!   only a comment is not a blank line.
//! - `\if...` control words open a conditional and `\fi` closes one; blank
//!   lines and `\par` inside a conditional do not cut.  This is a lexical
//!   balance, not conditional evaluation: `\else`/`\or` do not change depth,
//!   and branches are not skipped.  Any control word beginning with `if`
//!   (except LaTeX's `\iff`) is treated as a conditional opener, including
//!   custom `\newif` names; `\fi` closes the innermost one.
//! - `\begin{verbatim}`, `\begin{verbatim*}`, `\begin{Verbatim}` and
//!   `\begin{lstlisting}` suppress all structure until their matching
//!   `\end{...}`; inline `\verb|...|` / `\verb*|...|` is skipped through its
//!   delimiter on the same line.  Verbatim-like environments outside that
//!   list are not recognised.
//!
//! Known limitations: the splitter does not expand macros or conditionals, does
//! not follow `\input`/`\include` (run it per file/source), does not track
//! catcode changes or `\makeatletter`, and does not know package-specific
//! paragraph commands (`\end`-like macro effects beyond `\par`).  Runs of blank
//! lines are coalesced into one boundary, and leading blank lines are kept in
//! the first region rather than producing an empty region.
//!
//! For long regions (for example a large macro file or a huge paragraph), use
//! [`content_defined_chunks`] to get deterministic, content-addressed cut
//! points independent of absolute offsets.

use std::ops::Range;

/// A half-open paragraph-sized byte region.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ParagraphRegion {
    start: usize,
    end: usize,
}

impl ParagraphRegion {
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    #[must_use]
    pub const fn start(self) -> usize {
        self.start
    }

    #[must_use]
    pub const fn end(self) -> usize {
        self.end
    }

    #[must_use]
    pub fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.end <= self.start
    }

    #[must_use]
    pub fn range(self) -> Range<usize> {
        self.start..self.end
    }

    /// The region's bytes from the source it was sliced from.
    #[must_use]
    pub fn bytes(self, source: &[u8]) -> &[u8] {
        &source[self.range()]
    }
}

/// Split `bytes` into paragraph regions that partition the input.
///
/// Empty input produces no regions.  A region ends immediately after the blank
/// line or `\par` that closes it at base structural depth; the final region
/// ends at the end of input.  A document with no qualifying boundary is one
/// region.
#[must_use]
pub fn split_paragraphs(bytes: &[u8]) -> Vec<ParagraphRegion> {
    let cuts = scan_paragraph_cuts(bytes);
    let mut regions = Vec::new();
    let mut start = 0usize;
    for cut in cuts {
        if cut > start && cut < bytes.len() {
            regions.push(ParagraphRegion::new(start, cut));
            start = cut;
        }
    }
    if start < bytes.len() {
        regions.push(ParagraphRegion::new(start, bytes.len()));
    }
    regions
}

/// Internal cut offsets: the start of every paragraph region after the first.
///
/// Empty when the input is empty or forms a single region.
#[must_use]
pub fn paragraph_cuts(bytes: &[u8]) -> Vec<usize> {
    split_paragraphs(bytes)
        .into_iter()
        .skip(1)
        .map(ParagraphRegion::start)
        .collect()
}

fn scan_paragraph_cuts(bytes: &[u8]) -> Vec<usize> {
    let mut scanner = ParagraphScanner {
        bytes,
        i: 0,
        cuts: Vec::new(),
        brace_depth: 0,
        conditional_depth: 0,
        verbatim_end: None,
        line_start: 0,
        line_blank: true,
        pending_blank: false,
        region_start: 0,
        region_has_content: false,
    };
    scanner.run();
    scanner.cuts
}

/// Verbatim-like environments recognised by the lexical splitter.
const VERBATIM_ENVS: &[(&[u8], &[u8])] = &[
    (b"\\begin{verbatim}", b"\\end{verbatim}"),
    (b"\\begin{verbatim*}", b"\\end{verbatim*}"),
    (b"\\begin{Verbatim}", b"\\end{Verbatim}"),
    (b"\\begin{lstlisting}", b"\\end{lstlisting}"),
];

struct ParagraphScanner<'a> {
    bytes: &'a [u8],
    i: usize,
    cuts: Vec<usize>,
    brace_depth: usize,
    conditional_depth: usize,
    verbatim_end: Option<&'static [u8]>,
    line_start: usize,
    line_blank: bool,
    pending_blank: bool,
    region_start: usize,
    region_has_content: bool,
}

impl<'a> ParagraphScanner<'a> {
    fn run(&mut self) {
        while self.i < self.bytes.len() {
            if let Some(line_break_len) = line_break_len(self.bytes, self.i) {
                if self.verbatim_end.is_none()
                    && self.line_blank
                    && self.brace_depth == 0
                    && self.conditional_depth == 0
                {
                    self.pending_blank = true;
                }
                self.i += line_break_len;
                self.line_start = self.i;
                self.line_blank = true;
                continue;
            }

            if let Some(end) = self.verbatim_end {
                if self.bytes[self.i..].starts_with(end) {
                    self.mark_content();
                    self.i += end.len();
                    self.verbatim_end = None;
                    continue;
                }
                let b = self.bytes[self.i];
                if b != b' ' && b != b'\t' {
                    self.mark_content();
                }
                self.i += 1;
                continue;
            }

            match self.bytes[self.i] {
                b'%' => {
                    self.mark_content();
                    self.i += 1;
                    while self.i < self.bytes.len()
                        && !matches!(self.bytes[self.i], b'\n' | b'\r')
                    {
                        self.i += 1;
                    }
                }
                b'\\' => self.scan_control(),
                b' ' | b'\t' => {
                    self.i += 1;
                }
                b'{' => {
                    self.mark_content();
                    self.brace_depth += 1;
                    self.i += 1;
                }
                b'}' => {
                    self.mark_content();
                    self.brace_depth = self.brace_depth.saturating_sub(1);
                    self.i += 1;
                }
                _ => {
                    self.mark_content();
                    self.i += 1;
                }
            }
        }
    }

    fn mark_content(&mut self) {
        if self.line_blank {
            self.line_blank = false;
            if self.verbatim_end.is_none() && self.pending_blank {
                self.pending_blank = false;
                if self.region_has_content
                    && self.line_start > self.region_start
                    && self.line_start < self.bytes.len()
                {
                    if self.cuts.last() != Some(&self.line_start) {
                        self.cuts.push(self.line_start);
                    }
                    self.region_start = self.line_start;
                    self.region_has_content = false;
                }
            }
        }
        self.region_has_content = true;
    }

    fn scan_control(&mut self) {
        self.mark_content();
        for &(begin, end) in VERBATIM_ENVS {
            if self.bytes[self.i..].starts_with(begin) {
                self.i += begin.len();
                self.verbatim_end = Some(end);
                return;
            }
        }

        let name_start = self.i + 1;
        if name_start >= self.bytes.len() {
            self.i += 1;
            return;
        }

        if !self.bytes[name_start].is_ascii_alphabetic() {
            if matches!(self.bytes[name_start], b'\n' | b'\r') {
                self.i += 1;
            } else {
                self.i = name_start + 1;
            }
            return;
        }

        let mut j = name_start;
        while j < self.bytes.len() && self.bytes[j].is_ascii_alphabetic() {
            j += 1;
        }
        let name = &self.bytes[name_start..j];

        if name == b"verb" {
            let mut k = j;
            if self.bytes.get(k) == Some(&b'*') {
                k += 1;
            }
            if let Some(&delimiter) = self.bytes.get(k) {
                if !matches!(delimiter, b'\n' | b'\r') {
                    k += 1;
                    while k < self.bytes.len()
                        && self.bytes[k] != delimiter
                        && !matches!(self.bytes[k], b'\n' | b'\r')
                    {
                        k += 1;
                    }
                    if k < self.bytes.len() && self.bytes[k] == delimiter {
                        k += 1;
                    }
                    self.i = k;
                    return;
                }
            }
            self.i = j;
            return;
        }

        if name == b"par" {
            if self.brace_depth == 0 && self.conditional_depth == 0 {
                self.explicit_cut(j);
            }
        } else if name == b"fi" {
            self.conditional_depth = self.conditional_depth.saturating_sub(1);
        } else if name.starts_with(b"if") && name != b"iff" {
            self.conditional_depth += 1;
        }
        self.i = j;
    }

    fn explicit_cut(&mut self, at: usize) {
        self.pending_blank = false;
        if at > self.region_start && at < self.bytes.len() {
            if self.cuts.last() != Some(&at) {
                self.cuts.push(at);
            }
            self.region_start = at;
            self.region_has_content = false;
        }
    }
}

fn line_break_len(bytes: &[u8], i: usize) -> Option<usize> {
    match bytes.get(i)? {
        b'\n' => Some(1),
        b'\r' => {
            if bytes.get(i + 1) == Some(&b'\n') {
                Some(2)
            } else {
                Some(1)
            }
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- chunks

/// Configuration for content-defined chunking.
///
/// `cut_bits` is the number of low bits of the mixed rolling hash that must be
/// zero for a hash cut: `12` gives an average spacing of 4096 bytes.  `window`
/// is the rolling hash window size.  `min_chunk` and `max_chunk` bound chunk
/// sizes; invalid values are clamped by [`content_defined_chunks`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ChunkConfig {
    pub min_chunk: usize,
    pub max_chunk: usize,
    pub window: usize,
    pub cut_bits: u32,
}

impl ChunkConfig {
    /// A conservative default for long TeX source regions: 1 KiB minimum,
    /// 64 KiB maximum, 32-byte rolling window, 4 KiB average target.
    pub const DEFAULT: Self = Self {
        min_chunk: 1024,
        max_chunk: 65_536,
        window: 32,
        cut_bits: 12,
    };

    #[must_use]
    pub const fn new(min_chunk: usize, max_chunk: usize, window: usize, cut_bits: u32) -> Self {
        Self {
            min_chunk,
            max_chunk,
            window,
            cut_bits,
        }
    }
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A half-open content-defined chunk range within the sliced input.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Chunk {
    start: usize,
    end: usize,
}

impl Chunk {
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    #[must_use]
    pub const fn start(self) -> usize {
        self.start
    }

    #[must_use]
    pub const fn end(self) -> usize {
        self.end
    }

    #[must_use]
    pub fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.end <= self.start
    }

    #[must_use]
    pub fn range(self) -> Range<usize> {
        self.start..self.end
    }

    #[must_use]
    pub fn bytes(self, source: &[u8]) -> &[u8] {
        &source[self.range()]
    }
}

/// Split `bytes` into deterministic content-defined chunks.
///
/// The cut hash is a polynomial rolling hash over the last `window` bytes
/// (independent of absolute position), passed through a SplitMix64 finalizer.
/// A hash cut is taken once a chunk is at least `min_chunk` bytes long, and a
/// chunk is always cut at `max_chunk`; the final chunk is whatever remains.
/// Empty input yields no chunks.  Chunk offsets are relative to `bytes`, so
/// slice a long paragraph region first and add its start offset if absolute
/// offsets are needed.
#[must_use]
pub fn content_defined_chunks(bytes: &[u8], config: ChunkConfig) -> Vec<Chunk> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let min_chunk = config.min_chunk.max(1);
    let max_chunk = config.max_chunk.max(min_chunk);
    let window = config.window.max(1);
    let mask = match config.cut_bits {
        0 => 0u64,
        1..=63 => (1u64 << config.cut_bits) - 1,
        _ => u64::MAX,
    };

    const BASE: u64 = 0x0000_0100_0000_01b3;
    let mut outgoing_coeff = 1u64;
    for _ in 1..window {
        outgoing_coeff = outgoing_coeff.wrapping_mul(BASE);
    }

    let mut chunks = Vec::new();
    let mut chunk_start = 0usize;
    let mut hash = 0u64;
    for (i, &byte) in bytes.iter().enumerate() {
        if i >= window {
            let outgoing = u64::from(bytes[i - window]);
            hash = hash.wrapping_sub(outgoing.wrapping_mul(outgoing_coeff));
        }
        hash = hash.wrapping_mul(BASE).wrapping_add(u64::from(byte));

        let len = i + 1 - chunk_start;
        let content_cut =
            len >= min_chunk && i + 1 >= window && (mix64(hash) & mask) == 0;
        let forced_cut = len >= max_chunk;
        if content_cut || forced_cut {
            chunks.push(Chunk::new(chunk_start, i + 1));
            chunk_start = i + 1;
        }
    }
    if chunk_start < bytes.len() {
        chunks.push(Chunk::new(chunk_start, bytes.len()));
    }
    chunks
}

/// [`content_defined_chunks`] with [`ChunkConfig::DEFAULT`].
#[must_use]
pub fn content_defined_chunks_default(bytes: &[u8]) -> Vec<Chunk> {
    content_defined_chunks(bytes, ChunkConfig::DEFAULT)
}

fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}
