//! Tokens and control-sequence identity.

use crate::catcode::Catcode;
use crate::span::SourceSpan;
use std::collections::HashMap;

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
    Char(u8, Catcode),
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
    pub const fn as_char(self) -> Option<u8> {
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
/// (`tex.web:7436`).  None of the three collide, and `\csname` can only create
/// hashed names, so `\csname a\endcsname` is **not** `\a` and `\ifx` must be
/// able to tell.  Merging them would silently change the meaning of every
/// such test, which is why `intern_single` and `intern_active` are separate.
pub struct Interner {
    names: Vec<Box<[u8]>>,
    single: [Option<Cs>; 256],
    active: [Option<Cs>; 256],
    multi: HashMap<Box<[u8]>, Cs>,
}

impl Default for Interner {
    fn default() -> Self {
        // `[None; 256]` rather than a derived `Default`: arrays only derive it up
        // to 32 elements.
        Self {
            names: Vec::new(),
            single: [None; 256],
            active: [None; 256],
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
    pub fn intern_single(&mut self, ch: u8) -> Cs {
        if let Some(cs) = self.single[ch as usize] {
            return cs;
        }
        let cs = self.alloc(vec![ch].into());
        self.single[ch as usize] = Some(cs);
        cs
    }

    /// The id for a name of two or more characters — the hashed namespace.
    pub fn intern_multi(&mut self, name: &[u8]) -> Cs {
        if let Some(&cs) = self.multi.get(name) {
            return cs;
        }
        let boxed: Box<[u8]> = name.into();
        let cs = self.alloc(boxed.clone());
        self.multi.insert(boxed, cs);
        cs
    }

    /// The id for an active character — `active_base+c`, which is not the
    /// control symbol `\c` even though both are named by one character
    /// (tex.web:7436).
    pub fn intern_active(&mut self, ch: u8) -> Cs {
        if let Some(cs) = self.active[ch as usize] {
            return cs;
        }
        let cs = self.alloc(vec![ch].into());
        self.active[ch as usize] = Some(cs);
        cs
    }

    /// The id for a name, choosing the namespace the way `get_next` does: a
    /// name of one character is a control symbol, anything longer is hashed.
    pub fn intern(&mut self, name: &[u8]) -> Cs {
        match name {
            [ch] => self.intern_single(*ch),
            _ => self.intern_multi(name),
        }
    }

    fn alloc(&mut self, name: Box<[u8]>) -> Cs {
        let cs =
            Cs(u32::try_from(self.names.len()).expect("more than 4 billion control sequences"));
        self.names.push(name);
        cs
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
    pub fn names(&self) -> impl Iterator<Item = (Cs, &[u8], NameKind)> + '_ {
        self.names.iter().enumerate().map(move |(i, name)| {
            let cs = Cs(i as u32);
            let kind = match name.as_ref() {
                [ch] if self.active[usize::from(*ch)] == Some(cs) => NameKind::Active,
                [ch] if self.single[usize::from(*ch)] == Some(cs) => NameKind::Single,
                _ => NameKind::Multi,
            };
            (cs, &name[..], kind)
        })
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
