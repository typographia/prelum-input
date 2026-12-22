//! Tests for paragraph slicing and content-defined chunking.

use prelum_input::{
    content_defined_chunks, content_defined_chunks_default, paragraph_cuts, split_paragraphs,
    Chunk, ChunkConfig, ParagraphRegion,
};

fn pseudo_bytes(len: usize) -> Vec<u8> {
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        out.push((state >> 33) as u8);
    }
    out
}

fn slices(src: &[u8]) -> Vec<&[u8]> {
    split_paragraphs(src)
        .into_iter()
        .map(|region| region.bytes(src))
        .collect()
}

fn assert_partition(src: &[u8]) {
    let regions = split_paragraphs(src);
    if src.is_empty() {
        assert!(regions.is_empty());
        assert!(paragraph_cuts(src).is_empty());
        return;
    }
    let mut cursor = 0usize;
    for region in &regions {
        assert_eq!(region.start(), cursor);
        assert!(region.end() > region.start());
        assert!(region.end() <= src.len());
        cursor = region.end();
    }
    assert_eq!(cursor, src.len());
    let expected_cuts: Vec<usize> = regions.iter().skip(1).map(|r| r.start()).collect();
    assert_eq!(paragraph_cuts(src), expected_cuts);
    // Region bytes method agrees with the range.
    for region in &regions {
        assert_eq!(region.bytes(src), &src[region.range()]);
    }
}

#[test]
fn blank_lines_are_paragraph_boundaries() {
    let src = b"alpha\nbeta\n\ngamma\n";
    let regions = split_paragraphs(src);
    assert_eq!(
        regions,
        vec![
            ParagraphRegion::new(0, 12),
            ParagraphRegion::new(12, 18)
        ]
    );
    assert_eq!(
        slices(src),
        vec![&b"alpha\nbeta\n\n"[..], &b"gamma\n"[..]]
    );
    assert_eq!(paragraph_cuts(src), vec![12]);
    assert_partition(src);

    // Whitespace-only lines are blank lines.
    let src = b"a\n  \t \nb\n";
    assert_eq!(
        slices(src),
        vec![&b"a\n  \t \n"[..], &b"b\n"[..]]
    );
    assert_eq!(paragraph_cuts(src), vec![7]);

    // CRLF and CR line terminators are recognised.
    let src = b"a\r\n\r\nb\r\n";
    assert_eq!(slices(src), vec![&b"a\r\n\r\n"[..], &b"b\r\n"[..]]);
    assert_eq!(paragraph_cuts(src), vec![5]);
    let src = b"a\r\rb\r";
    assert_eq!(slices(src), vec![&b"a\r\r"[..], &b"b\r"[..]]);
}

#[test]
fn leading_trailing_and_empty_inputs_are_handled() {
    assert!(split_paragraphs(b"").is_empty());
    assert!(paragraph_cuts(b"").is_empty());

    // Leading blank lines do not create an empty leading region.
    assert_eq!(slices(b"\n\na\n"), vec![&b"\n\na\n"[..]]);
    // Trailing blank lines stay with the last region.
    assert_eq!(slices(b"a\n\n\n"), vec![&b"a\n\n\n"[..]]);
    // Runs of blank lines coalesce into one boundary.
    assert_eq!(
        slices(b"a\n\n\nb\n"),
        vec![&b"a\n\n\n"[..], &b"b\n"[..]]
    );
    assert_eq!(
        slices(b"\n\n\n"),
        vec![&b"\n\n\n"[..]]
    );
    assert_partition(b"\n\na\n");
    assert_partition(b"a\n\n\nb\n");
}

#[test]
fn explicit_par_is_a_boundary_but_escaped_backslash_par_is_not() {
    let src = b"one\\par two\n";
    assert_eq!(
        slices(src),
        vec![&b"one\\par"[..], &b" two\n"[..]]
    );
    assert_eq!(paragraph_cuts(src), vec![7]);

    // "\\par" is the control symbol "\\" followed by letters, not \par.
    let src = b"a\\\\par b\n";
    assert_eq!(slices(src), vec![&b"a\\\\par b\n"[..]]);
    assert!(paragraph_cuts(src).is_empty());

    // A control word with a longer name is not \par either.
    let src = b"a\\paragraph b\n";
    assert_eq!(slices(src), vec![&b"a\\paragraph b\n"[..]]);
}

#[test]
fn comments_hide_structure_and_are_not_blank_lines() {
    // Braces inside a comment do not affect the brace depth.
    let src = b"a % { comment\n\nb\n";
    let regions = split_paragraphs(src);
    assert_eq!(
        slices(src),
        vec![&b"a % { comment\n\n"[..], &b"b\n"[..]]
    );
    assert_eq!(paragraph_cuts(src), vec![b"a % { comment\n\n".len()]);
    assert_eq!(regions.len(), 2);

    // A comment-only line is not a blank line.
    let src = b"a\n% comment\nb\n";
    assert_eq!(slices(src), vec![&b"a\n% comment\nb\n"[..]]);
    assert!(paragraph_cuts(src).is_empty());

    // ... but a blank line after a comment-only line still cuts.
    let src = b"a\n% comment\n\nb\n";
    assert_eq!(
        slices(src),
        vec![&b"a\n% comment\n\n"[..], &b"b\n"[..]]
    );

    // An escaped percent is not a comment.
    let src = b"a \\% b\n\nc\n";
    assert_eq!(
        slices(src),
        vec![&b"a \\% b\n\n"[..], &b"c\n"[..]]
    );
    // A comment after a control symbol (\\%) starts at the percent.
    let src = b"a \\\\% }\n\nb\n";
    assert_eq!(
        slices(src),
        vec![&b"a \\\\% }\n\n"[..], &b"b\n"[..]]
    );
}

#[test]
fn escaped_braces_do_not_change_group_depth() {
    let src = b"a \\{ b\n\nc\n";
    assert_eq!(slices(src), vec![&b"a \\{ b\n\n"[..], &b"c\n"[..]]);
    let src = b"a \\} b\n\nc\n";
    assert_eq!(slices(src), vec![&b"a \\} b\n\n"[..], &b"c\n"[..]]);
}

#[test]
fn nested_groups_suppress_blank_line_cuts_until_closed() {
    let src = b"{\n\n}\n\nnext\n";
    let regions = split_paragraphs(src);
    assert_eq!(
        slices(src),
        vec![&b"{\n\n}\n\n"[..], &b"next\n"[..]]
    );
    assert_eq!(regions.len(), 2);

    let src = b"{\n{\n\n}\n\n}\n\nend\n";
    assert_eq!(
        slices(src),
        vec![&b"{\n{\n\n}\n\n}\n\n"[..], &b"end\n"[..]]
    );

    // A blank line inside braces does not cut, and neither does \par there.
    let src = b"{\\par x}\n\nc\n";
    assert_eq!(
        slices(src),
        vec![&b"{\\par x}\n\n"[..], &b"c\n"[..]]
    );

    // An unmatched brace keeps the whole document in one region.
    let src = b"{\n\nstill\n";
    assert_eq!(slices(src), vec![&b"{\n\nstill\n"[..]]);
    assert!(paragraph_cuts(src).is_empty());
}

#[test]
fn conditionals_suppress_cuts_until_fi() {
    let src = b"\\iftrue\n\na\n\\fi\n\nb\n";
    let regions = split_paragraphs(src);
    assert_eq!(
        slices(src),
        vec![&b"\\iftrue\n\na\n\\fi\n\n"[..], &b"b\n"[..]]
    );
    assert_eq!(regions.len(), 2);

    // \else/\or do not change conditional depth; \iff is not treated as an
    // opener (it is the common math relational macro, not a conditional).
    let src = b"\\ifx a b\n\\else\n\nx\n\\fi\n\nnext\n";
    assert_eq!(
        slices(src),
        vec![&b"\\ifx a b\n\\else\n\nx\n\\fi\n\n"[..], &b"next\n"[..]]
    );
    let src = b"\\iff a\n\nb\n";
    assert_eq!(
        slices(src),
        vec![&b"\\iff a\n\n"[..], &b"b\n"[..]]
    );

    // A stray \fi saturates and does not break later cuts.
    let src = b"\\fi\n\nb\n";
    assert_eq!(slices(src), vec![&b"\\fi\n\n"[..], &b"b\n"[..]]);
}

#[test]
fn verbatim_and_inline_verb_are_opaque_to_structure() {
    let src = b"\\begin{verbatim}\n% }\n\n{\n\\end{verbatim}\n\nnext\n";
    let regions = split_paragraphs(src);
    assert_eq!(
        slices(src),
        vec![
            &b"\\begin{verbatim}\n% }\n\n{\n\\end{verbatim}\n\n"[..],
            &b"next\n"[..]
        ]
    );
    assert_eq!(regions.len(), 2);

    let src = b"a \\verb|{ %|\n\nb\n";
    assert_eq!(
        slices(src),
        vec![&b"a \\verb|{ %|\n\n"[..], &b"b\n"[..]]
    );
    let src = b"a \\verb*+} %+\n\nb\n";
    assert_eq!(
        slices(src),
        vec![&b"a \\verb*+} %+\n\n"[..], &b"b\n"[..]]
    );

    // An unterminated verbatim region suppresses all later cuts.
    let src = b"\\begin{verbatim}\n\nstuff\n";
    assert_eq!(slices(src), vec![&b"\\begin{verbatim}\n\nstuff\n"[..]]);
    assert!(paragraph_cuts(src).is_empty());
}

#[test]
fn input_lines_keep_line_boundaries_and_crlf() {
    let src = b"\\input{chapter}\r\n\r\nnext\r\n";
    let prefix = b"\\input{chapter}\r\n\r\n";
    assert_eq!(
        slices(src),
        vec![&prefix[..], &b"next\r\n"[..]]
    );
    assert_eq!(paragraph_cuts(src), vec![prefix.len()]);

    let src = b"\\input a\n\\input b\n\n\\input c\n";
    assert_eq!(
        slices(src),
        vec![&b"\\input a\n\\input b\n\n"[..], &b"\\input c\n"[..]]
    );
}

#[test]
fn explicit_par_boundaries_compose_with_blank_lines() {
    let src = b"one\\par two\\par\nthree\n";
    let regions = split_paragraphs(src);
    assert_eq!(regions.len(), 3);
    assert_eq!(
        slices(src),
        vec![
            &b"one\\par"[..],
            &b" two\\par"[..],
            &b"\nthree\n"[..]
        ]
    );
    assert_eq!(
        paragraph_cuts(src),
        vec![7, b"one\\par two\\par".len()]
    );
    assert_partition(src);
}

#[test]
fn content_defined_chunks_are_empty_or_short() {
    let config = ChunkConfig::new(8, 32, 4, 2);
    assert!(content_defined_chunks(b"", config).is_empty());
    assert_eq!(
        content_defined_chunks(b"abc", config),
        vec![Chunk::new(0, 3)]
    );
    assert_eq!(
        content_defined_chunks_default(b""),
        Vec::<Chunk>::new()
    );
}

#[test]
fn content_defined_chunks_are_deterministic_bounded_and_content_defined() {
    let data = pseudo_bytes(10_000);
    let config = ChunkConfig::new(64, 256, 16, 5);
    let chunks = content_defined_chunks(&data, config);

    assert!(chunks.len() > 10);
    assert_eq!(chunks.first().unwrap().start(), 0);
    assert_eq!(chunks.last().unwrap().end(), data.len());
    let mut cursor = 0usize;
    for (i, chunk) in chunks.iter().enumerate() {
        assert_eq!(chunk.start(), cursor);
        assert!(chunk.end() > chunk.start());
        assert!(chunk.end() <= data.len());
        assert!(chunk.len() <= config.max_chunk);
        if i + 1 < chunks.len() {
            assert!(chunk.len() >= config.min_chunk);
        }
        assert_eq!(chunk.bytes(&data), &data[chunk.range()]);
        cursor = chunk.end();
    }
    assert_eq!(cursor, data.len());
    let reconstructed: Vec<u8> = chunks
        .iter()
        .flat_map(|chunk| chunk.bytes(&data).iter().copied())
        .collect();
    assert_eq!(reconstructed, data);

    // Not every boundary is forced at max_chunk: the hash chooses cuts.
    assert!(chunks
        .iter()
        .take(chunks.len().saturating_sub(1))
        .any(|chunk| chunk.len() < config.max_chunk));

    // Same input/config yields identical cuts.
    assert_eq!(chunks, content_defined_chunks(&data, config));
    assert_eq!(
        content_defined_chunks(&data, config),
        content_defined_chunks(&data.clone(), config)
    );

    // Changing a byte near the end cannot change boundaries whose rolling
    // window does not include that byte (nor any earlier boundary).
    let mut changed = data.clone();
    let last = changed.len() - 1;
    changed[last] ^= 0xff;
    let changed_chunks = content_defined_chunks(&changed, config);
    let original_prefix: Vec<Chunk> = chunks
        .iter()
        .copied()
        .take_while(|chunk| chunk.end() <= last)
        .collect();
    let changed_prefix: Vec<Chunk> = changed_chunks
        .iter()
        .copied()
        .take_while(|chunk| chunk.end() <= last)
        .collect();
    assert!(!original_prefix.is_empty());
    assert_eq!(original_prefix, changed_prefix);
}

#[test]
fn content_defined_default_config_and_clamping() {
    let data = pseudo_bytes(200_000);
    let chunks = content_defined_chunks_default(&data);
    assert!(chunks.len() > 10);
    assert_eq!(chunks.first().unwrap().start(), 0);
    assert_eq!(chunks.last().unwrap().end(), data.len());
    for (i, chunk) in chunks.iter().enumerate() {
        assert!(chunk.len() <= 65_536);
        if i + 1 < chunks.len() {
            assert!(chunk.len() >= 1024);
        }
    }
    assert_eq!(
        chunks,
        content_defined_chunks(&data, ChunkConfig::DEFAULT)
    );

    // Degenerate zero sizes are clamped to one-byte chunks, not a panic or an
    // infinite loop.
    let config = ChunkConfig::new(0, 0, 0, 0);
    let chunks = content_defined_chunks(b"abcdef", config);
    assert_eq!(chunks.len(), 6);
    assert_eq!(chunks.first().unwrap().start(), 0);
    assert_eq!(chunks.last().unwrap().end(), 6);
}

#[test]
fn long_paragraph_regions_can_be_chunked_in_place() {
    let mut src = pseudo_bytes(3_000);
    src.extend_from_slice(b"\n\nnext paragraph\n");
    let regions = split_paragraphs(&src);
    assert_eq!(regions.len(), 2);
    let first = regions[0];
    let config = ChunkConfig::new(128, 512, 16, 4);
    let chunks = content_defined_chunks(first.bytes(&src), config);
    let reconstructed: Vec<u8> = chunks
        .iter()
        .flat_map(|chunk| chunk.bytes(first.bytes(&src)).iter().copied())
        .collect();
    assert_eq!(reconstructed, first.bytes(&src));
    assert!(chunks.len() > 1);
    // Chunk offsets are relative to the sliced region; adding the region start
    // gives absolute offsets in the document.
    for chunk in &chunks {
        let absolute = (first.start() + chunk.start())..(first.start() + chunk.end());
        assert_eq!(&src[absolute], chunk.bytes(first.bytes(&src)));
    }
}
