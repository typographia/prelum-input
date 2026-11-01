//! Character categories.
//!
//! The numeric values are TeX's (`tex.web:4088` gives `max_char_code=15`, and
//! the order matches the `cat_code` initialisation at `tex.web:4838`).  They are
//! load-bearing: the tokenizer's state machine indexes a 48-way switch with
//! `state + catcode`, and `\\catcode` itself is a numeric primitive, so a
//! document can assign any of 0..=15 and expect the engine to behave.

/// A character's category code.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum Catcode {
    /// 0 — `\\`: starts a control sequence.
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

/// The 256-entry category table, indexed by byte.
///
/// This is TeX's `cat_code` array (`tex.web:4746`), which is part of `eqtb` and
/// therefore grouped, saved and restored by `\\begingroup`.
#[derive(Clone)]
pub struct CatcodeTable {
    codes: [Catcode; 256],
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
        Self { codes }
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

    #[must_use]
    pub fn get(&self, byte: u8) -> Catcode {
        self.codes[byte as usize]
    }

    pub fn set(&mut self, byte: u8, cat: Catcode) {
        self.codes[byte as usize] = cat;
    }

    /// A digest of the whole table, for the token cache key.
    ///
    /// `\\catcode` can change between two otherwise identical reads of the same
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
        h
    }
}

impl Default for CatcodeTable {
    fn default() -> Self {
        Self::initex()
    }
}

// PORT STATUS: confidence=high todos=0 spec=none (table data; tex.web:4838)
