use prelum_input::{ContentStore, Digest, HostStorage, HostStore, MemoryHost, MemoryStore};

#[test]
fn put_and_get_round_trip_by_content_digest() {
    let mut store = MemoryStore::new(8);
    let key = store.put(b"layout page one");
    assert_eq!(key, Digest::of(b"layout page one"));
    assert_eq!(store.get(key), Some(b"layout page one".to_vec()));
    assert_eq!(store.get_verified(key), Some(b"layout page one".to_vec()));
    assert_eq!(store.get(Digest::of(b"missing")), None);
    assert_eq!(store.put(b"layout page one"), key);
    assert_eq!(store.len(), 1);
}

#[test]
fn bounded_store_evicts_deterministically_by_digest() {
    let mut store = MemoryStore::new(2);
    let first = store.put(b"one");
    let second = store.put(b"two");
    let third = store.put(b"three");
    assert_eq!(store.len(), 2);
    let keys = [first, second, third];
    let smallest = *keys.iter().min().unwrap();
    assert_eq!(store.get(smallest), None);
    for key in keys {
        if key != smallest {
            assert!(store.get(key).is_some());
        }
    }
    let mut tiny = MemoryStore::new(0);
    let key = tiny.put(b"discarded");
    assert_eq!(key, Digest::of(b"discarded"));
    assert!(tiny.is_empty());
    assert_eq!(tiny.get(key), None);
}

struct CorruptStore;
impl ContentStore for CorruptStore {
    fn get(&self, _key: Digest) -> Option<Vec<u8>> {
        Some(b"corrupt".to_vec())
    }
    fn put(&mut self, bytes: &[u8]) -> Digest {
        Digest::of(bytes)
    }
}

#[test]
fn corrupt_entries_are_cache_misses_not_results() {
    let store = CorruptStore;
    assert_eq!(store.get_verified(Digest::of(b"expected")), None);
}

#[test]
fn clearing_a_memory_store_forgets_entries() {
    let mut store = MemoryStore::new(4);
    let key = store.put(b"cached layout");
    assert_eq!(store.get_verified(key), Some(b"cached layout".to_vec()));
    store.clear();
    assert!(store.is_empty());
    assert_eq!(store.get(key), None);
    assert_eq!(store.get_verified(key), None);
    assert_eq!(store.put(b"cached layout"), key);
    assert_eq!(store.len(), 1);
}

#[test]
fn host_store_round_trips_through_a_host_backend() {
    let mut store = HostStore::new(MemoryHost::new(), 8);
    let key = store.put(b"host layout page");
    assert_eq!(key, Digest::of(b"host layout page"));
    assert_eq!(store.get(key), Some(b"host layout page".to_vec()));
    assert_eq!(store.get_verified(key), Some(b"host layout page".to_vec()));
    assert_eq!(store.get(Digest::of(b"missing")), None);
    assert_eq!(store.len(), 1);
    assert!(!store.is_empty());
    assert_eq!(store.host().len(), 1);
    assert!(store.host().load(&key.to_hex()).is_some());

    let reopened = HostStore::new(store.host().clone(), 8);
    assert_eq!(
        reopened.get_verified(key),
        Some(b"host layout page".to_vec())
    );

    let mut consumed = store.into_host();
    consumed.store(&"f".repeat(64), b"another host layout");
    let wrapped = HostStore::new(consumed, 8);
    assert_eq!(wrapped.len(), 2);
}

#[test]
fn host_store_treats_corrupt_entries_as_misses_and_repairs_them() {
    let mut host = MemoryHost::new();
    host.store("not-a-digest", b"unrelated");
    let mut store = HostStore::new(host, 8);
    let key = store.put(b"good host layout");
    assert_eq!(store.len(), 1);

    let name = key.to_hex();
    store
        .host_mut()
        .store(&name, b"corrupt host layout bytes");
    assert_eq!(store.get(key), None);
    assert_eq!(store.get_verified(key), None);

    store.host_mut().store(&name, b"truncated");
    assert_eq!(store.get_verified(key), None);

    assert_eq!(store.put(b"good host layout"), key);
    assert_eq!(store.get_verified(key), Some(b"good host layout".to_vec()));
    let host = store.into_host();
    assert_eq!(host.load(&name), Some(b"good host layout".to_vec()));
    assert_eq!(host.load("not-a-digest"), Some(b"unrelated".to_vec()));
    assert_eq!(host.len(), 2);
}

#[test]
fn host_store_bounds_and_prunes_deterministically() {
    let mut host = MemoryHost::new();
    host.store("not-a-digest", b"unrelated");
    let mut store = HostStore::new(host, 2);
    let first = store.put(b"one");
    let second = store.put(b"two");
    let third = store.put(b"three");
    assert_eq!(store.len(), 2);

    let mut ordered = [first, second, third].map(|key| (key.to_hex(), key));
    ordered.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let evicted = ordered[0].1;
    assert_eq!(store.get(evicted), None);
    assert!(store.get(ordered[1].1).is_some());
    assert!(store.get(ordered[2].1).is_some());
    assert_eq!(store.host().load("not-a-digest").as_deref(), Some(&b"unrelated"[..]));

    assert_eq!(store.prune(1), 1);
    assert_eq!(store.len(), 1);
    assert_eq!(store.prune(0), 1);
    assert_eq!(store.len(), 0);
    assert_eq!(store.host().load("not-a-digest").as_deref(), Some(&b"unrelated"[..]));

    let mut zero = HostStore::new(MemoryHost::new(), 0);
    let discarded = zero.put(b"discarded");
    assert_eq!(discarded, Digest::of(b"discarded"));
    assert_eq!(zero.get(discarded), None);
    assert!(zero.is_empty());
    assert!(zero.host().is_empty());
}
