//! Structured cache-key derivation.
//!
//! Incremental results are keyed by an exact, length-delimited encoding of
//! the inputs that affect them: engine/schema version, personality, options,
//! machine reads and content digests.  `KeyBuilder` makes that encoding
//! unambiguous (tag + length + bytes), so two different input tuples can
//! never collide by concatenation.

use crate::digest::{Digest, Sha256};
use crate::personality::Personality;

/// An unambiguous, domain-separated cache-key builder.
pub struct KeyBuilder {
    hasher: Sha256,
}

impl KeyBuilder {
    /// Start a key in `domain` (e.g. `"prelum.layout.paragraph.v1"`).
    #[must_use]
    pub fn new(domain: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(&(domain.len() as u64).to_le_bytes());
        hasher.update(domain.as_bytes());
        Self { hasher }
    }

    /// Add a tagged byte string field.
    pub fn bytes(&mut self, tag: &str, value: &[u8]) -> &mut Self {
        self.hasher.update(&(tag.len() as u64).to_le_bytes());
        self.hasher.update(tag.as_bytes());
        self.hasher.update(&(value.len() as u64).to_le_bytes());
        self.hasher.update(value);
        self
    }

    /// Add a tagged UTF-8 string field.
    pub fn str(&mut self, tag: &str, value: &str) -> &mut Self {
        self.bytes(tag, value.as_bytes())
    }

    /// Add a tagged unsigned integer field.
    pub fn u64(&mut self, tag: &str, value: u64) -> &mut Self {
        self.bytes(tag, &value.to_le_bytes())
    }

    /// Add a tagged signed integer field.
    pub fn i64(&mut self, tag: &str, value: i64) -> &mut Self {
        self.bytes(tag, &value.to_le_bytes())
    }

    /// Add a tagged boolean field.
    pub fn bool(&mut self, tag: &str, value: bool) -> &mut Self {
        self.bytes(tag, &[u8::from(value)])
    }

    /// Add a tagged engine personality field.
    pub fn personality(&mut self, tag: &str, value: Personality) -> &mut Self {
        self.bytes(tag, &[value.as_u8()])
    }

    /// Add a tagged nested digest.
    pub fn digest(&mut self, tag: &str, value: Digest) -> &mut Self {
        self.bytes(tag, value.as_bytes())
    }

    /// Finish and return the content digest.
    #[must_use]
    pub fn finish(self) -> Digest {
        self.hasher.finish()
    }
}
