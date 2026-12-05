//! Character categories.
//!
//! The numeric values are TeX's (`tex.web:4088` gives `max_char_code=15`, and
//! the order matches the `cat_code` initialisation at `tex.web:4838`).  They are
//! load-bearing: the tokenizer's state machine indexes a 48-way switch with
//! `state + catcode`, and `\catcode` itself is a numeric primitive, so a
//! document can assign any of 0..=15 and expect the engine to behave.

use std::collections::BTreeMap;

/// A character's category code.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum Catcode {
    /// 0 — `\`: starts a control sequence.
    Escape = 0,
    /// 1 — `{`.
    BeginGroup = 1,
    /// 2 — `}`.
    EndGroup = 2,
    /// 3 — `$`.
    MathShift = 3,
    /// 4 — `&`.
    AlignTab = 4,
    /// 5 — end of line.
    EndLine = 5,
    /// 6 — `#`.
    Parameter = 6,
    /// 7 — `^`.
    Superscript = 7,
    /// 8 — `_`.
    Subscript = 8,
    /// 9 — ignored entirely (NUL by default).
    Ignored = 9,
    /// 10 — space.
    Space = 10,
    /// 11 — letters.
    Letter = 11,
    /// 12 — everything else.
    Other = 12,
    /// 13 — active characters, which are control sequences of one character.
    Active = 13,
    /// 14 — `%`: rest of the line is a comment.
    Comment = 14,
    /// 15 — DEL, and anything else the engine refuses to read.
    Invalid = 15,
}

/// `tex.web:4088`: the largest catcode for an individual character.
pub const MAX_CHAR_CODE: u8 = 15;

impl Catcode {
    /// The catcode with this numeric value, or `None` outside 0..=15.
    #[must_use]
    pub const fn from_u8(n: u8) -> Option<Self> {
        Some(match n {
            0 => Self::Escape,
            1 => Self::BeginGroup,
            2 => Self::EndGroup,
            3 => Self::MathShift,
            4 => Self::AlignTab,
            5 => Self::EndLine,
            6 => Self::Parameter,
            7 => Self::Superscript,
            8 => Self::Subscript,
            9 => Self::Ignored,
            10 => Self::Space,
            11 => Self::Letter,
            12 => Self::Other,
            13 => Self::Active,
            14 => Self::Comment,
            15 => Self::Invalid,
            _ => return None,
        })
    }

    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Whether a character with this catcode may appear in a control sequence
    /// name (`tex.web:7415`: the name is a run of `letter`s).
    #[must_use]
    pub const fn is_letter(self) -> bool {
        matches!(self, Self::Letter)
    }
}

/// The category table: TeX's 256-entry `cat_code` (`tex.web:4746`) plus the
/// sparse part above 255 that only `xetex` can reach.
///
/// The design is `docs/08` F7.  The array stays the whole pdfTeX table, so
/// the common lookup is still one index; `\catcode` on a scalar above 255
/// (addressable because `def_code` adds up to `biggest_usv`,
/// `xetex.web:27993`) goes into the map.  A code whose category is `Other`
/// -- the default -- is not stored at all, so a table that never sees one
/// costs nothing but an empty `BTreeMap`.
#[derive(Clone)]
pub struct CatcodeTable {
    codes: [Catcode; 256],
    above: BTreeMap<u32, Catcode>,
}

impl CatcodeTable {
    /// The table INITEX starts with (`tex.web:4838`).
    ///
    /// Note what is *not* here: `{`, `}`, `$`, `&`, `#`, `^` and `_` are all
    /// catcode 12 in INITEX.  `plain.tex` is what makes them structural, and a
    /// format built on INITEX alone must do the same.  Getting this wrong is a
    /// classic "it works with LaTeX and not with bare TeX" bug.
    #[must_use]
    pub fn initex() -> Self {
        let mut codes = [Catcode::Other; 256];
        codes[0] = Catcode::Ignored; // null_code
        codes[13] = Catcode::EndLine; // carriage_return
        codes[32] = Catcode::Space;
        codes[37] = Catcode::Comment; // '%'
        codes[92] = Catcode::Escape; // '\\'
        codes[127] = Catcode::Invalid; // invalid_code
        for c in b'A'..=b'Z' {
            codes[c as usize] = Catcode::Letter;
        }
        for c in b'a'..=b'z' {
            codes[c as usize] = Catcode::Letter;
        }
        Self {
            codes,
            above: BTreeMap::new(),
        }
    }

    /// INITEX plus the assignments `plain.tex` makes in its first twenty lines.
    ///
    /// Convenience for tests and for the plain-TeX personality; a real run gets
    /// here by *executing* `plain.tex`, not by calling this.
    #[must_use]
    pub fn plain() -> Self {
        let mut t = Self::initex();
        for (ch, cat) in [
            (b'{', Catcode::BeginGroup),
            (b'}', Catcode::EndGroup),
            (b'$', Catcode::MathShift),
            (b'&', Catcode::AlignTab),
            (b'#', Catcode::Parameter),
            (b'^', Catcode::Superscript),
            (b'_', Catcode::Subscript),
            (b'~', Catcode::Active),
            (11, Catcode::Superscript), // ^^K, uparrow
            (12, Catcode::Active),      // ^^L, form feed -> \\par
            (9, Catcode::Space),        // tab
        ] {
            t.codes[ch as usize] = cat;
        }
        t
    }

    /// The catcode of a character code, with the 256-entry array as the
    /// fast path.
    #[must_use]
    pub fn get(&self, code: u32) -> Catcode {
        match usize::try_from(code).ok().filter(|&i| i < 256) {
            Some(i) => self.codes[i],
            None => self.above.get(&code).copied().unwrap_or(Catcode::Other),
        }
    }

    /// Set a character's catcode.  Above 255 the entry is stored only when it
    /// differs from `Other`, which is what the map's default is.
    pub fn set(&mut self, code: u32, cat: Catcode) {
        match usize::try_from(code).ok().filter(|&i| i < 256) {
            Some(i) => self.codes[i] = cat,
            None if cat == Catcode::Other => {
                self.above.remove(&code);
            }
            None => {
                self.above.insert(code, cat);
            }
        }
    }

    /// The sparse part, in code order: what a format file has to store beyond
    /// the 256 bytes the array covers.
    pub fn above(&self) -> impl Iterator<Item = (u32, Catcode)> + '_ {
        self.above.iter().map(|(&code, &cat)| (code, cat))
    }

    /// A digest of the whole table, for the token cache key.
    ///
    /// `\catcode` can change between two otherwise identical reads of the same
    /// bytes, so a cached token list is only valid for one table state.
    #[must_use]
    pub fn digest(&self) -> u64 {
        // FNV-1a over 256 nibbles: cheap, and stable across runs (a HashMap
        // hash would not be).
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for c in self.codes {
            h ^= u64::from(c.as_u8());
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // The map is in code order, so the digest is stable across runs.
        for (code, cat) in &self.above {
            for byte in code.to_le_bytes() {
                h ^= u64::from(byte);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            h ^= u64::from(cat.as_u8());
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
}

impl Default for CatcodeTable {
    fn default() -> Self {
        Self::initex()
    }
}

// PORT STATUS: confidence=high todos=0 spec=none (table data; tex.web:4838)
