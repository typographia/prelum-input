use prelum_input::{run_to_fixed_point, run_to_fixed_point_memo, DocumentMemo, DocumentState, RoundStop};

#[test]
fn digest_is_order_independent_and_content_sensitive() {
    let mut a = DocumentState::new();
    a.set("doc.aux", b"\\relax\n");
    a.set("doc.toc", b"");
    let mut b = DocumentState::new();
    b.set("doc.toc", b"");
    b.set("doc.aux", b"\\relax\n");
    assert_eq!(a.digest(), b.digest());
    b.set("doc.aux", b"\\relax\n\\newlabel{x}{1}\n");
    assert_ne!(a.digest(), b.digest());
    assert_eq!(a.len(), 2);
    assert!(!a.is_empty());
    assert_eq!(a.get("doc.aux"), Some(&b"\\relax\n"[..]));
    assert_eq!(a.files().count(), 2);
}

#[test]
fn rounds_stop_when_state_digest_is_unchanged() {
    let mut initial = DocumentState::new();
    initial.set("doc.aux", b"");
    let mut runs = 0;
    let (state, stop) = run_to_fixed_point(initial, 5, |previous| {
        runs += 1;
        let mut next = previous.clone();
        if previous.get("doc.aux") == Some(&b""[..]) {
            next.set("doc.aux", b"\\newlabel{x}{1}");
        }
        next
    });
    assert_eq!(runs, 2);
    assert_eq!(stop, RoundStop::Stable { passes: 2, digest: state.digest() });
    assert!(stop.is_stable());
    assert_eq!(state.get("doc.aux"), Some(&b"\\newlabel{x}{1}"[..]));
}

#[test]
fn unstable_history_is_reported_as_unsettled_at_the_budget() {
    let initial = DocumentState::new();
    let mut counter = 0u8;
    let (_, stop) = run_to_fixed_point(initial, 3, |_| {
        counter = counter.wrapping_add(1);
        let mut next = DocumentState::new();
        next.set("doc.aux", format!("pass {counter}"));
        next
    });
    assert!(!stop.is_stable());
    assert!(matches!(stop, RoundStop::Unsettled { passes: 3, .. }));
    let (empty, zero) = run_to_fixed_point(DocumentState::new(), 0, |s| s.clone());
    assert!(empty.is_empty());
    assert_eq!(zero, RoundStop::Unsettled { passes: 0, digest: DocumentState::new().digest() });
}

#[test]
fn removing_a_file_changes_the_digest() {
    let mut state = DocumentState::new();
    state.set("a.aux", b"1");
    let before = state.digest();
    assert_eq!(state.remove("a.aux"), Some(b"1".to_vec()));
    assert_ne!(state.digest(), before);
    assert!(state.is_empty());
}

#[test]
fn replacing_one_file_updates_only_its_content() {
    let mut state = DocumentState::new();
    state.set("a.aux", b"one");
    state.set("b.toc", b"keep");
    let before = state.digest();
    state.set("a.aux", b"two");
    assert_ne!(state.digest(), before);
    assert_eq!(state.get("a.aux"), Some(&b"two"[..]));
    assert_eq!(state.get("b.toc"), Some(&b"keep"[..]));
    let names: Vec<&str> = state.files().map(|(name, _)| name).collect();
    assert_eq!(names, ["a.aux", "b.toc"]);
}

#[test]
fn document_memo_reuses_state_and_computes_when_disabled() {
    let input = DocumentState::new().digest();
    let mut memo = DocumentMemo::new(4);
    let mut calls = 0;
    let first = memo.step(input, || {
        calls += 1;
        let mut state = DocumentState::new();
        state.set("doc.aux", b"\\relax\n");
        state
    });
    let second = memo.step(input, || {
        calls += 1;
        DocumentState::new()
    });
    assert_eq!((calls, first.digest()), (1, second.digest()));
    assert_eq!(memo.stats().hits, 1);
    assert_eq!(memo.stats().misses, 1);

    let mut off = DocumentMemo::new(0);
    let mut off_calls = 0;
    let state = off.step(input, || {
        off_calls += 1;
        DocumentState::new()
    });
    assert!(state.is_empty());
    assert_eq!(off_calls, 1);
    assert_eq!(off.stats().misses, 1);
}

#[test]
fn warm_document_memo_avoids_replaying_steps_without_extra_passes() {
    fn step(state: &DocumentState) -> DocumentState {
        let mut next = state.clone();
        let count: u32 = state
            .get("doc.aux")
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        if count < 2 {
            next.set("doc.aux", format!("{}\n", count + 1));
        }
        next
    }
    let mut memo = DocumentMemo::new(8);
    let mut cold_calls = 0usize;
    let cold_initial = {
        let mut state = DocumentState::new();
        state.set("doc.aux", b"0\n");
        state
    };
    let (cold, cold_stop) = run_to_fixed_point_memo(cold_initial, 5, &mut memo, |state| {
        cold_calls += 1;
        step(state)
    });
    assert!(cold_stop.is_stable());
    assert_eq!(cold_calls, 3);
    assert_eq!(cold.get("doc.aux"), Some(&b"2\n"[..]));

    let warm_initial = {
        let mut state = DocumentState::new();
        state.set("doc.aux", b"0\n");
        state
    };
    let mut warm_calls = 0usize;
    let (warm, warm_stop) = run_to_fixed_point_memo(warm_initial, 5, &mut memo, |state| {
        warm_calls += 1;
        step(state)
    });
    assert!(warm_stop.is_stable());
    assert_eq!(warm_calls, 0, "all input digests were memoized");
    assert_eq!(warm.digest(), cold.digest());
    assert_eq!(warm_stop, cold_stop);
}
