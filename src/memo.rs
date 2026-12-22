//! A bounded, deterministic, digest-keyed memo table.
//!
//! Tier-1 incremental layout uses exact content digests as keys.  This is the
//! smallest useful cache for those pure functions: bounded by entry count,
//! recency-ordered with a monotonic logical clock (never wall-clock time),
//! single-threaded and wasm-safe.  Eviction compares unique logical ticks, so
//! replacement order does not depend on `HashMap` iteration order.

use std::collections::{BTreeMap, HashMap};

use crate::digest::Digest;

struct Entry<V> {
    value: V,
    last_used: u64,
}

/// Counters for a [`Memo`] (handy for warm/cold reports and tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub insertions: u64,
    pub len: usize,
    pub capacity: usize,
}

impl MemoStats {
    /// The fraction of lookups that hit, or zero before any lookup.
    #[must_use]
    pub fn hit_rate(&self) -> f64 {
        let lookups = self.hits.saturating_add(self.misses);
        if lookups == 0 {
            0.0
        } else {
            self.hits as f64 / lookups as f64
        }
    }
}

/// A bounded digest-keyed cache with least-recently-used eviction.
pub struct Memo<V> {
    capacity: usize,
    entries: HashMap<Digest, Entry<V>>,
    /// Last-use ticks in order; `pop_first` gives the eviction victim in
    /// O(log n) and is deterministic because ticks are unique.
    order: BTreeMap<u64, Digest>,
    clock: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
    insertions: u64,
}

impl<V> Memo<V> {
    /// A cache holding at most `capacity` entries; zero disables storage.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::with_capacity(capacity.min(1024)),
            order: BTreeMap::new(),
            clock: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
            insertions: 0,
        }
    }

    /// The entry for `key`, marking it most recently used.
    pub fn get(&mut self, key: &Digest) -> Option<&V> {
        if let Some(entry) = self.entries.get_mut(key) {
            self.clock = self.clock.saturating_add(1);
            self.order.remove(&entry.last_used);
            entry.last_used = self.clock;
            self.order.insert(self.clock, *key);
            self.hits = self.hits.saturating_add(1);
            Some(&entry.value)
        } else {
            self.misses = self.misses.saturating_add(1);
            None
        }
    }

    /// Look up `key`, computing and inserting its value on a miss.
    ///
    /// Returns `None` only for a zero-capacity cache, which cannot store.
    pub fn get_or_insert_with(&mut self, key: Digest, make: impl FnOnce() -> V) -> Option<&V> {
        if self.capacity == 0 {
            self.misses = self.misses.saturating_add(1);
            return None;
        }
        if self.entries.contains_key(&key) {
            return self.get(&key);
        }
        self.misses = self.misses.saturating_add(1);
        let value = make();
        self.insert(key, value);
        self.entries.get(&key).map(|entry| &entry.value)
    }

    /// Look up `key`, computing its value on a miss, and always return a value.
    ///
    /// Unlike [`get_or_insert_with`](Self::get_or_insert_with), this also
    /// computes and returns the value when the cache has zero capacity, so a
    /// disabled cache behaves exactly like a cold run.  Copies stored values,
    /// so `V` must be cheap to clone (or wrap it in `Rc`/`Arc`).
    pub fn get_or_compute(&mut self, key: Digest, make: impl FnOnce() -> V) -> V
    where
        V: Clone,
    {
        if self.capacity == 0 {
            self.misses = self.misses.saturating_add(1);
            return make();
        }
        if self.entries.contains_key(&key) {
            let value = self.get(&key).expect("entry exists").clone();
            return value;
        }
        self.misses = self.misses.saturating_add(1);
        let value = make();
        self.insert(key, value.clone());
        value
    }

    /// Insert or replace `key`, evicting the least recently used entry when full.
    pub fn insert(&mut self, key: Digest, value: V) -> Option<V> {
        if self.capacity == 0 {
            return None;
        }
        self.clock = self.clock.saturating_add(1);
        let tick = self.clock;
        if let Some(entry) = self.entries.get_mut(&key) {
            self.order.remove(&entry.last_used);
            let old = std::mem::replace(&mut entry.value, value);
            entry.last_used = tick;
            self.order.insert(tick, key);
            self.insertions = self.insertions.saturating_add(1);
            return Some(old);
        }
        while self.entries.len() >= self.capacity {
            let Some((_, victim)) = self.order.pop_first() else {
                break;
            };
            self.entries.remove(&victim);
            self.evictions = self.evictions.saturating_add(1);
        }
        self.order.insert(tick, key);
        self.entries.insert(key, Entry { value, last_used: tick });
        self.insertions = self.insertions.saturating_add(1);
        None
    }

    /// Remove `key` if present.
    pub fn remove(&mut self, key: &Digest) -> Option<V> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.last_used);
        Some(entry.value)
    }

    /// Drop every entry; counters are preserved for lifetime hit-rate reports.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    /// Number of entries currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache stores no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Configured entry bound.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Snapshot of counters and occupancy.
    #[must_use]
    pub fn stats(&self) -> MemoStats {
        MemoStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            insertions: self.insertions,
            len: self.entries.len(),
            capacity: self.capacity,
        }
    }
}

impl<V> std::fmt::Debug for Memo<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Memo")
            .field("capacity", &self.capacity)
            .field("len", &self.entries.len())
            .field("hits", &self.hits)
            .field("misses", &self.misses)
            .field("evictions", &self.evictions)
            .finish()
    }
}
