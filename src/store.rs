//! A content-addressed store interface and a bounded in-memory host.
//!
//! Persistent incremental builds (INC-08) store pure layout results and
//! generated assets by their content digest.  The engine only names the
//! interface; a native or wasm host may supply the durable implementation.
//! `MemoryStore` is the deterministic in-process reference used by tests and
//! bounded hosts: no clock, filesystem or globals.

use std::collections::BTreeMap;

use crate::digest::Digest;

/// A host-provided content-addressed byte store.
pub trait ContentStore {
    /// Return the bytes stored under `key`, if any.
    fn get(&self, key: Digest) -> Option<Vec<u8>>;

    /// Store `bytes` and return its digest, replacing an existing entry with
    /// the same content.  The write is conceptually atomic: a caller either
    /// sees the old entry or the complete new one.
    fn put(&mut self, bytes: &[u8]) -> Digest;

    /// Return bytes only when their digest still matches `key`.
    ///
    /// A corrupt or truncated entry is treated as a cache miss so the caller
    /// can recompute it cold.
    fn get_verified(&self, key: Digest) -> Option<Vec<u8>> {
        let bytes = self.get(key)?;
        (Digest::of(&bytes) == key).then_some(bytes)
    }
}

/// A host-supplied key/value backend for [`HostStore`].
///
/// Keys are lower-case hexadecimal SHA-256 digests (64 ASCII characters) and
/// values are the stored payload bytes.  A native host can wrap a directory,
/// a wasm host can wrap `localStorage`/IndexedDB or a WASI path, and tests
/// use [`MemoryHost`].  The adapter owns atomicity and durability; the store
/// verifies digests and never touches `std::fs` itself.
pub trait HostStorage {
    /// Read the value currently stored under `key`.
    fn load(&self, key: &str) -> Option<Vec<u8>>;

    /// Write `bytes` under `key`; `false` means the host could not persist it.
    fn store(&mut self, key: &str, bytes: &[u8]) -> bool;

    /// Remove `key`; `false` when it was missing or could not be removed.
    fn remove(&mut self, key: &str) -> bool;

    /// All keys currently known to the host (used only for deterministic
    /// capacity pruning; non-digest keys are ignored by the store).
    fn keys(&self) -> Vec<String>;
}

/// A deterministic in-memory [`HostStorage`] backend.
#[derive(Clone, Debug, Default)]
pub struct MemoryHost {
    entries: BTreeMap<String, Vec<u8>>,
}

impl MemoryHost {
    /// An empty host backend.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of entries held by the backend.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the backend holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl HostStorage for MemoryHost {
    fn load(&self, key: &str) -> Option<Vec<u8>> {
        self.entries.get(key).cloned()
    }

    fn store(&mut self, key: &str, bytes: &[u8]) -> bool {
        self.entries.insert(key.to_string(), bytes.to_vec());
        true
    }

    fn remove(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    fn keys(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
}

/// A content-addressed store adapter over a host-provided [`HostStorage`].
///
/// The adapter needs no filesystem and compiles for `wasm32-unknown-unknown`.
/// Corrupt, truncated or mismatched entries are cache misses; invalid entries
/// are replaced by a later [`ContentStore::put`].  Capacity is a deterministic
/// count bound over digest-named keys: writes prune lexicographically smallest
/// key names first, and a zero bound disables writes.
#[derive(Clone, Debug)]
pub struct HostStore<H> {
    host: H,
    capacity: usize,
}

impl<H: HostStorage> HostStore<H> {
    /// Wrap `host` with a deterministic entry bound (`0` disables writes).
    #[must_use]
    pub fn new(host: H, capacity: usize) -> Self {
        Self { host, capacity }
    }

    /// The wrapped host backend.
    #[must_use]
    pub fn host(&self) -> &H {
        &self.host
    }

    /// The wrapped host backend mutably.
    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// Consume the adapter and return the host backend.
    #[must_use]
    pub fn into_host(self) -> H {
        self.host
    }

    /// Configured entry bound.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of digest-named entries the host currently reports.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entry_keys().len()
    }

    /// Whether the host holds no digest-named entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Remove digest-named entries beyond `max_entries`, smallest key first.
    ///
    /// Returns the number of entries removed.  Non-digest host keys are left
    /// untouched and the configured bound is unchanged.
    pub fn prune(&mut self, max_entries: usize) -> usize {
        self.prune_to(max_entries)
    }

    fn entry_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .host
            .keys()
            .into_iter()
            .filter(|key| is_digest_key(key))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    fn prune_to(&mut self, max_entries: usize) -> usize {
        let keys = self.entry_keys();
        if keys.len() <= max_entries {
            return 0;
        }
        let remove_count = keys.len() - max_entries;
        let mut removed = 0;
        for key in &keys[..remove_count] {
            if self.host.remove(key) {
                removed += 1;
            }
        }
        removed
    }

    fn verified_load(&self, key: Digest) -> Option<Vec<u8>> {
        let name = key.to_hex();
        let bytes = self.host.load(&name)?;
        (Digest::of(&bytes) == key).then_some(bytes)
    }
}

impl<H: HostStorage> ContentStore for HostStore<H> {
    fn get(&self, key: Digest) -> Option<Vec<u8>> {
        self.verified_load(key)
    }

    fn put(&mut self, bytes: &[u8]) -> Digest {
        let key = Digest::of(bytes);
        if self.capacity == 0 {
            return key;
        }
        let name = key.to_hex();
        if self.verified_load(key).as_deref() == Some(bytes) {
            return key;
        }
        if self.host.store(&name, bytes) {
            let _ = self.prune_to(self.capacity);
        }
        key
    }

    fn get_verified(&self, key: Digest) -> Option<Vec<u8>> {
        self.verified_load(key)
    }
}

fn is_digest_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// A bounded deterministic in-memory content store.
///
/// When full, the lexicographically smallest digest is evicted; this is not
/// a hit-rate policy, just a stable bound suitable for tests and small hosts.
#[derive(Clone, Debug)]
pub struct MemoryStore {
    capacity: usize,
    entries: BTreeMap<Digest, Vec<u8>>,
}

impl MemoryStore {
    /// A store holding at most `capacity` entries; zero stores nothing.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: BTreeMap::new(),
        }
    }

    /// Number of stored entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store is empty (or has zero capacity).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Configured entry bound.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Remove all entries.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl ContentStore for MemoryStore {
    fn get(&self, key: Digest) -> Option<Vec<u8>> {
        self.entries.get(&key).cloned()
    }

    fn put(&mut self, bytes: &[u8]) -> Digest {
        let key = Digest::of(bytes);
        if self.capacity == 0 {
            return key;
        }
        if self.entries.contains_key(&key) {
            return key;
        }
        while self.entries.len() >= self.capacity {
            let victim = self.entries.keys().next().copied();
            let Some(victim) = victim else {
                break;
            };
            self.entries.remove(&victim);
        }
        self.entries.insert(key, bytes.to_vec());
        key
    }
}
