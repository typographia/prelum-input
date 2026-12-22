//! Document-level written files and bounded fixed-point rounds.
//!
//! LaTeX's `.aux`, `.toc`, `.bbl` and `.idx` files are reports of one pass
//! that the next pass reads back.  This module models those written files as
//! an ordered, content-addressed state and drives a bounded round loop until
//! the state digest stops changing.  It is pure data: no clock, globals or
//! filesystem access, so tools and wasm hosts can use it directly.

use std::collections::BTreeMap;

use crate::digest::{Digest, Sha256};
use crate::memo::{Memo, MemoStats};

/// The bytes written by one document pass, keyed by output name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentState {
    files: BTreeMap<String, Vec<u8>>,
}

impl DocumentState {
    /// An empty state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Store or replace one written file.
    pub fn set(&mut self, name: impl Into<String>, bytes: impl Into<Vec<u8>>) {
        self.files.insert(name.into(), bytes.into());
    }

    /// Remove a written file.
    pub fn remove(&mut self, name: &str) -> Option<Vec<u8>> {
        self.files.remove(name)
    }

    /// The bytes of one written file, if present.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(Vec::as_slice)
    }

    /// Files in deterministic name order.
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> + '_ {
        self.files.iter().map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
    }

    /// Number of written files.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether no file was written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// A content digest over names and bytes, independent of insertion order.
    #[must_use]
    pub fn digest(&self) -> Digest {
        let mut hasher = Sha256::new();
        hasher.update(&(self.files.len() as u64).to_le_bytes());
        for (name, bytes) in &self.files {
            hasher.update(&(name.len() as u64).to_le_bytes());
            hasher.update(name.as_bytes());
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        hasher.finish()
    }
}

/// A digest-keyed memo for one document-state transform.
///
/// The key is the digest of the files the pass will read (for example the
/// `.aux` digest).  Repeating the same input state in a warm process reuses
/// the recorded output state; a zero-capacity memo computes every time, so a
/// disabled cache is identical to a cold run.  The document state itself is
/// the value, so a hit does not need to replay the pass's file writes.
pub struct DocumentMemo {
    memo: Memo<DocumentState>,
}

impl DocumentMemo {
    /// A memo holding at most `capacity` input states; zero disables storage.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            memo: Memo::new(capacity),
        }
    }

    /// Look up `input` and run `make` only on a miss.
    pub fn step(
        &mut self,
        input: Digest,
        make: impl FnOnce() -> DocumentState,
    ) -> DocumentState {
        self.memo.get_or_compute(input, make)
    }

    /// Counters and occupancy for warm/cold reports.
    #[must_use]
    pub fn stats(&self) -> MemoStats {
        self.memo.stats()
    }

    /// Drop cached states while preserving counters.
    pub fn clear(&mut self) {
        self.memo.clear();
    }
}

/// Why a round loop stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundStop {
    /// The next state had the same digest; `passes` rounds actually ran.
    Stable {
        passes: usize,
        digest: Digest,
    },
    /// The pass budget ran out before the digest settled.
    Unsettled {
        passes: usize,
        digest: Digest,
    },
}

impl RoundStop {
    /// The final state digest.
    #[must_use]
    pub fn digest(self) -> Digest {
        match self {
            Self::Stable { digest, .. } | Self::Unsettled { digest, .. } => digest,
        }
    }

    /// Whether the loop reached a fixed point.
    #[must_use]
    pub fn is_stable(self) -> bool {
        matches!(self, Self::Stable { .. })
    }
}

/// Run `step` from `initial` until the document digest stops changing.
///
/// At least one pass runs when `max_passes > 0`; a state that is already
/// stable still costs one round, matching a TeX pass that reads its own
/// previous files.  `max_passes == 0` returns `Unsettled` immediately.
pub fn run_to_fixed_point(
    initial: DocumentState,
    max_passes: usize,
    mut step: impl FnMut(&DocumentState) -> DocumentState,
) -> (DocumentState, RoundStop) {
    let mut current = initial;
    let mut current_digest = current.digest();
    for passes in 1..=max_passes {
        let next = step(&current);
        let digest = next.digest();
        if digest == current_digest {
            return (next, RoundStop::Stable { passes, digest });
        }
        current = next;
        current_digest = digest;
    }
    (current, RoundStop::Unsettled {
        passes: max_passes,
        digest: current_digest,
    })
}

/// Like [`run_to_fixed_point`], reusing each pass result from `memo` by input
/// digest.
///
/// A warm memo still reports the same number of rounds as a cold run (the
/// fixed-point loop logic is unchanged) but avoids replaying `step` for an
/// unchanged input state, which is the pass-cost part of the INC-06 gate.
pub fn run_to_fixed_point_memo(
    initial: DocumentState,
    max_passes: usize,
    memo: &mut DocumentMemo,
    mut step: impl FnMut(&DocumentState) -> DocumentState,
) -> (DocumentState, RoundStop) {
    let mut current = initial;
    let mut current_digest = current.digest();
    for passes in 1..=max_passes {
        let input_digest = current_digest;
        let next = memo.step(input_digest, || step(&current));
        let digest = next.digest();
        if digest == input_digest {
            return (next, RoundStop::Stable { passes, digest });
        }
        current = next;
        current_digest = digest;
    }
    (current, RoundStop::Unsettled {
        passes: max_passes,
        digest: current_digest,
    })
}
