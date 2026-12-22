use prelum_input::{Digest, Memo};

fn key(n: u8) -> Digest {
    Digest::of(&[n])
}

#[test]
fn rule_success_a_hit_returns_the_cached_value() {
    let mut memo = Memo::new(2);
    assert_eq!(memo.get(&key(1)), None);
    memo.insert(key(1), 10);
    assert_eq!(memo.get(&key(1)), Some(&10));
    let stats = memo.stats();
    assert_eq!((stats.hits, stats.misses, stats.len), (1, 1, 1));
}

#[test]
fn rule_success_least_recently_used_is_evicted_deterministically() {
    let mut memo = Memo::new(2);
    memo.insert(key(1), "one");
    memo.insert(key(2), "two");
    assert_eq!(memo.get(&key(1)), Some(&"one"));
    memo.insert(key(3), "three");
    assert_eq!(memo.get(&key(2)), None);
    assert_eq!(memo.get(&key(1)), Some(&"one"));
    assert_eq!(memo.get(&key(3)), Some(&"three"));
    assert_eq!(memo.stats().evictions, 1);
    let order: Vec<_> = [1u8, 2, 3]
        .into_iter()
        .map(|n| memo.get(&key(n)).copied())
        .collect();
    assert_eq!(order, [Some("one"), None, Some("three")]);
}

#[test]
fn rule_success_replace_and_zero_capacity_are_bounded() {
    let mut memo = Memo::new(1);
    assert_eq!(memo.insert(key(1), 1), None);
    assert_eq!(memo.insert(key(1), 2), Some(1));
    assert_eq!(memo.len(), 1);
    let mut off: Memo<u8> = Memo::new(0);
    assert_eq!(off.insert(key(1), 1), None);
    assert_eq!(off.get(&key(1)), None);
    assert!(off.is_empty());
    assert_eq!(off.get_or_insert_with(key(1), || 9), None);
}

#[test]
fn rule_success_get_or_compute_always_returns_value() {
    let mut cache = Memo::new(2);
    let mut calls = 0;
    let first = cache.get_or_compute(key(3), || {
        calls += 1;
        11
    });
    let second = cache.get_or_compute(key(3), || {
        calls += 1;
        99
    });
    assert_eq!((first, second, calls), (11, 11, 1));
    assert_eq!(cache.stats().hits, 1);

    let mut off: Memo<u8> = Memo::new(0);
    let mut cold_calls = 0;
    let cold = off.get_or_compute(key(3), || {
        cold_calls += 1;
        7
    });
    assert_eq!((cold, cold_calls), (7, 1));
    assert!(off.is_empty());
    assert_eq!(off.stats().misses, 1);
}

#[test]
fn rule_success_get_or_insert_computes_once() {
    let mut memo = Memo::new(4);
    let mut calls = 0;
    let first = *memo
        .get_or_insert_with(key(7), || {
            calls += 1;
            42
        })
        .expect("positive capacity stores");
    let second = *memo
        .get_or_insert_with(key(7), || {
            calls += 1;
            99
        })
        .expect("positive capacity stores");
    assert_eq!((first, second, calls), (42, 42, 1));
    assert_eq!(memo.remove(&key(7)), Some(42));
    assert_eq!(memo.len(), 0);
}

#[test]
fn rule_success_two_caches_do_not_share_state() {
    let mut a = Memo::new(2);
    let mut b: Memo<u8> = Memo::new(2);
    a.insert(key(1), 1);
    assert_eq!(b.get(&key(1)), None);
    assert_eq!(a.get(&key(1)), Some(&1));
}

#[test]
fn rule_success_remove_keeps_lru_order_index_consistent() {
    let mut memo = Memo::new(2);
    memo.insert(key(1), 1);
    memo.insert(key(2), 2);
    assert_eq!(memo.remove(&key(1)), Some(1));
    memo.insert(key(3), 3);
    assert_eq!(memo.len(), 2);
    assert_eq!(memo.get(&key(2)), Some(&2));
    memo.insert(key(4), 4);
    assert_eq!(memo.get(&key(3)), None);
    assert_eq!(memo.get(&key(2)), Some(&2));
    assert_eq!(memo.get(&key(4)), Some(&4));
    assert_eq!(memo.stats().evictions, 1);
}

#[test]
fn rule_success_clear_resets_entries_but_preserves_lifetime_stats() {
    let mut memo = Memo::new(2);
    memo.insert(key(1), 1);
    assert_eq!(memo.get(&key(1)), Some(&1));
    memo.clear();
    assert!(memo.is_empty());
    assert_eq!(memo.get(&key(1)), None);
    memo.insert(key(2), 2);
    assert_eq!(memo.get(&key(2)), Some(&2));
    let stats = memo.stats();
    assert_eq!(stats.hits, 2);
    assert_eq!(stats.misses, 1);
    assert_eq!(stats.insertions, 2);
    assert_eq!(stats.len, 1);
}


#[test]
fn rule_success_stats_report_hit_rate() {
    let mut memo = Memo::new(2);
    assert_eq!(memo.stats().hit_rate(), 0.0);
    memo.insert(key(1), 1);
    assert_eq!(memo.get(&key(1)), Some(&1));
    assert_eq!(memo.get(&key(2)), None);
    assert!((memo.stats().hit_rate() - 0.5).abs() < f64::EPSILON);
}


#[test]
fn rule_success_get_or_insert_counts_one_lookup_per_call() {
    let mut memo = Memo::new(2);
    assert_eq!(*memo.get_or_insert_with(key(1), || 1).unwrap(), 1);
    assert_eq!(memo.stats().hits, 0);
    assert_eq!(memo.stats().misses, 1);
    assert_eq!(*memo.get_or_insert_with(key(1), || 2).unwrap(), 1);
    assert_eq!(memo.stats().hits, 1);
    assert_eq!(memo.stats().misses, 1);
}
