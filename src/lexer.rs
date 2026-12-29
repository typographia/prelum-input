//! The tokenizer.
//!
//! This is `get_next` (`tex.web:7237`) without the parts that belong to later
//! layers: no macro bodies, no `\expandafter`, no eqtb lookup.  It turns bytes
//! into tokens and tracks the three-state machine that decides where spaces,
//! `\par` and control-sequence names come from.
//!
//! It also owns the *input stack* (`tex.web:6946`): a level is either a file,
//! read a line at a time, or a token list, which is what a macro call pushes.
//! The two are the same stack because the order between them matters — a macro
//! body is consumed before the rest of the line that called it.
//!
//! The behaviour is specified in `spec/lexer.allium`; `allium plan` derives the
//! test matrix from it, and `tests/lexer.rs` answers each obligation by name.

use std::collections::BTreeMap;

use crate::catcode::{Catcode, CatcodeTable};
use crate::personality::Personality;
use crate::source::{FileEvent, Source, SYNTHETIC_EOF_NAME};
use crate::span::{SourceId, SourceSpan};
use crate::token::{Cs, Interner, Spanned, Token};

/// TeX's `state` (`tex.web:6517`), minus `token_list`, which is a property of
/// the input level here rather than of the state machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// At the start of a line: nothing but spaces seen since the last one.
    NewLine,
    /// In the middle of a line: spaces are significant.
    MidLine,
    /// Just after a space or a control sequence: further spaces are ignored.
    SkipBlanks,
}

struct FileLevel {
    source: Box<dyn Source>,
    buf: Vec<u8>,
    loc: usize,
    /// One past the last character, which is always the endline character.
    /// TeX instead keeps `limit` as the index *of* that character; the two
    /// differ by one, and every guard below is written for this convention.
    limit: usize,
    line_start: u32,
    /// How many lines of this file have been read: TeX's `line`
    /// (`tex.web:6892`), which `\inputlineno` reports.  It is 1 while the
    /// first line is being read.
    line: u32,
    /// The current line is a tracked source's synthetic end-of-input marker.
    synthetic_eof: bool,
    id: SourceId,
    /// The state to restore when this file is popped: TeX's `cur_input`
    /// record holds `state` with `loc` and `limit`, so `pop_input` puts the
    /// enclosing file's state back (tex.web:6946, 7072).
    saved_state: State,
}

struct TokenLevel {
    list: Vec<Spanned>,
    /// A one-token level (back_input and similar) avoids allocating a Vec.
    /// When set, `list` is empty and this token is at position zero.
    single: Option<Spanned>,
    pos: usize,
    /// The state to restore when the list is exhausted: `push_input` saves
    /// `cur_input` whole, and `state` is part of it (`tex.web:6946`).
    saved_state: State,
    /// Whether this is an alignment's `u` template.  Such a list has no end
    /// marker: TeX sets `align_state` to zero when the list runs out
    /// (`end_token_list`, tex.web:7007), and the cell's first token is then
    /// what a look-ahead sees.  `\futurelet` in `\pgf@matrix@startcell`
    /// depends on that.
    u_template: bool,
}

impl TokenLevel {
    fn len(&self) -> usize {
        usize::from(self.single.is_some()) + self.list.len()
    }

    fn get(&self, pos: usize) -> Option<Spanned> {
        if let Some(token) = self.single {
            if pos == 0 {
                return Some(token);
            }
            return self.list.get(pos - 1).copied();
        }
        self.list.get(pos).copied()
    }
}

enum Level {
    File(FileLevel),
    Tokens(TokenLevel),
}

/// One level of the input stack as `show_context` prints it (tex.web:6765).
#[derive(Clone, Debug)]
pub enum ContextFrame {
    File {
        line: u32,
        /// The line without its endline character.
        text: Vec<u8>,
        /// How much of it has been read: TeX's `loc`.
        loc: usize,
    },
    Tokens {
        list: Vec<Spanned>,
        /// How many tokens have been read: the transition to line 2.
        pos: usize,
    },
}

/// A diagnostic the lexer found while reading bytes, reported by the
/// interpreter when it next drains the queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LexerNotice {
    /// XeTeX's `bad_utf8_warning` (xetex.web:16912): an invalid byte or
    /// sequence on this line became U+FFFD.
    InvalidUtf8 { line: u32 },
    /// TeX's invalid-character error (tex.web:7318): the scanner read a
    /// character whose catcode is 15.  `text` is the line with the endline
    /// character removed and `loc` the byte offset after the character.
    InvalidCharacter { line: u32, text: Vec<u8>, loc: usize },
}

/// The input stack, taken off by `Lexer::isolate_input` and given back by
/// `Lexer::restore_input`.
pub struct SavedInput {
    levels: Vec<Level>,
    state: State,
    file_events: Vec<FileEvent>,
}

/// What one step over the top input level did.
enum Step {
    Token(Token),
    /// A token list was exhausted and popped.
    Popped,
    /// The top level is a file: the caller reads from it.
    NotList,
}

/// Bytes to tokens.
/// `mem_max`: the most tokens the input stack may hold at once
/// (tex.web:390).  `\def\x{\x\x}` doubles the stack on every expansion,
/// and TeX stops it with a capacity error rather than growing until the
/// host runs out of memory.
///
/// TeX's own default is 3,000,000 *words*, and a token is one word there.
/// A token here is four times that, and the expander copies a body once
/// more while it substitutes arguments, so the count is a quarter of
/// TeX's: the limit is what a run may spend, and the memory it spends is
/// then about the same.
pub const MEM_MAX: usize = 1_000_000;

pub struct Lexer {
    catcodes: CatcodeTable,
    /// The tables `\catcodetable` can switch to, by their number.  Table 0
    /// is the one the run started with, and is always there.
    tables: BTreeMap<u16, CatcodeTable>,
    /// The number of the table in `catcodes`.
    table: u16,
    interner: Interner,
    levels: Vec<Level>,
    /// The tokens the token levels hold together, and whether that has
    /// passed `MEM_MAX`.
    tokens_held: usize,
    /// Exhausted token-list buffers kept for the next macro call.
    token_pool: Vec<Vec<Spanned>>,
    overflowed: bool,
    state: State,
    align_state: i32,
    par: Cs,
    eof_sentinel: Cs,
    span: SourceSpan,
    endlinechar: Option<u8>,
    /// `force_eof` (tex.web:7557): `\endinput` was read.  It is global in
    /// TeX, not stored per file, so a flag set while a file name is being
    /// scanned ends the newly opened file after its first line.
    force_eof: bool,
    next_id: u32,
    /// How this run reads bytes: one character per byte, or UTF-8
    /// (docs/12-opentype-and-xetex.md section 3).  Fixed at construction.
    personality: Personality,
    /// Files opened and closed since the interpreter last drained them.
    /// `start_input` and `end_file_reading` are what TeX prints
    /// (tex.web:10392, 7572); a token list or `\scantokens` buffer is not a
    /// file and produces no event.
    file_events: Vec<FileEvent>,
    /// Errors and warnings found while decoding input bytes.
    notices: Vec<LexerNotice>,
}

impl Lexer {
    /// A pdfTeX lexer: one byte, one character.
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        Self::with_personality(Personality::PdfTeX, catcodes)
    }

    #[must_use]
    pub fn with_personality(personality: Personality, catcodes: CatcodeTable) -> Self {
        let mut interner = Interner::new();
        // `\par` is hashed, not a control symbol: three letters.
        let par = interner.intern_multi(b"par");
        let eof_sentinel = interner.intern_multi(SYNTHETIC_EOF_NAME);
        let mut tables = BTreeMap::new();
        tables.insert(0, catcodes.clone());
        Self {
            catcodes,
            tables,
            table: 0,
            interner,
            levels: Vec::new(),
            tokens_held: 0,
            token_pool: Vec::new(),
            overflowed: false,
            state: State::NewLine,
            align_state: 0,
            par,
            eof_sentinel,
            span: SourceSpan::SYNTHETIC,
            // \endlinechar defaults to 13 (tex.web:4900).
            endlinechar: Some(13),
            force_eof: false,
            next_id: 0,
            personality,
            file_events: Vec::new(),
            notices: Vec::new(),
        }
    }

    /// How this run reads bytes.
    #[must_use]
    pub fn personality(&self) -> Personality {
        self.personality
    }

    /// Push a file.  The most recently pushed level is read first, which is
    /// what makes `\input` work.
    pub fn push(&mut self, source: Box<dyn Source>) {
        let id = SourceId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        if source.is_file() {
            self.file_events.push(FileEvent::Open {
                id,
                name: source.name().to_string(),
            });
        }
        self.levels.push(Level::File(FileLevel {
            source,
            buf: Vec::new(),
            loc: 0,
            limit: 0,
            line_start: 0,
            line: 0,
            synthetic_eof: false,
            id,
            saved_state: self.state,
        }));
    }

    /// Whether any real file is on the input stack.  A transcript line or an
    /// error context is a property of a file-backed run; an in-memory token
    /// stream (a unit test, a Lua chunk) reports through the API instead.
    #[must_use]
    pub fn has_file_source(&self) -> bool {
        self.levels
            .iter()
            .any(|level| matches!(level, Level::File(lv) if lv.source.is_file()))
    }

    /// The input stack from the current level outwards, for `show_context`.
    pub fn context_frames(&self) -> Vec<ContextFrame> {
        let mut frames = Vec::new();
        for level in self.levels.iter().rev() {
            match level {
                Level::File(lv) => {
                    let mut text = lv.buf.clone();
                    if let Some(endline) = self.endlinechar {
                        if text.last() == Some(&endline) {
                            text.pop();
                        }
                    }
                    let loc = lv.loc.min(text.len());
                    frames.push(ContextFrame::File {
                        line: lv.line,
                        text,
                        loc,
                    });
                }
                Level::Tokens(t) => {
                    let list = if let Some(token) = t.single {
                        vec![token]
                    } else {
                        t.list.clone()
                    };
                    frames.push(ContextFrame::Tokens { list, pos: t.pos });
                }
            }
        }
        frames
    }

    /// Files opened and closed since the last call, in order.
    pub fn take_file_events(&mut self) -> Vec<FileEvent> {
        std::mem::take(&mut self.file_events)
    }

    /// Warnings and errors the line decoder produced since the last call.
    pub fn take_notices(&mut self) -> Vec<LexerNotice> {
        std::mem::take(&mut self.notices)
    }

    /// How many traced files are still open.
    ///
    /// TeX prints ` )` for each of them when the run ends with files still
    /// open (`final_cleanup`, tex.web:24386).
    #[must_use]
    pub fn open_file_count(&self) -> usize {
        self.levels
            .iter()
            .filter(|level| matches!(level, Level::File(lv) if lv.source.is_file()))
            .count()
    }

    /// The tokens of `source`, read to its end, with the input stack and the
    /// lexer's state left as they were.
    ///
    /// `\read` needs a line's tokens without disturbing what it is reading
    /// (`tex.web:9455`): the line is a source of its own, and its tokens are
    /// stored unexpanded.
    pub fn tokens_of(&mut self, source: Box<dyn Source>) -> Vec<Token> {
        // The stack is set aside, not just counted: next_token carries on
        // into the level underneath when a file ends, and the tokens of the
        // file being read must not run into the rest of the document.
        let saved = self.isolate_input();
        let saved_align = self.align_state;
        // `read_toks` (tex.web:9455) scans the line with `align_state` at its
        // base and restores it afterwards.  An unmatched `}` drops that token
        // and the rest of the line (tex.web:9476): the tokens before it stay,
        // and the line does not unbalance the document.
        self.align_state = 0;
        self.push(source);
        let mut out = Vec::new();
        while let Some(token) = self.next_token() {
            if self.align_state < 0 {
                self.align_state = 0;
                break;
            }
            out.push(token);
        }
        self.align_state = saved_align;
        self.restore_input(saved);
        out
    }

    /// Take the input stack off so that a scan cannot read into the document
    /// beneath it, and give it back with `restore_input`.
    ///
    /// A deferred `\write` keeps a complete token list; when it is expanded
    /// at shipout the list must end at its own end, not run on into the page.
    /// TeX gets that from an `\endwrite` sentinel (tex.web:24870); setting
    /// the levels aside gets it without a token the document could see.
    pub fn isolate_input(&mut self) -> SavedInput {
        SavedInput {
            levels: std::mem::take(&mut self.levels),
            state: self.state,
            // Events produced by the isolated input must not escape into the
            // document's file trace: the stack they describe is not the one
            // that comes back.
            file_events: std::mem::take(&mut self.file_events),
        }
    }

    /// Give back what `isolate_input` took.
    pub fn restore_input(&mut self, saved: SavedInput) {
        self.levels = saved.levels;
        self.state = saved.state;
        self.file_events = saved.file_events;
    }

    /// `\endinput` (`tex.web:7557`): the file being read ends at the next
    /// line boundary.  A token list above it is not affected — TeX's flag is
    /// on the file, so the rest of the macro and of the line still run.
    pub fn end_input(&mut self) {
        self.force_eof = true;
    }

    /// Push a token list — a macro body, or a token put back by
    /// `\expandafter`.  `begin_token_list` (`tex.web:6971`).
    pub fn push_tokens(&mut self, list: Vec<Spanned>) {
        self.push_level_parts(list, None, false, false);
    }

    /// Push a macro body after dropping depleted token lists, as
    /// `macro_call` does before `begin_token_list` (tex.web:8003).
    pub fn push_tokens_cleanup(&mut self, list: Vec<Spanned>) {
        self.push_level_parts(list, None, false, true);
    }

    /// A cleared token buffer from the reclamation pool, with room for
    /// `capacity` tokens.  A macro call uses this for the list it expands,
    /// so a long document reuses the same few buffers instead of allocating
    /// one per call.
    #[must_use]
    pub fn take_token_buffer(&mut self, capacity: usize) -> Vec<Spanned> {
        let mut buffer = self.token_pool.pop().unwrap_or_default();
        buffer.clear();
        if buffer.capacity() < capacity {
            buffer.reserve(capacity - buffer.len());
        }
        buffer
    }

    fn recycle_token_list(&mut self, mut list: Vec<Spanned>) {
        if list.capacity() > 0 && list.capacity() <= 4096 && self.token_pool.len() < 16 {
            list.clear();
            self.token_pool.push(list);
        }
    }

    /// Push an alignment's `u` template.  Unlike every other token list it
    /// ends the column's `u` part by running out: `end_token_list` sets
    /// `align_state` to zero there instead of reading a marker token
    /// (tex.web:7007), which is what lets `\futurelet` inside the template
    /// look at the cell.
    pub fn push_u_template(&mut self, list: Vec<Spanned>) {
        self.push_level_parts(list, None, true, true);
    }

    /// Push one token without allocating a one-element token vector.
    pub fn push_single_token(&mut self, token: Spanned) {
        self.push_level_parts(Vec::new(), Some(token), false, true);
    }

    /// Push a one-token alignment template.
    pub fn push_single_u_template(&mut self, token: Spanned) {
        self.push_level_parts(Vec::new(), Some(token), true, true);
    }

    fn push_level_parts(
        &mut self,
        list: Vec<Spanned>,
        single: Option<Spanned>,
        u_template: bool,
        cleanup: bool,
    ) {
        // `macro_call` and `back_input` drop depleted token lists before
        // pushing (tex.web:7025, 8003); other `begin_token_list` callers do
        // not, so an exhausted frame stays visible as the error context.
        if cleanup {
            loop {
                let exhausted = match self.levels.last() {
                    Some(Level::Tokens(t)) => t.pos >= t.len(),
                    _ => false,
                };
                if !exhausted {
                    break;
                }
                self.pop_level();
            }
        }
        self.levels.push(Level::Tokens(TokenLevel {
            list,
            single,
            pos: 0,
            saved_state: self.state,
            u_template,
        }));
        let held = match self.levels.last() {
            Some(Level::Tokens(t)) => t.len(),
            _ => 0,
        };
        self.tokens_held = self.tokens_held.saturating_add(held);
        if self.tokens_held > MEM_MAX {
            self.overflowed = true;
        }
    }

    /// Pop the top token list, `end_token_list` (tex.web:6998).
    fn pop_level(&mut self) {
        if let Some(Level::Tokens(t)) = self.levels.pop() {
            self.tokens_held = self.tokens_held.saturating_sub(t.len());
            self.state = t.saved_state;
            if t.u_template {
                self.align_state = 0;
            }
            self.recycle_token_list(t.list);
        }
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

    /// `init_align` and `init_col` move the counter to ±1000000
    /// (tex.web:15334).
    pub fn set_align_state(&mut self, value: i32) {
        self.align_state = value;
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

    /// `\endlinechar`: the character appended to every line, or `None` for
    /// none (`tex.web:4900`).
    /// The line of the innermost file being read, which is what
    /// `\inputlineno` reports.  A token list does not have a line of its
    /// own: `\inputlineno` inside a macro body is the line of the file that
    /// called it.
    #[must_use]
    pub fn line(&self) -> u32 {
        self.levels
            .iter()
            .rev()
            .find_map(|l| match l {
                Level::File(f) => Some(f.line),
                Level::Tokens(_) => None,
            })
            .unwrap_or(0)
    }

    #[must_use]
    pub fn endlinechar(&self) -> Option<u8> {
        self.endlinechar
    }

    pub fn set_endlinechar(&mut self, ch: Option<u8>) {
        self.endlinechar = ch;
    }

    /// The catcode table numbered `number`, or `None` when it was never
    /// created.  The active table is returned through `catcodes` so edits
    /// made in place are visible.
    #[must_use]
    pub fn catcodes_of(&self, number: u16) -> Option<&CatcodeTable> {
        if number == self.table {
            Some(&self.catcodes)
        } else {
            self.tables.get(&number)
        }
    }

    /// The number of the category-code table in force.
    #[must_use]
    pub fn catcode_table(&self) -> u16 {
        self.table
    }

    /// Every catcode table with its number, the active one included with
    /// its current contents.  Formats save all of them: LuaTeX's
    /// `\catcodetable` switching has to survive a dump.
    #[must_use]
    pub fn catcode_tables(&self) -> Vec<(u16, CatcodeTable)> {
        let mut all = self.tables.clone();
        all.insert(self.table, self.catcodes.clone());
        all.into_iter().collect()
    }

    /// The numbers of the catcode tables that exist, the active one
    /// included, in ascending order.  Cheap: no table is copied.
    #[must_use]
    pub fn catcode_table_numbers(&self) -> Vec<u16> {
        let mut numbers: Vec<u16> = self.tables.keys().copied().collect();
        if !self.tables.contains_key(&self.table) {
            numbers.push(self.table);
            numbers.sort_unstable();
        }
        numbers
    }

    /// Put a format's tables back and make `active` the table in force.
    pub fn restore_catcode_tables(
        &mut self,
        active: u16,
        tables: Vec<(u16, CatcodeTable)>,
    ) -> bool {
        let map: BTreeMap<u16, CatcodeTable> = tables.into_iter().collect();
        let Some(catcodes) = map.get(&active).cloned() else {
            return false;
        };
        self.catcodes = catcodes;
        self.tables = map;
        self.table = active;
        true
    }

    /// Switch to table `number` (LuaTeX's `\catcodetable`), storing the
    /// one in force first.  `false` when that table was never initialized:
    /// only `\initcatcodetable` and `\savecatcodetable` create one, and
    /// switching to a number that has neither is an error in LuaTeX too.
    pub fn switch_catcode_table(&mut self, number: u16) -> bool {
        if number == self.table {
            return true;
        }
        let Some(table) = self.tables.get(&number).cloned() else {
            return false;
        };
        self.tables.insert(self.table, self.catcodes.clone());
        self.catcodes = table;
        self.table = number;
        true
    }

    /// `\initcatcodetable`: table `number` becomes the catcodes INITEX
    /// starts with.  The table in force is replaced as well.
    pub fn init_catcode_table(&mut self, number: u16) {
        if number == self.table {
            self.catcodes = CatcodeTable::initex();
        } else {
            self.tables.insert(number, CatcodeTable::initex());
        }
    }

    /// `\savecatcodetable`: table `number` becomes a copy of the one in
    /// force.  Saving onto the table in force is refused by LuaTeX, and the
    /// caller checks it.
    pub fn save_catcode_table(&mut self, number: u16) {
        if number != self.table {
            self.tables.insert(number, self.catcodes.clone());
        }
    }

    /// How many levels are on the input stack.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.levels.len()
    }

    /// Whether the token stack passed `MEM_MAX`, which ends the input.
    #[must_use]
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// The next token, or `None` when every level is exhausted.
    pub fn next_token(&mut self) -> Option<Token> {
        // A stack that has passed `mem_max` is one TeX would have stopped
        // on; reading on is how a document takes the host's memory.
        if self.overflowed {
            return None;
        }
        'restart: loop {
            // Token lists are read before the file beneath them.
            loop {
                match self.step_token_level() {
                    Step::Token(t) => return Some(t),
                    Step::Popped => continue,
                    Step::NotList => break,
                }
            }

            // A character must be available; if the line is finished, move on.
            loop {
                // A tracked source's synthetic EOF line is emitted as one
                // control sequence, whatever the current catcodes are.  Under
                // `\@sanitize` the backslash is not an escape, so tokenizing
                // the marker as text would leak it into a `\message`.  Check
                // before the line check: `advance_line` may just have loaded
                // the marker line.
                if let Some(Level::File(lv)) = self.levels.last_mut() {
                    if lv.synthetic_eof {
                        lv.synthetic_eof = false;
                        lv.loc = lv.limit;
                        let id = lv.id;
                        let at = lv.line_start;
                        self.span = SourceSpan::new(id, at, at);
                        return Some(Token::Cs(self.eof_sentinel));
                    }
                }
                match self.levels.last() {
                    None => return None,
                    Some(Level::File(lv)) if lv.loc < lv.limit => break,
                    // The file ended and was popped; the level underneath may
                    // be a token list, so start over.
                    Some(Level::File(_)) => {
                        if !self.advance_line() {
                            continue 'restart;
                        }
                    }
                    Some(Level::Tokens(_)) => unreachable!("handled above"),
                }
            }

            let unicode = self.personality.is_unicode();
            let (mut ch, at) = {
                let lv = self.file_mut().expect("checked above");
                let (code, len) = decode_at(&lv.buf, lv.loc, lv.limit, unicode);
                let at = lv.loc;
                lv.loc += len;
                (code, at)
            };

            'reswitch: loop {
                let cat = self.catcodes.get(u32::from(ch));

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
                        // `^^41` is `A` (tex.web:7379).  The reduction only
                        // advances `loc` and changes the character; the line
                        // buffer stays as written, so an error context still
                        // prints `^^41` (the control-sequence scanner is the
                        // only place TeX rewrites the buffer, tex.web:7444).
                        if let Some(reduced) = self.caret_reduce(ch) {
                            ch = reduced;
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
                        // `<Decry the invalid character and |goto restart|>`
                        // (tex.web:7317): report the error and drop the
                        // character, with `state` unchanged.
                        self.span = self.span_at(at);
                        let captured = match self.levels.last() {
                            Some(Level::File(lv)) => {
                                let mut text = lv.buf.clone();
                                if let Some(e) = self.endlinechar {
                                    if text.last() == Some(&e) {
                                        text.pop();
                                    }
                                }
                                let loc = lv.loc.min(text.len());
                                Some((lv.line, text, loc))
                            }
                            _ => None,
                        };
                        if let Some((line, text, loc)) = captured {
                            self.notices.push(LexerNotice::InvalidCharacter {
                                line,
                                text,
                                loc,
                            });
                        }
                        continue 'restart;
                    }
                    Catcode::EndLine => match self.state {
                        State::MidLine => {
                            // "a\nb" is "a b".  `state` is deliberately *not*
                            // set here: it becomes new_line one step later, when
                            // the exhausted line is replaced (tex.web:7261), so
                            // the indentation of the next line is not a second
                            // space.
                            self.skip_to_eol();
                            return Some(self.emit(Token::Char(' ', Catcode::Space), at));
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
                        return Some(self.emit(Token::Char(' ', Catcode::Space), at));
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

    fn file_ref(&self) -> Option<&FileLevel> {
        match self.levels.last() {
            Some(Level::File(lv)) => Some(lv),
            _ => None,
        }
    }

    fn file_mut(&mut self) -> Option<&mut FileLevel> {
        match self.levels.last_mut() {
            Some(Level::File(lv)) => Some(lv),
            _ => None,
        }
    }

    /// Take one token from a token list, or pop an exhausted one.
    ///
    /// Braces are counted here as well as in the file path, so that the
    /// `align_state` invariant holds across a macro call.  TeX counts them in
    /// `back_input` instead; the two agree until `\halign` exists (M2), and
    /// that is where this has to be re-checked.
    fn step_token_level(&mut self) -> Step {
        let Some(Level::Tokens(lv)) = self.levels.last_mut() else {
            return Step::NotList;
        };
        if lv.pos >= lv.len() {
            self.pop_level();
            return Step::Popped;
        }
        let (token, span) = lv.get(lv.pos).expect("pos is below len");
        lv.pos += 1;
        match token {
            Token::Char(_, Catcode::BeginGroup) => self.align_state += 1,
            Token::Char(_, Catcode::EndGroup) => self.align_state -= 1,
            _ => {}
        }
        self.span = span;
        Step::Token(token)
    }

    fn emit(&mut self, token: Token, at: usize) -> Token {
        self.span = self.span_at(at);
        token
    }

    fn span_at(&self, at: usize) -> SourceSpan {
        match self.file_ref() {
            Some(lv) => {
                let start = lv.line_start.saturating_add(u32::try_from(at).unwrap_or(0));
                SourceSpan::new(lv.id, start, start.saturating_add(1))
            }
            None => SourceSpan::SYNTHETIC,
        }
    }

    /// `loc := limit+1` in TeX: the rest of the line is gone.
    fn skip_to_eol(&mut self) {
        if let Some(lv) = self.file_mut() {
            lv.loc = lv.limit;
        }
    }

    /// Read the next line of the top file level.  Returns `false` when the file
    /// ended and the level was popped, which the caller must handle by looking
    /// at the new top of the stack.
    fn advance_line(&mut self) -> bool {
        let endlinechar = self.endlinechar;
        let unicode = self.personality.is_unicode();
        let mut warnings = Vec::new();
        let force_eof = self.force_eof;
        let result = {
            let Some(lv) = self.file_mut() else {
                return false;
            };
            // `\endinput` ends the file here, not where the bytes run out: the
            // rest of the line it was on is still read (tex.web:7557).  The
            // flag is global and checked only after the first line of a file
            // has been read, matching `start_input`'s direct first `input_ln`.
            if lv.line > 0 && force_eof {
                None
            } else {
                match lv.source.read_line(&mut lv.buf) {
                    Ok(Some(mut start)) => {
                        // XeTeX's `u_open_in` (XeTeX_ext.c:2588) consumes a
                        // leading UTF-8 BOM before reading the first line.
                        if unicode
                            && lv.line == 0
                            && lv.buf.starts_with(&[0xEF, 0xBB, 0xBF])
                        {
                            lv.buf.drain(..3);
                            start += 3;
                        }
                        lv.line_start = start;
                        lv.line += 1;
                        lv.loc = 0;
                        let raw_len = lv.buf.len();
                        if unicode {
                            // Decode the whole line as `get_uni_c` does; each
                            // bad sequence prints one U+FFFD warning at line
                            // read time.
                            let mut at = 0usize;
                            while at < raw_len {
                                let (_, len, bad) =
                                    decode_at_ex(&lv.buf, at, raw_len, true);
                                if bad {
                                    warnings.push(lv.line);
                                }
                                at += len;
                            }
                        }
                        lv.limit = raw_len;
                        lv.synthetic_eof = lv.source.synthetic_eof_marker(&lv.buf);
                        if let Some(e) = endlinechar {
                            lv.buf.push(e);
                            lv.limit += 1;
                        }
                        Some(true)
                    }
                    // End of this file: pop it.  The caller re-examines the stack.
                    Ok(None) | Err(_) => Some(false),
                }
            }
        };
        for line in warnings {
            self.notices.push(LexerNotice::InvalidUtf8 { line });
        }
        match result {
            Some(true) => {
                // `state:=new_line` before the line is read (tex.web:7261).
                self.state = State::NewLine;
                true
            }
            Some(false) => {
                if force_eof {
                    self.force_eof = false;
                }
                self.pop_file();
                false
            }
            None => {
                if force_eof {
                    self.force_eof = false;
                }
                self.pop_file();
                false
            }
        }
    }

    /// Pop the top file level and, when it was a real file, note the close
    /// the transcript prints.
    fn pop_file(&mut self) {
        let traced = match self.levels.last() {
            Some(Level::File(lv)) if lv.source.is_file() => Some(lv.id),
            _ => None,
        };
        if let Some(Level::File(lv)) = self.levels.pop() {
            self.state = lv.saved_state;
        }
        if let Some(id) = traced {
            self.file_events.push(FileEvent::Close { id });
        }
    }

    /// `<If this sup_mark starts an expanded character...@>`
    /// (`tex.web:7377`, `xetex.web:8612`): `^^` plus one or two characters
    /// after `ch`, or up to six carets with the same number of hex digits
    /// under a Unicode personality, read from the raw line without rewriting
    /// it.  `None` leaves `^` as an ordinary superscript character.
    fn caret_reduce(&mut self, ch: char) -> Option<char> {
        let cur = u8::try_from(u32::from(ch)).ok()?;
        let unicode = self.personality.is_unicode();
        let Level::File(lv) = self.levels.last_mut()? else {
            return None;
        };
        let (reduced, at) = parse_caret_code(&lv.buf, lv.loc, lv.limit, cur, unicode)?;
        lv.loc = at;
        Some(reduced)
    }

    fn scan_control_sequence(&mut self, at: usize) -> Token {
        let Self {
            levels,
            catcodes,
            interner,
            state,
            span,
            personality,
            ..
        } = self;
        let Some(Level::File(lv)) = levels.last_mut() else {
            return Token::Cs(Cs::NULL);
        };
        if lv.loc >= lv.limit {
            // A backslash with nothing after it: the null control sequence
            // (tex.web:7417).  With an endline character in the buffer this is
            // unreachable — `\` at the end of a line names the endline
            // character, which is how `\^^M` is written.
            *span = SourceSpan::new(
                lv.id,
                lv.line_start.saturating_add(u32::try_from(at).unwrap_or(0)),
                lv.line_start
                    .saturating_add(u32::try_from(at + 1).unwrap_or(0)),
            );
            return Token::Cs(Cs::NULL);
        }
        let unicode = personality.is_unicode();
        let (name, next, new_state) =
            scan_name(&mut lv.buf, &mut lv.limit, lv.loc, catcodes, unicode);
        lv.loc = next;
        *state = new_state;
        *span = SourceSpan::new(
            lv.id,
            lv.line_start.saturating_add(u32::try_from(at).unwrap_or(0)),
            lv.line_start
                .saturating_add(u32::try_from(next).unwrap_or(0)),
        );
        let cs = match name {
            Name::Single(code) => interner.intern_single(code),
            Name::Multi(bytes) => interner.intern_multi(&bytes),
        };
        Token::Cs(cs)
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

/// Parse an expanded character after a superscript mark at `loc - 1`.
///
/// `loc` is the byte after the first caret (the second caret), and `limit`
/// is one past the last byte of the line including its endline.  Under the
/// TeX82/pdflatex rule only `^^X` and `^^XY` exist; XeTeX (and LuaTeX's
/// Unicode input) also accepts `^^^...` up to `^^^^^^` followed by the same
/// number of hex digits (`xetex.web:8612`).  Returns the character and the
/// index just after the consumed bytes.
fn parse_caret_code(
    buf: &[u8],
    loc: usize,
    limit: usize,
    cur: u8,
    unicode: bool,
) -> Option<(char, usize)> {
    if loc + 1 >= limit || buf[loc] != cur {
        return None;
    }
    if !unicode {
        let c = buf[loc + 1];
        if c >= 0x80 {
            return None;
        }
        let mut at = loc + 2;
        let mut reduced = if c < 0x40 { c + 0x40 } else { c - 0x40 };
        if is_hex(c) && at < limit {
            let cc = buf[at];
            if is_hex(cc) {
                at += 1;
                reduced = hex_value(c) * 16 + hex_value(cc);
            }
        }
        return Some((char::from(reduced), at));
    }
    let mut carets = 2usize;
    while carets < 6 {
        let next = loc + carets - 1;
        if next < limit && buf[next] == cur {
            carets += 1;
        } else {
            break;
        }
    }
    let hex_start = loc + carets - 1;
    if hex_start + carets <= limit {
        let mut value = 0u32;
        let mut all_hex = true;
        for i in 0..carets {
            let b = buf[hex_start + i];
            if !is_hex(b) {
                all_hex = false;
                break;
            }
            value = value * 16 + u32::from(hex_value(b));
        }
        if all_hex && value <= 0x10_FFFF {
            if let Some(ch) = char::from_u32(value) {
                return Some((ch, hex_start + carets));
            }
        }
    }
    let c = buf[loc + 1];
    if c >= 0x80 {
        return None;
    }
    let reduced = if c < 0x40 { c + 0x40 } else { c - 0x40 };
    Some((char::from(reduced), loc + 2))
}

/// `<If an expanded code is present, reduce it>` (`tex.web:7444`).
///
/// `cur` is `buffer[k-1]`, the character just digested, and `k` points one
/// past it.  If `cur` is a caret and `buffer[k]` is another, the pair — plus
/// its digits — is replaced by one character at `k-1`, and the rest of the
/// line shifts left.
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
    unicode: bool,
) -> bool {
    // TeX: `if buffer[k]=cur_chr then if cat=sup_mark then if k<limit`.
    if catcodes.get(u32::from(cur)) != Catcode::Superscript || k >= *limit || buf[k] != cur {
        return false;
    }
    let Some((reduced, end)) = parse_caret_code(buf, k, *limit, cur, unicode) else {
        return false;
    };
    let mut encoded = [0u8; 4];
    let bytes: &[u8] = if unicode {
        reduced.encode_utf8(&mut encoded).as_bytes()
    } else {
        encoded[0] = u32::from(reduced) as u8;
        &encoded[..1]
    };
    let start = k - 1;
    let consumed = end - start;
    buf.splice(start..end, bytes.iter().copied());
    *limit = *limit + bytes.len() - consumed;
    true
}

/// `<Scan a control sequence>` (`tex.web:7416`).
///
/// A name is a maximal run of letters, or exactly one other character.  `^^`
/// codes are reduced in place and the name is rescanned from the start, which is
/// why this is a loop over the buffer rather than a single pass: `\^^41x` is
/// `\Ax`, and `\ab^^21` — `^^21` is `!` — is `\ab` followed by `!`.
fn scan_name(
    buf: &mut Vec<u8>,
    limit: &mut usize,
    start: usize,
    catcodes: &CatcodeTable,
    unicode: bool,
) -> (Name, usize, State) {
    // `start_cs` (tex.web:7418).
    loop {
        let (first, first_len) = decode_at(buf, start, *limit, unicode);
        let cat = catcodes.get(u32::from(first));
        // tex.web:7421: letters and the space of `\ ` are followed by blanks
        // that must be skipped; every other name ends where it ends.
        let state = if matches!(cat, Catcode::Letter | Catcode::Space) {
            State::SkipBlanks
        } else {
            State::MidLine
        };

        let mut k = start + first_len;
        let mut cur = first;
        let mut cur_len = first_len;

        if cat == Catcode::Letter && k < *limit {
            // `<Scan ahead in the buffer>` (tex.web:7464).  A `xetex` letter
            // is a scalar, so the run advances by UTF-8 sequences and the
            // name is their bytes.
            let mut cur_cat = cat;
            while k < *limit {
                let (c, len) = decode_at(buf, k, *limit, unicode);
                cur = c;
                cur_len = len;
                cur_cat = catcodes.get(u32::from(c));
                k += len;
                if cur_cat != Catcode::Letter {
                    break;
                }
            }
            if let Ok(byte) = u8::try_from(u32::from(cur)) {
                if reduce_at(buf, limit, k, byte, catcodes, unicode) {
                    continue;
                }
            }
            if cur_cat != Catcode::Letter {
                k -= cur_len; // `k` now points at the first non-letter
            }
            if k > start + first_len {
                // `cur_cs:=id_lookup(loc,k-loc)` (tex.web:7470): the hashed
                // namespace, which is only reached from two letters up.
                return (Name::Multi(buf[start..k].to_vec()), k, state);
            }
        } else if let Ok(byte) = u8::try_from(u32::from(first)) {
            if reduce_at(buf, limit, k, byte, catcodes, unicode) {
                continue;
            }
        }

        // `cur_cs:=single_base+buffer[loc]; incr(loc)` (tex.web:7430).
        // XeTeX stores strings as UTF-16: a character above the BMP needs a
        // surrogate pair, so `get_next` looks it up as a multiletter name
        // instead (xetex.web:8683-8689).
        if unicode && u32::from(first) > 0xFFFF {
            return (Name::Multi(buf[start..start + first_len].to_vec()), k, state);
        }
        return (Name::Single(u32::from(first)), k, state);
    }
}

/// A control-sequence name as the scanner found it: one character, or a run.
enum Name {
    Single(u32),
    Multi(Vec<u8>),
}

/// One character at `at`, and how many bytes it takes.
///
/// Under `pdftex` this is the byte and one.  Under `xetex` a well-formed
/// UTF-8 sequence becomes one scalar; a byte that does not begin one is taken
/// as a byte, which is what a character reduced by `^^` needs.
fn decode_at(buf: &[u8], at: usize, limit: usize, unicode: bool) -> (char, usize) {
    let (ch, len, _) = decode_at_ex(buf, at, limit, unicode);
    (ch, len)
}

/// XeTeX's `get_uni_c` in UTF-8 mode (XeTeX_ext.c:2767): a valid sequence
/// yields its scalar; a bad byte or sequence is replaced by U+FFFD and
/// reported; a continuation byte on its own is accepted as U+0080..U+00BF.
/// The third field is `true` when the sequence was replaced.
fn decode_at_ex(
    buf: &[u8],
    at: usize,
    limit: usize,
    unicode: bool,
) -> (char, usize, bool) {
    let byte = buf[at];
    if !unicode || byte < 0x80 {
        return (char::from(byte), 1, false);
    }
    let extra: u8 = match byte {
        0x80..=0xBF => 0,
        0xC0..=0xDF => 1,
        0xE0..=0xEF => 2,
        0xF0..=0xF7 => 3,
        0xF8..=0xFB => 4,
        0xFC..=0xFF => 5,
        _ => 0,
    };
    if extra >= 4 {
        return ('\u{FFFD}', 1, true);
    }
    let mut rval = i64::from(byte);
    let mut consumed = 1usize;
    let mut got = 0u8;
    while got < extra {
        let pos = at + 1 + usize::from(got);
        if pos >= limit {
            return ('\u{FFFD}', consumed, true);
        }
        let c = buf[pos];
        if !(0x80..0xC0).contains(&c) {
            return ('\u{FFFD}', consumed, true);
        }
        rval = (rval << 6) + i64::from(c);
        consumed += 1;
        got += 1;
    }
    const OFFSETS: [i64; 4] = [0, 0x3080, 0xE2080, 0x3C82080];
    rval -= OFFSETS[usize::from(extra)];
    if !(0..=0x10FFFF).contains(&rval) {
        return ('\u{FFFD}', consumed, true);
    }
    let ch = u32::try_from(rval)
        .ok()
        .and_then(char::from_u32)
        .unwrap_or('\u{FFFD}');
    (ch, consumed, false)
}

// PORT STATUS: confidence=high todos=0 spec=spec/lexer.allium
