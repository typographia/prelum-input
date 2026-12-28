//! The test matrix `allium plan spec/lexer.allium` derives.
//!
//! Every obligation id appears in a test name: `rule-success.X` is
//! `rule_success_x`, `rule-failure.X.1` is `rule_failure_x_1`.  The prose rules
//! at the end of the spec (`P1` caret reduction, `P2` control-sequence names,
//! `P3` the input stack) are tested as `caret_*`, `cs_name_*` and
//! `input_stack_*`.
//!
//! The trailing space in most expectations is not noise: every line ends with
//! the endline character, so an input that ends mid-line produces a space token
//! before end-of-input.

use prelum_input::{
    BytesSource, Catcode, CatcodeTable, ContextFrame, Cs, FileEvent, Lexer, Personality, Source, SourceId, SourceSpan, State, Token,
};

/// A space token.  Rendered as U+2423 so that it is visible in a diff.
const SP: &str = "\u{2423}";
/// The `\par` control sequence.
const PAR: &str = "\\par";
/// The endline character used as a control-sequence name (`\^^M`).
const CTRL_M: &str = "\\<CR>";

fn lexer(src: &[u8]) -> Lexer {
    let mut lx = Lexer::new(CatcodeTable::plain());
    lx.push(Box::new(BytesSource::new("test", src.to_vec())));
    lx
}

fn lex(src: &str) -> (Vec<Token>, Lexer) {
    let mut lx = lexer(src.as_bytes());
    let mut out = Vec::new();
    while let Some(t) = lx.next_token() {
        out.push(t);
    }
    (out, lx)
}

fn render(lx: &Lexer, t: Token) -> String {
    match t {
        Token::Char(' ', _) => SP.to_string(),
        Token::Char(c, _) => c.to_string(),
        Token::Cs(cs) => match lx.interner().name(cs) {
            [] => "\\<null>".to_string(),
            b"\r" => CTRL_M.to_string(),
            name => format!("\\{}", String::from_utf8_lossy(name)),
        },
        Token::Param(n) => format!("#{n}"),
        Token::DontExpand => String::from("\\notexpanded:"),
    }
}

/// Tokens of `src`, rendered.
fn toks(src: &str) -> Vec<String> {
    let (tokens, lx) = lex(src);
    tokens.into_iter().map(|t| render(&lx, t)).collect()
}

// ----------------------------------------------------------------
// input_stack: P3
// ----------------------------------------------------------------

#[test]
fn single_token_pushback_is_a_one_token_level() {
    let mut lx = lexer(b"");
    let pushed = (Token::Char('{', Catcode::BeginGroup), SourceSpan::SYNTHETIC);
    lx.push_single_token(pushed);
    let frames = lx.context_frames();
    assert!(matches!(frames.first(), Some(ContextFrame::Tokens { list, pos: 0 }) if list == &[pushed]));
    assert_eq!(
        lx.next_token(),
        Some(Token::Char('{', Catcode::BeginGroup))
    );
    assert_eq!(lx.align_state(), 1);
    assert_eq!(lx.next_token(), None);
    assert!(lx.context_frames().is_empty());
}

#[test]
fn isolated_input_events_do_not_escape() {
    let mut lx = Lexer::new(CatcodeTable::plain());
    lx.push(Box::new(BytesSource::file("test", b"a".to_vec())));
    let saved = lx.isolate_input();
    lx.push(Box::new(BytesSource::file("inner", b"b".to_vec())));
    assert_eq!(lx.next_token(), Some(Token::Char('b', Catcode::Letter)));
    lx.restore_input(saved);
    assert_eq!(
        lx.take_file_events(),
        vec![FileEvent::Open {
            id: SourceId(0),
            name: "test".to_string()
        }]
    );
    assert_eq!(lx.next_token(), Some(Token::Char('a', Catcode::Letter)));
}

#[test]
fn exhausted_token_lists_are_recycled() {
    let mut lx = lexer(b"");
    let mut buffer = lx.take_token_buffer(16);
    buffer.push((Token::Char('a', Catcode::Other), SourceSpan::SYNTHETIC));
    lx.push_tokens(buffer);
    assert_eq!(lx.next_token(), Some(Token::Char('a', Catcode::Other)));
    assert_eq!(lx.next_token(), None);
    let reused = lx.take_token_buffer(16);
    assert!(reused.capacity() >= 16);
    assert!(reused.is_empty());
}

// ----------------------------------------------------------------
// enum-comparable.LexState
// ----------------------------------------------------------------

#[test]
fn enum_comparable_lex_state() {
    assert_eq!(State::NewLine, State::NewLine);
    assert_ne!(State::NewLine, State::MidLine);
    assert_ne!(State::MidLine, State::SkipBlanks);
    assert_ne!(State::SkipBlanks, State::NewLine);

    // Reachable from the lexer, and comparable with what the rules name.
    let mut lx = lexer(b"a");
    assert_eq!(lx.state(), State::NewLine);
    lx.next_token();
    assert_eq!(lx.state(), State::MidLine);
}

// ----------------------------------------------------------------
// enum-comparable.Catcode
// ----------------------------------------------------------------

#[test]
fn enum_comparable_catcode() {
    let all = [
        Catcode::Escape,
        Catcode::BeginGroup,
        Catcode::EndGroup,
        Catcode::MathShift,
        Catcode::AlignTab,
        Catcode::EndLine,
        Catcode::Parameter,
        Catcode::Superscript,
        Catcode::Subscript,
        Catcode::Ignored,
        Catcode::Space,
        Catcode::Letter,
        Catcode::Other,
        Catcode::Active,
        Catcode::Comment,
        Catcode::Invalid,
    ];
    for (i, a) in all.iter().enumerate() {
        assert_eq!(Catcode::from_u8(a.as_u8()), Some(*a));
        for b in &all[i + 1..] {
            assert_ne!(a, b, "catcodes must be distinct");
        }
    }
    assert_eq!(Catcode::from_u8(16), None);
    assert!(Catcode::Letter.is_letter());
    assert!(!Catcode::Other.is_letter());
}

// ----------------------------------------------------------------
// enum-comparable.TokenKind
// ----------------------------------------------------------------

/// `TokenKind` has no Rust type of its own: it is the variant tag of `Token`.
/// `Param` is outside the spec's enumeration — it is never produced by the
/// tokenizer, only by macro-body scanning.
fn kind(t: Token) -> &'static str {
    match t {
        Token::Char(..) => "character",
        Token::Cs(_) => "control_sequence",
        Token::Param(_) => "parameter",
        Token::DontExpand => "dont_expand",
    }
}

#[test]
fn enum_comparable_token_kind() {
    let (tokens, _) = lex("a\\relax");
    assert_eq!(kind(tokens[0]), "character");
    assert_eq!(kind(tokens[1]), "control_sequence");
    assert_ne!(kind(tokens[0]), kind(tokens[1]));
}

// ----------------------------------------------------------------
// value-equality.Token
// ----------------------------------------------------------------

#[test]
fn value_equality_token() {
    let (a, _) = lex("a");
    let (b, _) = lex("a");
    let (c, _) = lex("b");
    assert_eq!(a[0], b[0]);
    assert_ne!(a[0], c[0]);

    // The catcode is part of the value: the same byte with a different catcode
    // is a different token.
    assert_ne!(
        Token::Char('a', Catcode::Letter),
        Token::Char('a', Catcode::Other)
    );
    assert_ne!(Token::Char('a', Catcode::Letter), Token::Param(1));

    // Hash agrees with equality, so a token can key a cache.
    let mut set = std::collections::HashSet::new();
    set.insert(a[0]);
    assert!(set.contains(&b[0]));
    assert!(!set.contains(&c[0]));
}

// ----------------------------------------------------------------
// entity-fields.Token
// ----------------------------------------------------------------

#[test]
fn entity_fields_token() {
    let t = Token::Char('x', Catcode::Letter);
    assert_eq!(t.as_char(), Some('x'));
    assert_eq!(t.catcode(), Some(Catcode::Letter));

    let (tokens, lx) = lex("\\relax");
    assert_eq!(tokens[0].as_char(), None);
    assert_eq!(tokens[0].catcode(), None);
    match tokens[0] {
        Token::Cs(cs) => assert_eq!(lx.interner().name(cs), b"relax"),
        other => panic!("expected a control sequence, got {other:?}"),
    }

    assert_eq!(Token::Param(1).as_char(), None);

    // The variants are exhaustive: this match would not compile if one were
    // missing.  `Param` and `DontExpand` are not produced by the tokenizer
    // -- the first comes from a macro body, the second from `\noexpand` --
    // so the spec's `TokenKind` names neither.
    for t in [t, Token::Cs(Cs::NULL), Token::Param(2), Token::DontExpand] {
        let _ = match t {
            Token::Char(code, cat) => (code as u32, Some(cat)),
            Token::Cs(cs) => (cs.index(), None),
            Token::Param(n) => (u32::from(n), None),
            Token::DontExpand => (0, None),
        };
    }
}

// ----------------------------------------------------------------
// entity-fields.Line
// ----------------------------------------------------------------

#[test]
fn entity_fields_line() {
    // `Line { text, position, limit }`: `position` is the byte offset of the
    // line's first character, and the endline character counts towards the
    // limit, so the last token of a line has a span of its own.
    let mut lx = lexer(b"ab\ncd");
    let mut spans = Vec::new();
    while lx.next_token().is_some() {
        let s = lx.span();
        spans.push((s.start, s.end));
    }
    assert_eq!(
        spans,
        vec![(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6)],
        "a at 0, b at 1, the appended endline character at 2, then line two from 3"
    );
}

// ----------------------------------------------------------------
// invariant.Tokenizer.AlignStateTracksBraceDepth
// ----------------------------------------------------------------

#[test]
fn invariant_tokenizer_align_state_tracks_brace_depth() {
    let mut lx = lexer(b"{{}x{}}");
    let mut depth = 0;
    let mut seen = 0;
    while let Some(t) = lx.next_token() {
        match t {
            Token::Char('{', _) => depth += 1,
            Token::Char('}', _) => depth -= 1,
            _ => {}
        }
        seen += 1;
        assert_eq!(lx.align_state(), depth, "after token {seen}");
    }
    assert_eq!(depth, 0);
}

// ----------------------------------------------------------------
// entity-fields.Tokenizer
// ----------------------------------------------------------------

#[test]
fn entity_fields_tokenizer() {
    let mut lx = lexer(b"");
    assert_eq!(lx.state(), State::NewLine);
    assert_eq!(lx.align_state(), 0);

    // `par` is hashed, not a control symbol: three letters.
    let par = lx.par_cs();
    assert_eq!(lx.interner().name(par), b"par");
    assert_eq!(par, lx.interner_mut().intern_multi(b"par"));
    assert_ne!(par, lx.interner_mut().intern_single(u32::from(b'p')));

    lx.push(Box::new(BytesSource::new("braces", b"{}".to_vec())));
    lx.next_token();
    assert_eq!(lx.align_state(), 1);
    lx.next_token();
    assert_eq!(lx.align_state(), 0);
}

// ----------------------------------------------------------------
// rule-success.IgnoredCharacter / rule-failure.IgnoredCharacter.1
// ----------------------------------------------------------------

#[test]
fn rule_success_ignored_character() {
    // NUL is catcode 9: invisible, and it does not end a word.
    assert_eq!(toks("\0a\0b"), ["a", "b", SP]);
    // A line of nothing but ignored characters is a blank line, so it is a
    // paragraph break — the endline character is still there.
    assert_eq!(toks("\0"), [PAR]);
}

#[test]
fn rule_failure_ignored_character_1() {
    // A letter is not ignored: it is a token.
    assert_eq!(toks("ab"), ["a", "b", SP]);
}

// ----------------------------------------------------------------
// rule-success.SpaceOutsideMidLine / rule-failure.SpaceOutsideMidLine.1
// ----------------------------------------------------------------

#[test]
fn rule_success_space_outside_mid_line() {
    assert_eq!(toks("   a"), ["a", SP]);
    // After a space the state is skip_blanks, so the second one is outside
    // mid_line too and is eaten.
    assert_eq!(toks("a   b"), ["a", SP, "b", SP]);
}

#[test]
fn rule_failure_space_outside_mid_line_1() {
    // In mid_line the space is a token.
    assert_eq!(toks("a b"), ["a", SP, "b", SP]);
}

// ----------------------------------------------------------------
// rule-success.SpaceInMidLine / rule-failure.SpaceInMidLine.1
// ----------------------------------------------------------------

#[test]
fn rule_success_space_in_mid_line() {
    let mut lx = lexer(b"a b");
    assert_eq!(lx.next_token(), Some(Token::Char('a', Catcode::Letter)));
    assert_eq!(lx.next_token(), Some(Token::Char(' ', Catcode::Space)));
    assert_eq!(lx.state(), State::SkipBlanks);
}

#[test]
fn a_line_drops_its_trailing_spaces() {
    // input_ln removes trailing blanks from the buffer (tex.web:955), so even
    // an active space at the end of a line (verbatim) leaves no token.
    let mut source = BytesSource::new("test", b"a  \nb \r\n".to_vec());
    let mut line = Vec::new();
    assert_eq!(source.read_line(&mut line).expect("read"), Some(0));
    assert_eq!(line, b"a");
    line.clear();
    assert_eq!(source.read_line(&mut line).expect("read"), Some(4));
    assert_eq!(line, b"b");
}

#[test]
fn rule_failure_space_in_mid_line_1() {
    // At the start of a line the space is not in mid_line and produces nothing.
    assert_eq!(toks(" a"), ["a", SP]);
}

// ----------------------------------------------------------------
// rule-success.EndLineInMidLine / rule-failure.EndLineInMidLine.1
// ----------------------------------------------------------------

#[test]
fn rule_success_end_line_in_mid_line() {
    assert_eq!(toks("a\nb"), ["a", SP, "b", SP]);

    // The end of the line is one space, not two: state becomes new_line when the
    // exhausted line is replaced, so the indentation of the next line is eaten.
    assert_eq!(toks("a\n b"), ["a", SP, "b", SP]);
}

#[test]
fn rule_failure_end_line_in_mid_line_1() {
    // At the start of a line the end_line character is a paragraph break, not a
    // space.
    assert_eq!(toks("a\n\nb"), ["a", SP, PAR, "b", SP]);
}

// ----------------------------------------------------------------
// rule-success.EndLineInSkipBlanks / rule-failure.EndLineInSkipBlanks.1
// ----------------------------------------------------------------

#[test]
fn rule_success_end_line_in_skip_blanks() {
    // "a \nb" is "a b": the end of the line adds nothing to the space that is
    // already there.
    assert_eq!(toks("a \nb"), ["a", SP, "b", SP]);
}

#[test]
fn rule_failure_end_line_in_skip_blanks_1() {
    // Without a preceding space the end of the line is itself the space.
    assert_eq!(toks("a\nb"), ["a", SP, "b", SP]);
}

// ----------------------------------------------------------------
// rule-success.BlankLineIsPar / rule-failure.BlankLineIsPar.1
// ----------------------------------------------------------------

#[test]
fn rule_success_blank_line_is_par() {
    assert_eq!(toks("a\n\nb"), ["a", SP, PAR, "b", SP]);
    assert_eq!(toks("\n"), [PAR]);

    // A blank line produces the control sequence `\par`, not a separate kind
    // of token: it is the same token as typing it.
    let mut lx = lexer(b"\n");
    let par = lx.par_cs();
    assert_eq!(lx.next_token(), Some(Token::Cs(par)));
}

#[test]
fn rule_failure_blank_line_is_par_1() {
    // One line end after text is a space, not a paragraph break.
    assert_eq!(toks("a\n"), ["a", SP]);
}

// ----------------------------------------------------------------
// rule-success.CommentRunsToEndOfLine / rule-failure.CommentRunsToEndOfLine.1
// ----------------------------------------------------------------

#[test]
fn rule_success_comment_runs_to_end_of_line() {
    // The endline character is swallowed with the comment, so "a%c" does not
    // end with a space: the next line's "b" follows "a" directly.
    assert_eq!(toks("a%c\nb"), ["a", "b", SP]);
    assert_eq!(toks("%only a comment"), Vec::<String>::new());
}

#[test]
fn rule_failure_comment_runs_to_end_of_line_1() {
    // An escaped percent sign is a control symbol, not a comment.
    assert_eq!(toks("a\\%b"), ["a", "\\%", "b", SP]);
}

// ----------------------------------------------------------------
// rule-success.BeginGroupOpens / rule-failure.BeginGroupOpens.1
// ----------------------------------------------------------------

#[test]
fn rule_success_begin_group_opens() {
    let mut lx = lexer(b"{");
    assert_eq!(
        lx.next_token(),
        Some(Token::Char('{', Catcode::BeginGroup))
    );
    assert_eq!(lx.align_state(), 1);
}

#[test]
fn rule_failure_begin_group_opens_1() {
    // A closing brace moves align_state the other way.
    let mut lx = lexer(b"}");
    lx.next_token();
    assert_eq!(lx.align_state(), -1);
}

// ----------------------------------------------------------------
// rule-success.EndGroupCloses / rule-failure.EndGroupCloses.1
// ----------------------------------------------------------------

#[test]
fn rule_success_end_group_closes() {
    let mut lx = lexer(b"{}");
    lx.next_token();
    assert_eq!(lx.next_token(), Some(Token::Char('}', Catcode::EndGroup)));
    assert_eq!(lx.align_state(), 0);
}

#[test]
fn rule_failure_end_group_closes_1() {
    let mut lx = lexer(b"{}}");
    lx.next_token();
    lx.next_token();
    lx.next_token();
    // A closing brace that closes nothing drives the count negative; only the
    // end_group rule does that.
    assert_eq!(lx.align_state(), -1);
}

// ----------------------------------------------------------------
// rule-success.OrdinaryCharacterStartsMidLine
// rule-failure.OrdinaryCharacterStartsMidLine.1
// ----------------------------------------------------------------

#[test]
fn rule_success_ordinary_character_starts_mid_line() {
    for (src, first) in [
        ("$x", "$"),
        ("&x", "&"),
        ("#x", "#"),
        ("_x", "_"),
        ("ax", "a"),
        ("?x", "?"),
    ] {
        let mut lx = lexer(src.as_bytes());
        let t = lx.next_token().expect("a token");
        assert_eq!(render(&lx, t), first, "`{src}`");
        assert_eq!(lx.state(), State::MidLine, "`{src}`");
    }
}

#[test]
fn rule_failure_ordinary_character_starts_mid_line_1() {
    // A space does not start mid_line, so it leaves no token behind.
    assert_eq!(toks(" x"), ["x", SP]);
}

// ----------------------------------------------------------------
// rule-success.ActiveCharacterIsDeferred
// rule-failure.ActiveCharacterIsDeferred.1
// ----------------------------------------------------------------

#[test]
fn rule_success_active_character_is_deferred() {
    let mut lx = lexer(b"~x");
    assert_eq!(lx.next_token(), Some(Token::Char('~', Catcode::Active)));
    assert_eq!(lx.state(), State::MidLine);
}

#[test]
fn rule_failure_active_character_is_deferred_1() {
    // `\~` is a control symbol, and it is a different token from the active
    // character: different namespaces.
    let (tokens, lx) = lex("\\~");
    assert_eq!(render(&lx, tokens[0]), "\\~");
    assert_ne!(tokens[0], Token::Char('~', Catcode::Active));
}

// ----------------------------------------------------------------
// rule-success.SuperscriptIsOrdinary / rule-failure.SuperscriptIsOrdinary.1
// ----------------------------------------------------------------

#[test]
fn rule_success_superscript_is_ordinary() {
    assert_eq!(toks("^a"), ["^", "a", SP]);
    assert_eq!(toks("a^b"), ["a", "^", "b", SP]);
}

#[test]
fn rule_failure_superscript_is_ordinary_1() {
    // Followed by a second caret it is a reduction, not a character.
    assert_eq!(toks("^^41"), ["A", SP]);
}

// ----------------------------------------------------------------
// rule-success.ControlSequenceStarts / rule-failure.ControlSequenceStarts.1
// ----------------------------------------------------------------

#[test]
fn rule_success_control_sequence_starts() {
    let mut lx = lexer(b"\\relax x");
    assert!(matches!(lx.next_token(), Some(Token::Cs(_))));
    assert_eq!(lx.state(), State::SkipBlanks);
    // The space after the name is skipped, not a token.
    let t = lx.next_token().expect("x");
    assert_eq!(render(&lx, t), "x");
}

#[test]
fn rule_failure_control_sequence_starts_1() {
    // Without the backslash the letters are letters.
    assert_eq!(toks("relax"), ["r", "e", "l", "a", "x", SP]);
}

// ----------------------------------------------------------------
// rule-success.InvalidCharacterIsRejected
// rule-failure.InvalidCharacterIsRejected.1
// ----------------------------------------------------------------

#[test]
fn rule_success_invalid_character_is_rejected() {
    // DEL is catcode 15: dropped, and scanning resumes on the same line.
    assert_eq!(toks("a\x7fb"), ["a", "b", SP]);
}

#[test]
fn rule_failure_invalid_character_is_rejected_1() {
    assert_eq!(toks("a?b"), ["a", "?", "b", SP]);
}

// ----------------------------------------------------------------
// P1: caret reduction
// ----------------------------------------------------------------

#[test]
fn caret_reduces_two_hex_digits() {
    assert_eq!(toks("^^41"), ["A", SP]);
    assert_eq!(toks("^^61"), ["a", SP]);
    assert_eq!(toks("^^21"), ["!", SP]);
}

#[test]
fn caret_reduces_one_character() {
    // One hex digit with no second one is a character, not a code: '4' is 0x34,
    // so ^^4 is 0x74 = 't'.
    assert_eq!(toks("^^4"), ["t", SP]);
    // 'a' is 0x61 >= 0x40, so it is 0x61-0x40 = '!'.
    assert_eq!(toks("^^a"), ["!", SP]);
}

#[test]
fn caret_reduction_can_chain() {
    // ^^5e is '^', which forms a new code with the characters that follow.
    assert_eq!(toks("^^5e^41"), ["A", SP]);
}

#[test]
fn caret_uses_the_endline_character() {
    // The endline character is in the buffer, so a line ending in two carets
    // reduces it: 13 is below 0x40, so 13+0x40 = 'M'.  The endline character is
    // consumed by the reduction, so there is no space token afterwards.
    assert_eq!(toks("x^^"), ["x", "M"]);
}

#[test]
fn caret_without_a_second_caret_is_ordinary() {
    assert_eq!(toks("a^b"), ["a", "^", "b", SP]);
}

fn unicode_toks(src: &str) -> Vec<String> {
    let mut lx = Lexer::with_personality(Personality::XeTeX, CatcodeTable::plain());
    lx.push(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    let mut out = Vec::new();
    while let Some(t) = lx.next_token() {
        out.push(render(&lx, t));
    }
    out
}

#[test]
fn xetex_caret_reduces_four_and_six_digits() {
    // Unicode math writes U+2032 as `^^^^2032` and accepts 3..6 matching
    // carets and hex digits (xetex.web:8612); pdftex stays two-caret only.
    assert_eq!(unicode_toks("^^^^2032"), ["\u{2032}", SP]);
    assert_eq!(unicode_toks("^^^^0041"), ["A", SP]);
    assert_eq!(unicode_toks("^^^041"), ["A", SP]);
    assert_eq!(unicode_toks("^^^^^^000041"), ["A", SP]);
    assert_eq!(unicode_toks("\\^^^^2032"), ["\\\u{2032}", SP]);
}

#[test]
fn pdftex_caret_keeps_its_two_caret_rule() {
    // Under pdftex four carets are still the `^^X` pair followed by two
    // ordinary characters; only `^^` + one or two hex digits reduces.
    assert_eq!(toks("^^^^41"), ["\u{1e}", "^", "4", "1", SP]);
}

#[test]
fn pdftex_caret_writes_one_high_byte() {
    // `^^9e` in an eight-bit engine is the single byte 0x9E, not its UTF-8
    // encoding (latex.ltx's `\uccode`\^^9e=`\^^d0` depends on it).
    let (tokens, lx) = lex("\\^^9e");
    let Some(Token::Cs(cs)) = tokens.first() else {
        panic!("expected a control sequence");
    };
    assert_eq!(lx.interner().name(*cs), [0x9e]);
}

// ----------------------------------------------------------------
// P2: control-sequence names
// ----------------------------------------------------------------

#[test]
fn cs_name_is_a_run_of_letters() {
    assert_eq!(toks("\\relax1"), ["\\relax", "1", SP]);
    assert_eq!(toks("\\relax  x"), ["\\relax", "x", SP]);
}

#[test]
fn cs_name_is_one_other_character() {
    assert_eq!(toks("\\%x"), ["\\%", "x", SP]);
    assert_eq!(toks("\\{\\}"), ["\\{", "\\}", SP]);
}

#[test]
fn cs_name_control_space() {
    // `\ ` is a name, and like a letter name it is followed by skipped blanks.
    assert_eq!(toks("\\ a"), ["\\ ", "a", SP]);
    // A trailing blank is stripped (input_ln), so a control space has to be
    // followed by a nonblank on the same line.
    let (tokens, lx) = lex("\\ x");
    match tokens.first() {
        Some(Token::Cs(cs)) => assert_eq!(lx.interner().name(*cs), b" "),
        _ => panic!("expected a control space, got {tokens:?}"),
    }
}

#[test]
fn cs_name_backslash_at_end_of_line_is_control_m() {
    // The endline character is in the buffer, so `\` at the end of a line
    // names it.  This is how `\^^M` is written.
    assert_eq!(toks("a\\\nb"), ["a", CTRL_M, "b", SP]);
}

#[test]
fn cs_name_single_character_is_not_the_hashed_name() {
    // `\a` is single_base+'a'; `\csname a\endcsname` is a hashed "a".
    // They are different control sequences, and `\ifx` can tell.
    let mut lx = lexer(b"\\a \\ab");
    let single = lx.next_token().expect("\\a");
    let multi = lx.next_token().expect("\\ab");

    let a_single = lx.interner_mut().intern_single(u32::from(b'a'));
    let a_hashed = lx.interner_mut().intern_multi(b"a");
    let ab_hashed = lx.interner_mut().intern_multi(b"ab");

    assert_eq!(single, Token::Cs(a_single));
    assert_ne!(single, Token::Cs(a_hashed));
    assert_eq!(multi, Token::Cs(ab_hashed));
}

#[test]
fn cs_name_caret_reduction_extends_a_name() {
    // ^^41 is 'A', a letter, so the name continues: `\Ax`.  The endline
    // character is still skipped after a control sequence, so no space token.
    assert_eq!(toks("\\^^41x"), ["\\Ax"]);
    // A reduction inside a run of letters is spliced in.
    assert_eq!(toks("\\a^^41"), ["\\aA"]);
    // But a reduction to a non-letter ends the name where it is.
    assert_eq!(toks("\\ab^^21c"), ["\\ab", "!", "c", SP]);

    // A single character after reduction stays in the single-character
    // namespace: `\^^41` is `\A`.
    let mut lx = lexer(b"\\^^41 \\A");
    let reduced = lx.next_token().expect("\\^^41");
    let typed = lx.next_token().expect("\\A");
    assert_eq!(reduced, typed);
    assert_eq!(reduced, Token::Cs(lx.interner_mut().intern_single(u32::from(b'A'))));
}

// ----------------------------------------------------------------
// P3: the input stack
// ----------------------------------------------------------------

#[test]
fn input_stack_pops_a_source_and_continues() {
    let mut lx = Lexer::new(CatcodeTable::plain());
    lx.push(Box::new(BytesSource::new("outer", b"a".to_vec())));
    lx.push(Box::new(BytesSource::new("inner", b"b".to_vec())));
    let mut out = Vec::new();
    while let Some(t) = lx.next_token() {
        out.push(render(&lx, t));
    }
    // The inner source is read first, and each source ends with its own endline
    // character.
    assert_eq!(out, ["b", SP, "a", SP]);
}

#[test]
fn input_stack_endline_character_is_appended() {
    // Without it the last line would end mid-line and produce no space.
    assert_eq!(toks("abc"), ["a", "b", "c", SP]);
    assert_eq!(toks(""), Vec::<String>::new());
}

#[test]
fn input_stack_reuses_an_exhausted_list() {
    // A macro that expands to itself pushes one list per expansion.  The list
    // on top has been read to its end, so `push_tokens_cleanup` (what
    // `macro_call` uses) pops it before the new one goes on: the stack keeps
    // the depth of the live nesting instead of one dead level per expansion
    // (TeX prepends to the current list, tex.web:3244).  Plain
    // `push_tokens` keeps the depleted frame for the error context.
    let mut lx = Lexer::new(CatcodeTable::plain());
    let cs = lx.interner_mut().intern_multi(b"a");
    let span = prelum_input::SourceSpan::SYNTHETIC;
    lx.push_tokens_cleanup(vec![(Token::Cs(cs), span)]);
    assert_eq!(lx.next_token(), Some(Token::Cs(cs)));
    lx.push_tokens_cleanup(vec![(Token::Cs(cs), span)]);
    assert_eq!(lx.depth(), 1);
}
