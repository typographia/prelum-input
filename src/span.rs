//! Where a token came from.
//!
//! Spec §6.3 rule 5: every scene op carries a source span, because that is what
//! makes error reporting and incremental re-rendering possible.  The span has
//! to be attached at the token, before anything else can lose it.

/// Identifies a source within one engine instance.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct SourceId(pub u32);

/// A half-open byte range `[start, end)` in a source.
///
/// Offsets are absolute in the source, so a span survives the line buffer being
/// refilled — the tokenizer works on one line at a time, but a span must not
/// become meaningless the moment the line ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SourceSpan {
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
}

impl SourceSpan {
    /// A span that points nowhere: synthetic tokens (\par inserted at a blank
    /// line, a macro's end marker) have no byte range of their own.
    pub const SYNTHETIC: Self = Self {
        source: SourceId(u32::MAX),
        start: 0,
        end: 0,
    };

    #[must_use]
    pub fn new(source: SourceId, start: u32, end: u32) -> Self {
        Self { source, start, end }
    }

    #[must_use]
    pub fn len(self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.end <= self.start
    }

    #[must_use]
    pub fn is_synthetic(self) -> bool {
        self.source.0 == u32::MAX
    }
}

// PORT STATUS: confidence=high todos=0 spec=none (value type)
