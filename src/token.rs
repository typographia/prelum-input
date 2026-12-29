//! Tokens and control-sequence identity.

use crate::catcode::Catcode;
use crate::span::SourceSpan;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// A control sequence, interned to a dense index.
///
/// Spec §7.3: a control sequence is a `u32`, and the equivalence table is a
/// `Vec` indexed by it.  Name lookup happens once, at definition or first use,
/// and never on the hot path.
///
/// Index 0 is the null control sequence — what `` at the end of a line
/// produces, and what `\csname\endcsname` yields when the name is undefined.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Cs(u32);

impl Cs {
    pub const NULL: Self = Self(0);

    #[must_use]
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// A token.
///
/// TeX packs this into a `halfword` with `cs_token_flag`; an enum is clearer and
/// costs four bytes.  `Param` is not produced by the tokenizer — it appears when
/// a macro body is scanned, where `#1` becomes a parameter token.
///
/// An active character is returned as `Char(c, Active)`, not as the control
/// sequence it names.  TeX makes the conversion inside `get_next`
/// (`tex.web:7395`) because it has `eqtb` there; the two live in different
/// namespaces (an active `~` is `active_base+"~"`, which is not the same
/// location as `\~`), so L1 — where both namespaces exist — is the right place
/// to make it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Token {
    /// A character with the catcode it had when it was read.
    ///
    /// Under `pdftex` the character is one byte; under `xetex` it is the
    /// Unicode scalar the UTF-8 sequence spelled.  `char` rather than `u8`
    /// is the whole of the difference: a `char` is a scalar by construction,
    /// so a malformed sequence cannot be a character token, and the code is
    /// still what `Glyph.ch` (`u32`) carries above the tokenizer.
    Char(char, Catcode),
    /// A control sequence.
    Cs(Cs),
    /// A parameter reference `#1`..`#9` inside a macro body, numbered 1..=9.
    ///
    /// `##` is not a parameter: it is stored as a literal `#` character token,
    /// which is what TeX does (`tex.web` `scan_macro_body`), and what makes
    /// substitution a straight copy.
    Param(u8),
    /// The marker `\noexpand` puts in front of the token it protects
    /// (tex.web:7718, `frozen_dont_expand`).
    ///
    /// It is a token of its own so that it can be stored in a macro body and
    /// compared by `\ifx`, as TeX's marker can: the reader takes the token
    /// after it as it is, without expanding it, and the marker is gone.
    /// `\edef\x{\noexpand\a}` is `\a`, and `\noexpand\noexpand\a`
    /// leaves the second `\noexpand` in the body, which is what pdftex
    /// stores.
    DontExpand,
}

impl Token {
    #[must_use]
    pub const fn catcode(self) -> Option<Catcode> {
        match self {
            Self::Char(_, c) => Some(c),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_char(self) -> Option<char> {
        match self {
            Self::Char(c, _) => Some(c),
            _ => None,
        }
    }
}

/// A token together with the span it came from.
///
/// Token lists carry spans because a token that came out of a macro body has no
/// position on the current line: its position is the one it was written at.
pub type Spanned = (Token, SourceSpan);

/// The namespace a control-sequence name lives in.
///
/// TeX keeps three: single-character control symbols (`single_base`), hashed
/// names of two or more characters (`hash_base`), and active characters
/// (`active_base`).  An active `~` is not the control symbol `\~`, so `\let~`
/// and `\let\~` write to different slots (tex.web:7430).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameKind {
    /// A control symbol: `\a`, `\~`, `\ `.
    Single,
    /// A hashed name: `\alpha`, and whatever `\csname` makes.
    Multi,
    /// An active character, after `\catcode`\~=13.
    Active,
}

/// The control-sequence name table.
///
/// Names are byte strings: a multiletter name is its letters, a control symbol
/// is its single character.
///
/// There are three namespaces, because TeX has three.  A name scanned from the
/// input as one character — `\a`, `\~`, `\ ` — is `single_base+c`
/// (`tex.web:7430`); a name of two or more letters is hashed by `id_lookup`
/// (`tex.web:7470`); and an active character is `active_base+c`
/// (`tex.web:7436`).  `\csname` follows the same rule for a one-character
/// name (`tex.web:7783`), so `\csname a\endcsname` **is** `\a`; an active
/// character still gets its own namespace because `\csname ~\endcsname` is
/// the control symbol, not the active `~`.  XeTeX keeps one single-character
/// slot per BMP scalar; a scalar above the BMP needs two UTF-16 units, so it
/// is hashed like a multiletter name (xetex.web:8683-8689).
pub struct Interner {
    names: Vec<Rc<[u8]>>,
    /// The single-character namespace for 0..=255, and the sparse one above
    /// it.  A character token's code is a Unicode scalar under `xetex`, so
    /// the table is unbounded; keeping 0..=255 as an array leaves the common
    /// path one index (docs/08 F1).
    single: [Option<Cs>; 256],
    single_wide: BTreeMap<u32, Cs>,
    active: [Option<Cs>; 256],
    active_wide: BTreeMap<u32, Cs>,
    multi: HashMap<Rc<[u8]>, Cs>,
}

/// The character a name of one character names: its byte for 0..=255, or the
/// scalar its UTF-8 bytes spell.  `None` for a name that is not exactly one
/// character, which is what makes a hashed name hashed.
pub fn name_code(name: &[u8]) -> Option<u32> {
    match name {
        [] => None,
        [byte] => Some(u32::from(*byte)),
        _ => {
            let text = std::str::from_utf8(name).ok()?;
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c as u32),
                _ => None,
            }
        }
    }
}

/// Append the bytes a character code is stored as: itself below 256, UTF-8
/// above it.  A `\csname` building a name from characters reads UTF-8 under
/// `xetex`, so the same character names the same control sequence either way.
pub fn push_char_code(out: &mut Vec<u8>, code: u32) {
    if code < 256 {
        out.push(u8::try_from(code).expect("below 256"));
    } else {
        let c = char::from_u32(code).unwrap_or('\u{FFFD}');
        let mut buf = [0u8; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
}

/// The bytes an interner stores for a single-character name: the byte itself
/// below 256, and UTF-8 above it.
fn name_of_code(code: u32) -> Rc<[u8]> {
    if code < 256 {
        Rc::from([u8::try_from(code).expect("below 256")].as_slice())
    } else {
        let c = char::from_u32(code).unwrap_or('\u{FFFD}');
        let mut buf = [0u8; 4];
        Rc::from(c.encode_utf8(&mut buf).as_bytes())
    }
}

impl Default for Interner {
    fn default() -> Self {
        // `[None; 256]` rather than a derived `Default`: arrays only derive it up
        // to 32 elements.
        Self {
            names: Vec::new(),
            single: [None; 256],
            single_wide: BTreeMap::new(),
            active: [None; 256],
            active_wide: BTreeMap::new(),
            multi: HashMap::new(),
        }
    }
}

impl Interner {
    #[must_use]
    pub fn new() -> Self {
        let mut this = Self::default();
        // Cs::NULL, the empty name.
        this.intern_multi(b"");
        this
    }

    /// The id for a name of one character, allocating one if necessary.
    pub fn intern_single(&mut self, ch: u32) -> Cs {
        if let Some(cs) = self.single_slot(ch) {
            return cs;
        }
        let cs = self.alloc(name_of_code(ch));
        self.set_single(ch, cs);
        cs
    }

    fn single_slot(&self, ch: u32) -> Option<Cs> {
        match usize::try_from(ch).ok().filter(|&i| i < 256) {
            Some(i) => self.single[i],
            None => self.single_wide.get(&ch).copied(),
        }
    }

    fn set_single(&mut self, ch: u32, cs: Cs) {
        match usize::try_from(ch).ok().filter(|&i| i < 256) {
            Some(i) => self.single[i] = Some(cs),
            None => {
                self.single_wide.insert(ch, cs);
            }
        }
    }

    /// The id for a name of two or more characters — the hashed namespace.
    pub fn intern_multi(&mut self, name: &[u8]) -> Cs {
        if let Some(&cs) = self.multi.get(name) {
            return cs;
        }
        let shared: Rc<[u8]> = Rc::from(name);
        let cs = self.alloc(Rc::clone(&shared));
        self.multi.insert(shared, cs);
        cs
    }

    /// The id for an active character — `active_base+c`, which is not the
    /// control symbol `\c` even though both are named by one character
    /// (tex.web:7436).
    pub fn intern_active(&mut self, ch: u32) -> Cs {
        if let Some(cs) = self.active_slot(ch) {
            return cs;
        }
        let cs = self.alloc(name_of_code(ch));
        self.set_active(ch, cs);
        cs
    }

    fn active_slot(&self, ch: u32) -> Option<Cs> {
        match usize::try_from(ch).ok().filter(|&i| i < 256) {
            Some(i) => self.active[i],
            None => self.active_wide.get(&ch).copied(),
        }
    }

    fn set_active(&mut self, ch: u32, cs: Cs) {
        match usize::try_from(ch).ok().filter(|&i| i < 256) {
            Some(i) => self.active[i] = Some(cs),
            None => {
                self.active_wide.insert(ch, cs);
            }
        }
    }

    /// The id for a name built from characters read out of the document
    /// (`\csname`).  Under `xetex` a name of one scalar is the control
    /// symbol of that scalar even though its UTF-8 form is several bytes.
    pub fn intern_text(&mut self, name: &[u8], unicode: bool) -> Cs {
        if unicode {
            if let Some(code) = name_code(name) {
                // One UTF-16 unit: the single-character namespace.  A
                // non-BMP scalar is two units and XeTeX hashes it.
                return if code <= 0xFFFF {
                    self.intern_single(code)
                } else {
                    self.intern_multi(name)
                };
            }
            return self.intern_multi(name);
        }
        self.intern(name)
    }

    /// The id for a name, choosing the namespace the way `get_next` does: a
    /// name of one character is a control symbol, anything longer is hashed.
    pub fn intern(&mut self, name: &[u8]) -> Cs {
        match name {
            [ch] => self.intern_single(u32::from(*ch)),
            _ => self.intern_multi(name),
        }
    }

    fn alloc(&mut self, name: Rc<[u8]>) -> Cs {
        let cs =
            Cs(u32::try_from(self.names.len()).expect("more than 4 billion control sequences"));
        self.names.push(name);
        cs
    }

    /// The control sequence already interned under `name` in the single
    /// character namespace, if any.
    #[must_use]
    pub fn lookup_single(&self, ch: u32) -> Option<Cs> {
        self.single_slot(ch)
    }

    /// The control sequence already interned under `name` in the hashed
    /// namespace, if any.
    #[must_use]
    pub fn lookup_multi(&self, name: &[u8]) -> Option<Cs> {
        self.multi.get(name).copied()
    }

    /// The name of `cs`, or the empty string for `Cs::NULL`.
    #[must_use]
    pub fn name(&self, cs: Cs) -> &[u8] {
        self.names.get(cs.0 as usize).map_or(b"", |n| n)
    }

    /// Every name, in id order, with the namespace it lives in.
    ///
    /// The namespace is reported rather than recomputed from the length
    /// because a loader may restore a name into any one of them, and a name
    /// that was hashed stays hashed when it is read back.
    /// A shared handle to one name, for callers that snapshot the table
    /// without copying its bytes.
    #[must_use]
    pub fn name_shared(&self, cs: Cs) -> Option<Rc<[u8]>> {
        self.names.get(cs.index() as usize).cloned()
    }

    pub fn names(&self) -> impl Iterator<Item = (Cs, &[u8], NameKind)> + '_ {
        self.names.iter().enumerate().map(move |(i, name)| {
            let cs = Cs(i as u32);
            let kind = self.kind(cs).unwrap_or(NameKind::Multi);
            (cs, &name[..], kind)
        })
    }

    /// The namespace `cs` lives in, or `None` when it names nothing.
    ///
    /// A printer needs this because the three print differently: an active
    /// character prints as itself, with no escape in front of it
    /// (tex.web:5624), while a control symbol and a hashed name print through
    /// `print_esc` (tex.web:1594).
    #[must_use]
    pub fn kind(&self, cs: Cs) -> Option<NameKind> {
        let name = self.name(cs);
        if name.is_empty() {
            return None;
        }
        if let Some(ch) = name_code(name) {
            if self.active_slot(ch) == Some(cs) {
                return Some(NameKind::Active);
            }
            if self.single_slot(ch) == Some(cs) {
                return Some(NameKind::Single);
            }
        }
        Some(NameKind::Multi)
    }

    /// The id at `index`, if a name has been interned there.
    ///
    /// A loader needs this because `Cs` has no public constructor: an index
    /// from a file is not trusted until it is known to name something.
    #[must_use]
    pub fn cs(&self, index: u32) -> Option<Cs> {
        (usize::try_from(index).ok()? < self.names.len()).then_some(Cs(index))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

// PORT STATUS: confidence=high todos=0 spec=none (identity, not behaviour)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interned_multi_name_is_shared_between_tables() {
        let mut interner = Interner::new();
        let cs = interner.intern_multi(b"alpha");
        let stored = &interner.names[cs.index() as usize];
        let key = interner
            .multi
            .keys()
            .find(|key| key.as_ref() == b"alpha")
            .expect("the hashed namespace holds the name");
        assert!(Rc::ptr_eq(stored, key));
        assert_eq!(interner.intern_multi(b"alpha"), cs);
        assert_eq!(interner.name(cs), b"alpha");
    }
}
