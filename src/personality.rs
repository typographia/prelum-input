//! Which TeX this run is.
//!
//! A *personality* is chosen once, before any state exists, and never changes:
//! it decides how bytes become characters, which primitive names are bound, and
//! (from phase 1 on) which font backend a name resolves to.  The design is
//! docs/12-opentype-and-xetex.md section 2, and the open decision that froze it
//! is F1 in docs/08-open-decisions.md.
//!
//! The values here are the part that the input layer and the format header
//! both need.  `pdftex` is the default because every existing document and
//! every byte gate runs under it.

/// Which engine a run behaves as.
///
/// The three differ in three places, in the order a run reaches them: how input
/// bytes become character codes (the lexer), which names are bound (the
/// primitive table's mask), and which metrics and glyphs a font has (phase 1).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[repr(u8)]
pub enum Personality {
    /// pdfTeX: one byte, one character, TFM metrics, DVI out.
    #[default]
    PdfTeX = 0,
    /// XeTeX: UTF-8 input, 16-bit glyph ids, XDV out.
    XeTeX = 1,
    /// LuaTeX: UTF-8 input, TFM metrics for the base engine, DVI out.
    LuaTeX = 2,
}

impl Personality {
    /// The personality a format header's byte names, or `None` when it names
    /// nothing.
    #[must_use]
    pub const fn from_u8(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::PdfTeX),
            1 => Some(Self::XeTeX),
            2 => Some(Self::LuaTeX),
            _ => None,
        }
    }

    /// The byte the format header stores.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Whether input bytes are UTF-8 rather than one character each.
    ///
    /// The lexer asks this once per character it reads; everything else asks
    /// it once, at construction.
    #[must_use]
    pub const fn is_unicode(self) -> bool {
        matches!(self, Self::XeTeX | Self::LuaTeX)
    }

    /// The name the CLI uses.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::PdfTeX => "pdftex",
            Self::XeTeX => "xetex",
            Self::LuaTeX => "luatex",
        }
    }

    /// The personality a CLI name selects, or `None` when the name is not one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "pdftex" => Some(Self::PdfTeX),
            "xetex" => Some(Self::XeTeX),
            "luatex" => Some(Self::LuaTeX),
            _ => None,
        }
    }
}
