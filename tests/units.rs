//! Tests for digesting, stable source units, positions, edit splices and undo.

use prelum_input::{
    content_digest, token_digest, visible_bytes, Digest, EditError, Pos, Sha256, SourceUnits,
    UnitId,
};

#[test]
fn sha256_matches_known_vectors_and_streams() {
    assert_eq!(
        Digest::of(b"").to_hex(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        Digest::of(b"abc").to_hex(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        Digest::of(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq").to_hex(),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );

    let data = b"the quick brown fox jumps over the lazy dog";
    let mut hasher = Sha256::new();
    for chunk in data.chunks(3) {
        hasher.update(chunk);
    }
    assert_eq!(hasher.finish(), Digest::of(data));
    assert_eq!(Digest::default(), Digest::ZERO);
}

#[test]
fn visible_bytes_strips_comments_and_normalizes_lines() {
    assert_eq!(visible_bytes(b"a % comment\r\nb\n"), b"a b\n");
    assert_eq!(visible_bytes(b"a\r\nb\rc"), b"a\nb\nc");
    // Escaped percent is significant; an escaped backslash still comments.
    assert_eq!(visible_bytes(b"a \\% b\n"), b"a \\% b\n");
    assert_eq!(visible_bytes(b"a \\\\% b\nc\n"), b"a \\\\c\n");
    // A comment runs to EOF when there is no line terminator.
    assert_eq!(visible_bytes(b"x% trailing"), b"x");
}

#[test]
fn comment_only_edits_keep_token_digest_equal() {
    let a = b"hello % old note\nworld\n";
    let b = b"hello % a much longer note\nworld\n";
    assert_ne!(content_digest(a), content_digest(b));
    assert_eq!(token_digest(a), token_digest(b));

    let mut doc = SourceUnits::new(a);
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let rand_line_token = doc.unit(ids[1]).unwrap().token_digest();
    let old_line_token = doc.unit(ids[0]).unwrap().token_digest();
    let raw_before = doc.digest();
    let token_before = doc.token_digest();

    // Replace "old note" inside the comment on the first line.
    let splice = doc.apply_edit(8, 16, b"a much longer note").unwrap();

    assert_eq!(doc.to_bytes(), b.to_vec());
    assert_ne!(doc.digest(), raw_before);
    assert_eq!(doc.token_digest(), token_before);
    assert_eq!(splice.token_digest_before, token_before);
    assert_eq!(splice.token_digest_after, token_before);
    assert!(splice.token_unchanged());
    assert_eq!(splice.removed_ids, vec![ids[0]]);
    assert_eq!(splice.inserted_ids.len(), 1);

    // The unaffected second line kept its stable id.
    assert_eq!(doc.unit(ids[1]).unwrap().token_digest(), rand_line_token);
    assert_eq!(doc.unit(ids[1]).unwrap().bytes(), b"world\n");
    // The replacement line has the same token digest as the old line.
    let new_line = doc.unit(splice.inserted_ids[0]).unwrap();
    assert_eq!(new_line.token_digest(), old_line_token);
    assert_eq!(doc.token_digest(), token_digest(&doc.to_bytes()));

    // Escaped percent is content, not a comment, so edits after it change the
    // token digest.
    assert_ne!(token_digest(b"a \\% b\n"), token_digest(b"a \\% c\n"));
}

#[test]
fn initial_units_positions_and_digests() {
    let text = b"alpha\nbeta\r\ngamma\rdelta";
    let doc = SourceUnits::new(text);
    assert_eq!(doc.to_bytes(), text);
    assert_eq!(doc.byte_len(), text.len());
    assert_eq!(doc.len(), 4);
    assert_eq!(doc.digest(), content_digest(text));
    assert_eq!(doc.token_digest(), token_digest(text));

    let expected: [&[u8]; 4] = [b"alpha\n", b"beta\r\n", b"gamma\r", b"delta"];
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    for (i, unit) in doc.units().iter().enumerate() {
        assert_eq!(unit.id(), ids[i]);
        assert_eq!(unit.bytes(), expected[i]);
        assert_eq!(unit.digest(), content_digest(expected[i]));
        assert_eq!(unit.token_digest(), token_digest(expected[i]));
    }
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));

    // Positions are unit id + byte offset within that unit; boundaries map to
    // the start of the following unit and the end maps to the final unit end.
    assert_eq!(doc.pos(0), Some(Pos::new(ids[0], 0)));
    assert_eq!(doc.pos(5), Some(Pos::new(ids[0], 5)));
    assert_eq!(doc.pos(6), Some(Pos::new(ids[1], 0)));
    assert_eq!(doc.pos(12), Some(Pos::new(ids[2], 0)));
    assert_eq!(
        doc.pos(text.len()),
        Some(Pos::new(ids[3], expected[3].len()))
    );
    assert_eq!(doc.pos(text.len() + 1), None);

    for offset in 0..=text.len() {
        let pos = doc.pos(offset).unwrap();
        assert_eq!(doc.offset(pos), Some(offset));
    }

    let span = doc.span(1..9).unwrap();
    assert_eq!(span.start(), Pos::new(ids[0], 1));
    assert_eq!(span.end(), Pos::new(ids[1], 3));
    assert!(!span.is_empty());
    let empty_span = doc.span(2..2).unwrap();
    assert!(empty_span.is_empty());
    let reversed_start = 3usize;
    let reversed_end = 2usize;
    assert!(doc.span(reversed_start..reversed_end).is_none());
    assert!(doc.span(0..text.len() + 1).is_none());

    let empty = SourceUnits::empty();
    assert!(empty.is_empty());
    assert_eq!(empty.byte_len(), 0);
    assert_eq!(empty.digest(), content_digest(b""));
    assert_eq!(empty.token_digest(), token_digest(b""));
    assert!(empty.pos(0).is_none());
    assert_eq!(SourceUnits::from_bytes(b"").to_bytes(), b"");
}

#[test]
fn replacement_inside_unit_preserves_other_ids() {
    let mut doc = SourceUnits::new(b"one\ntwo\nthree\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();

    let start = doc.pos(4).unwrap(); // start of "two"
    let end = doc.pos(7).unwrap(); // after "two"
    let splice = doc.apply_edit_at(start, end, b"TWO").unwrap();

    assert_eq!(doc.to_bytes(), b"one\nTWO\nthree\n");
    assert_eq!(splice.removed_ids, vec![ids[1]]);
    assert_eq!(splice.inserted_ids.len(), 1);
    assert_ne!(splice.inserted_ids[0], ids[1]);
    assert!(!splice.token_unchanged());

    // Unaffected units keep both ids and bytes.
    assert_eq!(doc.unit(ids[0]).unwrap().bytes(), b"one\n");
    assert_eq!(doc.unit(ids[2]).unwrap().bytes(), b"three\n");
    assert!(doc.unit(ids[1]).is_none());
    assert_eq!(
        doc.unit(splice.inserted_ids[0]).unwrap().bytes(),
        b"TWO\n"
    );
    assert_eq!(doc.digest(), content_digest(b"one\nTWO\nthree\n"));
    assert_eq!(
        doc.token_digest(),
        token_digest(b"one\nTWO\nthree\n")
    );
}

#[test]
fn insertion_inside_unit_splits_only_that_unit() {
    let mut doc = SourceUnits::new(b"aa\nbb\ncc\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();

    // Insert two newlines in the middle of the "bb" line; it becomes three
    // units while the first and last lines keep their ids.
    let splice = doc.apply_edit(4, 4, b"\nXX\n").unwrap();

    assert_eq!(doc.to_bytes(), b"aa\nb\nXX\nb\ncc\n");
    assert_eq!(splice.removed_ids, vec![ids[1]]);
    assert_eq!(splice.inserted_ids.len(), 3);
    assert_eq!(doc.unit(ids[0]).unwrap().bytes(), b"aa\n");
    assert_eq!(doc.unit(ids[2]).unwrap().bytes(), b"cc\n");
    assert!(doc.unit(ids[1]).is_none());
    assert_eq!(doc.token_digest(), token_digest(&doc.to_bytes()));
}

#[test]
fn insertion_at_line_boundaries_and_document_edges() {
    // Inserting a complete line at a boundary keeps the following line's id.
    let mut doc = SourceUnits::new(b"a\nb\nc\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(2, 2, b"X\n").unwrap();
    assert_eq!(doc.to_bytes(), b"a\nX\nb\nc\n");
    assert!(splice.removed_ids.is_empty());
    assert_eq!(splice.inserted_ids.len(), 1);
    assert_eq!(doc.unit(ids[1]).unwrap().bytes(), b"b\n");
    assert_eq!(doc.unit(ids[2]).unwrap().bytes(), b"c\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"X\n");

    // Inserting without a newline at a boundary joins the following line, so
    // that line is affected while the previous line stays stable.
    let mut doc = SourceUnits::new(b"a\nb\nc\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(2, 2, b"X").unwrap();
    assert_eq!(doc.to_bytes(), b"a\nXb\nc\n");
    assert_eq!(splice.removed_ids, vec![ids[1]]);
    assert_eq!(doc.unit(ids[0]).unwrap().bytes(), b"a\n");
    assert_eq!(doc.unit(ids[2]).unwrap().bytes(), b"c\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"Xb\n");

    // Inserting at the end of a terminated final line appends a new unit.
    let mut doc = SourceUnits::new(b"a\n");
    let a = doc.units()[0].id();
    let splice = doc.apply_edit(2, 2, b"b").unwrap();
    assert_eq!(doc.to_bytes(), b"a\nb");
    assert!(splice.removed_ids.is_empty());
    assert_eq!(doc.unit(a).unwrap().bytes(), b"a\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"b");

    // Inserting at the end of an unterminated final line extends that line.
    let mut doc = SourceUnits::new(b"a\nfinal");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(doc.byte_len(), doc.byte_len(), b"!").unwrap();
    assert_eq!(doc.to_bytes(), b"a\nfinal!");
    assert_eq!(splice.removed_ids, vec![ids[1]]);
    assert_eq!(doc.unit(ids[0]).unwrap().bytes(), b"a\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"final!");

    // Empty documents accept an insertion at byte zero.
    let mut doc = SourceUnits::empty();
    let splice = doc.apply_edit(0, 0, b"x\ny").unwrap();
    assert_eq!(doc.to_bytes(), b"x\ny");
    assert_eq!(doc.len(), 2);
    assert_eq!(splice.inserted_ids.len(), 2);
    assert_eq!(doc.digest(), content_digest(b"x\ny"));
}

#[test]
fn deletion_whole_unit_and_newline_merging() {
    // Deleting a whole line removes only that unit.
    let mut doc = SourceUnits::new(b"one\ntwo\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(0, 4, b"").unwrap();
    assert_eq!(doc.to_bytes(), b"two\n");
    assert_eq!(splice.removed_ids, vec![ids[0]]);
    assert!(splice.inserted_ids.is_empty());
    assert_eq!(doc.unit(ids[1]).unwrap().bytes(), b"two\n");

    // Deleting a line terminator merges the two adjacent lines; both are
    // affected, later lines keep their ids.
    let mut doc = SourceUnits::new(b"foo\nbar\nbaz\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(3, 4, b"").unwrap();
    assert_eq!(doc.to_bytes(), b"foobar\nbaz\n");
    assert_eq!(splice.removed_ids, vec![ids[0], ids[1]]);
    assert_eq!(splice.inserted_ids.len(), 1);
    assert_eq!(doc.unit(ids[2]).unwrap().bytes(), b"baz\n");
    assert_eq!(
        doc.unit(splice.inserted_ids[0]).unwrap().bytes(),
        b"foobar\n"
    );

    // CRLF is one line terminator; removing it joins the lines as well.
    let mut doc = SourceUnits::new(b"a\r\nb\r\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(1, 3, b"").unwrap();
    assert_eq!(doc.to_bytes(), b"ab\r\n");
    assert_eq!(splice.removed_ids, vec![ids[0], ids[1]]);
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"ab\r\n");
}

#[test]
fn edit_spanning_partial_multiple_units() {
    let mut doc = SourceUnits::new(b"aaa\nbbb\nccc\nddd\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(1, 10, b"X").unwrap();

    assert_eq!(doc.to_bytes(), b"aXc\nddd\n");
    assert_eq!(splice.removed_ids, vec![ids[0], ids[1], ids[2]]);
    assert_eq!(splice.inserted_ids.len(), 1);
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"aXc\n");
    assert_eq!(doc.unit(ids[3]).unwrap().bytes(), b"ddd\n");
}

#[test]
fn common_prefix_and_suffix_narrow_the_splice() {
    let mut doc = SourceUnits::new(b"aaa\nbbb\nccc\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();

    // The caller passes the whole document as the range, but only the middle
    // line changes after trimming the common prefix/suffix.
    let splice = doc.apply_edit(0, 12, b"aaa\nBBB\nccc\n").unwrap();

    assert_eq!(doc.to_bytes(), b"aaa\nBBB\nccc\n");
    assert_eq!(splice.removed_ids, vec![ids[1]]);
    assert_eq!(doc.unit(ids[0]).unwrap().bytes(), b"aaa\n");
    assert_eq!(doc.unit(ids[2]).unwrap().bytes(), b"ccc\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"BBB\n");
}

#[test]
fn noop_edit_preserves_every_unit_id() {
    let mut doc = SourceUnits::new(b"x\ny\n");
    let before: Vec<(UnitId, Vec<u8>)> = doc
        .units()
        .iter()
        .map(|u| (u.id(), u.bytes().to_vec()))
        .collect();
    let digest = doc.digest();
    let token = doc.token_digest();

    let splice = doc.apply_edit(0, 4, b"x\ny\n").unwrap();
    assert!(splice.is_noop());
    assert!(splice.removed_ids.is_empty());
    assert!(splice.inserted_ids.is_empty());
    assert_eq!(splice.digest_before, digest);
    assert_eq!(splice.digest_after, digest);
    assert_eq!(splice.token_digest_after, token);
    assert_eq!(doc.digest(), digest);
    assert_eq!(doc.token_digest(), token);

    let after: Vec<(UnitId, Vec<u8>)> = doc
        .units()
        .iter()
        .map(|u| (u.id(), u.bytes().to_vec()))
        .collect();
    assert_eq!(after, before);

    // Undo of a no-op succeeds and leaves the document unchanged.
    doc.undo(&splice).unwrap();
    assert_eq!(
        doc.units()
            .iter()
            .map(|u| (u.id(), u.bytes().to_vec()))
            .collect::<Vec<_>>(),
        before
    );
}

#[test]
fn undo_restores_exact_bytes_ids_and_digests() {
    let mut doc = SourceUnits::new(b"one\ntwo\nthree\n");
    let before_bytes = doc.to_bytes();
    let before_units: Vec<(UnitId, Vec<u8>)> = doc
        .units()
        .iter()
        .map(|u| (u.id(), u.bytes().to_vec()))
        .collect();
    let before_digest = doc.digest();
    let before_token = doc.token_digest();

    let splice = doc.apply_edit(1, 8, b"X\nY\n").unwrap();
    assert_eq!(doc.to_bytes(), b"oX\nY\nthree\n");
    let max_inserted = splice
        .inserted_ids
        .iter()
        .map(|id| id.raw())
        .max()
        .unwrap();

    doc.undo(&splice).unwrap();
    assert_eq!(doc.to_bytes(), before_bytes);
    assert_eq!(doc.digest(), before_digest);
    assert_eq!(doc.token_digest(), before_token);
    let after_units: Vec<(UnitId, Vec<u8>)> = doc
        .units()
        .iter()
        .map(|u| (u.id(), u.bytes().to_vec()))
        .collect();
    assert_eq!(after_units, before_units);

    // Ids allocated for the undone edit are not handed out again.
    let next = doc.apply_edit(0, 0, b"Z").unwrap();
    assert!(next
        .inserted_ids
        .iter()
        .all(|id| id.raw() > max_inserted));

    // Undoing twice, or after diverging, is rejected instead of corrupting.
    assert_eq!(doc.undo(&splice), Err(EditError::UndoMismatch));
    let mut doc2 = SourceUnits::new(b"a\nb\n");
    let splice2 = doc2.apply_edit(0, 1, b"A").unwrap();
    doc2.apply_edit(2, 3, b"B").unwrap();
    assert_eq!(doc2.to_bytes(), b"A\nB\n");
    assert_eq!(doc2.undo(&splice2), Err(EditError::UndoMismatch));
    assert_eq!(doc2.to_bytes(), b"A\nB\n");
}

#[test]
fn positions_stay_stable_across_earlier_edits() {
    let mut doc = SourceUnits::new(b"first\nsecond\nthird\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let before_len = doc.byte_len();
    let third_pos = doc.pos(before_len - 2).unwrap();
    assert_eq!(third_pos.unit(), ids[2]);
    let old_offset = doc.offset(third_pos).unwrap();

    let splice = doc.apply_edit(0, 2, b"FIRST-LONGER").unwrap();
    let delta = doc.byte_len() - before_len;
    assert_eq!(doc.offset(third_pos).unwrap(), old_offset + delta);
    assert_eq!(doc.unit(third_pos.unit()).unwrap().bytes(), b"third\n");

    // A position whose unit was removed is rejected as stale, not remapped.
    let removed = id_of_first_removed(&splice).unwrap();
    assert_eq!(
        doc.apply_edit_at(Pos::new(removed, 0), Pos::new(removed, 1), b"x"),
        Err(EditError::UnknownUnit(removed))
    );

    let last = doc.units().last().unwrap();
    let last_id = last.id();
    let last_len = last.len();
    assert_eq!(
        doc.apply_edit_at(
            Pos::new(last_id, last_len + 1),
            Pos::new(last_id, last_len + 1),
            b""
        ),
        Err(EditError::OffsetOutOfBounds {
            unit: last_id,
            offset: last_len + 1,
            len: last_len,
        })
    );
}

fn id_of_first_removed(splice: &prelum_input::Splice) -> Option<UnitId> {
    splice.removed_ids.first().copied()
}

#[test]
fn invalid_ranges_are_rejected() {
    let mut doc = SourceUnits::new(b"abc\n");
    assert_eq!(
        doc.apply_edit(3, 1, b""),
        Err(EditError::InvalidRange { start: 3, end: 1 })
    );
    assert_eq!(
        doc.apply_edit(0, 5, b""),
        Err(EditError::RangeOutOfBounds {
            start: 0,
            end: 5,
            len: 4
        })
    );
    assert_eq!(doc.to_bytes(), b"abc\n");

    // Reversed opaque positions are also rejected.
    let p0 = doc.pos(3).unwrap();
    let p1 = doc.pos(0).unwrap();
    assert_eq!(
        doc.apply_edit_at(p0, p1, b"x"),
        Err(EditError::InvalidRange { start: 3, end: 0 })
    );
}

#[test]
fn apply_edit_at_matches_byte_edit_for_cross_unit_span() {
    let mut by_pos = SourceUnits::new(b"aa\nbb\ncc\n");
    let mut by_byte = by_pos.clone();
    let span = by_pos.span(2..9).unwrap();
    let s1 = by_pos
        .apply_edit_at(span.start(), span.end(), b"X\nY")
        .unwrap();
    let s2 = by_byte.apply_edit(2, 9, b"X\nY").unwrap();
    assert_eq!(s1, s2);
    assert_eq!(by_pos.to_bytes(), by_byte.to_bytes());
}


#[test]
fn crlf_boundaries_stay_in_one_unit_after_edits() {
    // Inserting LF after a line ending in CR joins the CRLF terminator into
    // one unit and affects the preceding unit, while the following line keeps
    // its id.
    let mut doc = SourceUnits::new(b"a\rb\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(2, 2, b"\n").unwrap();
    assert_eq!(doc.to_bytes(), b"a\r\nb\n");
    assert_eq!(splice.removed_ids, vec![ids[0]]);
    assert_eq!(doc.unit(ids[1]).unwrap().bytes(), b"b\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"a\r\n");

    // Appending LF after a final CR forms CRLF in the merged final unit.
    let mut doc = SourceUnits::new(b"a\nb\r");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(doc.byte_len(), doc.byte_len(), b"\n").unwrap();
    assert_eq!(doc.to_bytes(), b"a\nb\r\n");
    assert_eq!(splice.removed_ids, vec![ids[1]]);
    assert_eq!(doc.unit(ids[0]).unwrap().bytes(), b"a\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"b\r\n");

    // Inserting CR before an LF line terminator creates one CRLF unit.
    let mut doc = SourceUnits::new(b"a\nb\n");
    let ids: Vec<UnitId> = doc.units().iter().map(|u| u.id()).collect();
    let splice = doc.apply_edit(1, 1, b"\r").unwrap();
    assert_eq!(doc.to_bytes(), b"a\r\nb\n");
    assert_eq!(splice.removed_ids, vec![ids[0]]);
    assert_eq!(doc.unit(ids[1]).unwrap().bytes(), b"b\n");
    assert_eq!(doc.unit(splice.inserted_ids[0]).unwrap().bytes(), b"a\r\n");

    // Deleting only the CR or only the LF of a CRLF pair leaves a valid lone
    // terminator and canonical units.
    let mut doc = SourceUnits::new(b"a\r\nb\n");
    let splice = doc.apply_edit(1, 2, b"").unwrap();
    assert_eq!(doc.to_bytes(), b"a\nb\n");
    assert_eq!(splice.inserted_ids.len(), 1);
    assert_eq!(doc.units()[0].bytes(), b"a\n");
    assert_eq!(doc.units()[1].bytes(), b"b\n");
    let mut doc = SourceUnits::new(b"a\r\nb\n");
    let splice = doc.apply_edit(2, 3, b"").unwrap();
    assert_eq!(doc.to_bytes(), b"a\rb\n");
    assert_eq!(splice.inserted_ids.len(), 1);
    assert_eq!(doc.units()[0].bytes(), b"a\r");
    assert_eq!(doc.units()[1].bytes(), b"b\n");
}

fn reference_line_ranges(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                i += 1;
                out.push((start, i));
                start = i;
            }
            b'\r' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                out.push((start, i));
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        out.push((start, bytes.len()));
    }
    out
}

fn lcg(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state
}

#[test]
fn randomized_edits_preserve_canonical_units_digests_and_undo() {
    let alphabet = b"ab {}\\%\n\r";
    let mut state = 0x0123_4567_89ab_cdefu64;
    let mut text = b"alpha\nbeta\r\ngamma\n\n% {comment}\n".to_vec();
    let mut doc = SourceUnits::new(&text);

    for step in 0..1000 {
        let start = (lcg(&mut state) as usize) % (text.len() + 1);
        let max_len = text.len() - start;
        let span_len = if max_len == 0 {
            0
        } else {
            (lcg(&mut state) as usize) % (max_len + 1)
        };
        let end = start + span_len;
        let repl_len = (lcg(&mut state) as usize) % 11;
        let mut repl = Vec::with_capacity(repl_len);
        for _ in 0..repl_len {
            let pick = (lcg(&mut state) as usize) % alphabet.len();
            repl.push(alphabet[pick]);
        }

        let before_text = text.clone();
        let before_digest = doc.digest();
        let before_token = doc.token_digest();
        let before_units: Vec<(UnitId, Vec<u8>)> = doc
            .units()
            .iter()
            .map(|u| (u.id(), u.bytes().to_vec()))
            .collect();

        let splice = doc.apply_edit(start, end, &repl).unwrap();
        let mut after_text = before_text.clone();
        after_text.splice(start..end, repl.iter().copied());
        assert_eq!(doc.to_bytes(), after_text, "step {step}");
        assert_eq!(doc.byte_len(), after_text.len(), "step {step}");
        assert_eq!(doc.digest(), content_digest(&after_text), "step {step}");
        let expected: Vec<&[u8]> = reference_line_ranges(&after_text)
            .into_iter()
            .map(|(s, e)| &after_text[s..e])
            .collect();
        let actual: Vec<&[u8]> = doc.units().iter().map(|u| u.bytes()).collect();
        assert_eq!(actual, expected, "step {step} text={after_text:?}");
        assert_eq!(
            doc.token_digest(),
            token_digest(&after_text),
            "step {step} text={after_text:?} units={actual:?}"
        );

        if !after_text.is_empty() {
            for offset in [0, after_text.len() / 2, after_text.len()] {
                let pos = doc.pos(offset).unwrap();
                assert_eq!(doc.offset(pos), Some(offset));
            }
        }

        if step % 4 == 0 {
            doc.undo(&splice).unwrap();
            assert_eq!(doc.to_bytes(), before_text, "undo step {step}");
            assert_eq!(doc.digest(), before_digest, "undo step {step}");
            assert_eq!(doc.token_digest(), before_token, "undo step {step}");
            let restored: Vec<(UnitId, Vec<u8>)> = doc
                .units()
                .iter()
                .map(|u| (u.id(), u.bytes().to_vec()))
                .collect();
            assert_eq!(restored, before_units, "undo step {step}");
            let _reapply = doc.apply_edit(start, end, &repl).unwrap();
            assert_eq!(doc.to_bytes(), after_text, "step {step}");
        }
        text = after_text;
    }
}
