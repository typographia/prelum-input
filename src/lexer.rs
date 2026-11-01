//! The tokenizer.
//!
//! This is `get_next` (`tex.web:7237`) without the parts that belong to later
//! layers: no macros, no `\\expandafter`, no eqtb lookup.  It turns bytes into
//! tokens and tracks the three-state machine that decides where spaces, `\\par`
//! and control-sequence names come from.
//!
//! The behaviour is specified in `spec/lexer.allium`; `allium plan` derives the
//! test matrix from it, and `tests/lexer.rs` answers each obligation by name.

use crate::catcode::{Catcode, CatcodeTable};
use crate::source::Source;
use crate::span::{SourceId, SourceSpan};
use crate::token::{Cs, Interner, Token};

/// TeX's `state` (`tex.web:6517`), minus `token_list`, which belongs to the
/// expansion layer: here we only ever read from a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// At the start of a line: nothing but spaces seen since the last one.
    NewLine,
    /// In the middle of a line: spaces are significant.
    MidLine,
    /// Just after a space or a control sequence: further spaces are ignored.
    SkipBlanks,
}

struct Level {
    source: Box<dyn Source>,
    buf: Vec<u8>,
    loc: usize,
    /// One past the last character, which is always the endline character.
    /// TeX instead keeps `limit` as the index *of* that character; the two
    /// differ by one, and every guard below is written for this convention.
    limit: usize,
    line_start: u32,
    endlinechar: Option<u8>,
    id: SourceId,
}

/// Bytes to tokens.
pub struct Lexer {
    catcodes: CatcodeTable,
    interner: Interner,
    levels: Vec<Level>,
    state: State,
    align_state: i32,
    par: Cs,
    span: SourceSpan,
    next_id: u32,
}

impl Lexer {
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        let mut interner = Interner::new();
        // `\\par` is hashed, not a control symbol: three letters.
        let par = interner.intern_multi(b"par");
        Self {
            catcodes,
            interner,
            levels: Vec::new(),
            state: State::NewLine,
            align_state: 0,
            par,
            span: SourceSpan::SYNTHETIC,
            next_id: 0,
        }
    }

    /// Push a source.  The most recently pushed source is read first, which is
    /// what makes `\\input` work when it is implemented.
    pub fn push(&mut self, source: Box<dyn Source>) {
        let id = SourceId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.levels.push(Level {
            source,
            buf: Vec::new(),
            loc: 0,
            limit: 0,
            line_start: 0,
            // \endlinechar defaults to 13 (tex.web:4900).
            endlinechar: Some(13),
            id,
        });
    }

    #[must_use]
    pub fn catcodes(&self) -> &CatcodeTable {
        &self.catcodes
    }

    pub fn catcodes_mut(&mut self) -> &mut CatcodeTable {
        &mut self.catcodes
    }

    #[must_use]
    pub fn interner(&self) -> &Interner {
        &self.interner
    }

    pub fn interner_mut(&mut self) -> &mut Interner {
        &mut self.interner
    }

    #[must_use]
    pub fn state(&self) -> State {
        self.state
    }

    #[must_use]
    pub fn align_state(&self) -> i32 {
        self.align_state
    }

    /// The span of the token most recently returned.
    #[must_use]
    pub fn span(&self) -> SourceSpan {
        self.span
    }

    #[must_use]
    pub fn par_cs(&self) -> Cs {
        self.par
    }

    /// The next token, or `None` when every source is exhausted.
    pub fn next_token(&mut self) -> Option<Token> {
        'restart: loop {
            // A character must be available; if the line is finished, move on.
            loop {
                match self.levels.last() {
                    None => return None,
                    Some(lv) if lv.loc < lv.limit => break,
                    Some(_) => {
                        if !self.advance_line() {
                            return None;
                        }
                    }
                }
            }

            let (mut ch, at) = {
                let lv = self.levels.last_mut().expect("checked above");
                let ch = lv.buf[lv.loc];
                let at = lv.loc;
                lv.loc += 1;
                (ch, at)
            };

            'reswitch: loop {
                let cat = self.catcodes.get(ch);

                // `any_state+ignore`, `skip_blanks+spacer`, `new_line+spacer`
                // (tex.web:7311).  Note that these do not change `state`.
                if cat == Catcode::Ignored {
                    continue 'restart;
                }
                if cat == Catcode::Space && matches!(self.state, State::NewLine | State::SkipBlanks)
                {
                    continue 'restart;
                }

                match cat {
                    Catcode::Escape => return Some(self.scan_control_sequence(at)),
                    Catcode::Superscript => {
                        // `^^41` is `A` (tex.web:7379).  The reduction rewrites
                        // the buffer, and the reduced character is then digested
                        // again from the top, so `^^5e^41` — `^^5e` is `^` — is
                        // also `A`.
                        if self.caret_expand(at) {
                            ch = self.levels.last().map_or(ch, |lv| lv.buf[at]);
                            continue 'reswitch;
                        }
                        self.state = State::MidLine;
                        return Some(self.emit(Token::Char(ch, cat), at));
                    }
                    Catcode::Active => {
                        // Returned as a character, not as a control sequence:
                        // see `Token`.  `state:=mid_line` (tex.web:7299).
                        self.state = State::MidLine;
                        return Some(self.emit(Token::Char(ch, cat), at));
                    }
                    Catcode::Invalid => {
                        // `goto restart` (tex.web:7317): the character is dropped
                        // and scanning resumes at the *next character*, not the
                        // next line, with `state` unchanged.
                        self.span = self.span_at(at);
                        continue 'restart;
                    }
                    Catcode::EndLine => match self.state {
                        State::MidLine => {
                            // "a\nb" is "a b".  `state` is deliberately *not*
                            // set here: TeX leaves it mid_line (tex.web:7331) and
                            // only the next read of a line sets new_line, so the
                            // indentation of the following line is a second
                            // space.  "a\n b" has two space tokens.
                            self.skip_to_eol();
                            return Some(self.emit(Token::Char(b' ', Catcode::Space), at));
                        }
                        State::SkipBlanks => {
                            self.skip_to_eol();
                            continue 'restart;
                        }
                        State::NewLine => {
                            // Nothing but spaces since the last line end.
                            self.skip_to_eol();
                            return Some(self.emit(Token::Cs(self.par), at));
                        }
                    },
                    Catcode::Comment => {
                        // The rest of the line, *including* the endline
                        // character, is discarded (tex.web:7332), so a line
                        // ending in a comment does not end with a space.
                        self.skip_to_eol();
                        continue 'restart;
                    }
                    Catcode::Space => {
                        // Only reachable in mid_line; the other two states were
                        // handled above.  The character code becomes 32 whatever
                        // the spacer was (tex.web:7330), so a tab is a space.
                        self.state = State::SkipBlanks;
                        return Some(self.emit(Token::Char(b' ', Catcode::Space), at));
                    }
                    Catcode::BeginGroup => {
                        self.state = State::MidLine;
                        self.align_state += 1;
                        return Some(self.emit(Token::Char(ch, cat), at));
                    }
                    Catcode::EndGroup => {
                        self.state = State::MidLine;
                        self.align_state -= 1;
                        return Some(self.emit(Token::Char(ch, cat), at));
                    }
                    _ => {
                        // math_shift, align_tab, parameter, subscript, letter,
                        // other: the token, and `state:=mid_line` if we were at
                        // the start of a line (tex.web:7335).
                        self.state = State::MidLine;
                        return Some(self.emit(Token::Char(ch, cat), at));
                    }
                }
            }
        }
    }

    fn emit(&mut self, token: Token, at: usize) -> Token {
        self.span = self.span_at(at);
        token
    }

    fn span_at(&self, at: usize) -> SourceSpan {
        match self.levels.last() {
            Some(lv) => {
                let start = lv.line_start.saturating_add(u32::try_from(at).unwrap_or(0));
                SourceSpan::new(lv.id, start, start.saturating_add(1))
            }
            None => SourceSpan::SYNTHETIC,
        }
    }

    /// `loc := limit+1` in TeX: the rest of the line is gone.
    fn skip_to_eol(&mut self) {
        if let Some(lv) = self.levels.last_mut() {
            lv.loc = lv.limit;
        }
    }

    fn advance_line(&mut self) -> bool {
        loop {
            let Self { levels, state, .. } = self;
            let Some(lv) = levels.last_mut() else {
                return false;
            };
            match lv.source.read_line(&mut lv.buf) {
                Ok(Some(start)) => {
                    lv.line_start = start;
                    lv.loc = 0;
                    lv.limit = lv.buf.len();
                    if let Some(e) = lv.endlinechar {
                        lv.buf.push(e);
                        lv.limit += 1;
                    }
                    // `state:=new_line` before the line is read (tex.web:7261).
                    *state = State::NewLine;
                    return true;
                }
                // End of this source: pop it and continue with the one below.
                Ok(None) | Err(_) => {
                    levels.pop();
                    if levels.is_empty() {
                        return false;
                    }
                }
            }
        }
    }

    /// `^^` reduction at `at`, where `at` is the index of the first caret.
    fn caret_expand(&mut self, at: usize) -> bool {
        let Self {
            levels, catcodes, ..
        } = self;
        let Some(lv) = levels.last_mut() else {
            return false;
        };
        let cur = lv.buf[at];
        reduce_at(&mut lv.buf, &mut lv.limit, at + 1, cur, catcodes)
    }

    fn scan_control_sequence(&mut self, at: usize) -> Token {
        let Self {
            levels,
            catcodes,
            interner,
            state,
            span,
            ..
        } = self;
        let Some(lv) = levels.last_mut() else {
            return Token::Cs(Cs::NULL);
        };
        if lv.loc >= lv.limit {
            // A backslash with nothing after it: the null control sequence
            // (tex.web:7417).  With an endline character in the buffer this is
            // unreachable — `\\` at the end of a line names the endline
            // character, which is how `\\^^M` is written.
            *span = SourceSpan::new(
                lv.id,
                lv.line_start.saturating_add(u32::try_from(at).unwrap_or(0)),
                lv.line_start
                    .saturating_add(u32::try_from(at + 1).unwrap_or(0)),
            );
            return Token::Cs(Cs::NULL);
        }
        let (name, next, new_state) = scan_name(&mut lv.buf, &mut lv.limit, lv.loc, catcodes);
        lv.loc = next;
        *state = new_state;
        *span = SourceSpan::new(
            lv.id,
            lv.line_start.saturating_add(u32::try_from(at).unwrap_or(0)),
            lv.line_start
                .saturating_add(u32::try_from(next).unwrap_or(0)),
        );
        Token::Cs(interner.intern(&name))
    }
}

fn is_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

fn hex_value(b: u8) -> u8 {
    if b.is_ascii_digit() {
        b - b'0'
    } else {
        b - b'a' + 10
    }
}

/// `<If an expanded code is present, reduce it>` (`tex.web:7444`).
///
/// `cur` is `buffer[k-1]`, the character just digested, and `k` points one
/// past it.  If `cur` is a caret and `buffer[k]` is another, the pair — plus a
/// third character when it is hex — is replaced by one character at `k-1`, and
/// the rest of the line shifts left.
///
/// Returns `true` when the buffer was rewritten, which means the caller must
/// re-digest from the top: the reduced character may itself be a caret, a
/// letter, or a space.
fn reduce_at(
    buf: &mut Vec<u8>,
    limit: &mut usize,
    k: usize,
    cur: u8,
    catcodes: &CatcodeTable,
) -> bool {
    // TeX: `if buffer[k]=cur_chr then if cat=sup_mark then if k<limit`.  `k<limit`
    // in TeX's indexing is `k+1<limit` in ours.
    if catcodes.get(cur) != Catcode::Superscript || k + 1 >= *limit || buf[k] != cur {
        return false;
    }
    let c = buf[k + 1];
    if c >= 0x80 {
        return false;
    }
    let mut d = 2;
    let mut reduced = if c < 0x40 { c + 0x40 } else { c - 0x40 };
    if is_hex(c) && k + 2 < *limit {
        let cc = buf[k + 2];
        if is_hex(cc) {
            d = 3;
            reduced = hex_value(c) * 16 + hex_value(cc);
        }
    }
    buf[k - 1] = reduced;
    buf.drain(k..k + d);
    *limit -= d;
    true
}

/// `<Scan a control sequence>` (`tex.web:7416`).
///
/// A name is a maximal run of letters, or exactly one other character.  `^^`
/// codes are reduced in place and the name is rescanned from the start, which is
/// why this is a loop over the buffer rather than a single pass: `\\^^41x` is
/// `\\Ax`, and `\\ab^^21` — `^^21` is `!` — is `\\ab!`.
fn scan_name(
    buf: &mut Vec<u8>,
    limit: &mut usize,
    start: usize,
    catcodes: &CatcodeTable,
) -> (Vec<u8>, usize, State) {
    // `start_cs` (tex.web:7418).
    loop {
        let first = buf[start];
        let cat = catcodes.get(first);
        // tex.web:7421: letters and the space of `\\ ` are followed by blanks
        // that must be skipped; every other name ends where it ends.
        let state = if matches!(cat, Catcode::Letter | Catcode::Space) {
            State::SkipBlanks
        } else {
            State::MidLine
        };

        let mut k = start + 1;
        let mut cur = first;

        if cat == Catcode::Letter && k < *limit {
            // `<Scan ahead in the buffer>` (tex.web:7464).
            let mut cur_cat = cat;
            while k < *limit {
                cur = buf[k];
                cur_cat = catcodes.get(cur);
                k += 1;
                if cur_cat != Catcode::Letter {
                    break;
                }
            }
            if reduce_at(buf, limit, k, cur, catcodes) {
                continue;
            }
            if cur_cat != Catcode::Letter {
                k -= 1; // `k` now points at the first non-letter
            }
            if k > start + 1 {
                // `cur_cs:=id_lookup(loc,k-loc)` (tex.web:7470): the hashed
                // namespace, which is only reached from two letters up.
                return (buf[start..k].to_vec(), k, state);
            }
        } else if reduce_at(buf, limit, k, cur, catcodes) {
            continue;
        }

        // `cur_cs:=single_base+buffer[loc]; incr(loc)` (tex.web:7430).
        return (vec![buf[start]], start + 1, state);
    }
}

// PORT STATUS: confidence=high todos=0 spec=spec/lexer.allium
