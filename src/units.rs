//! Stable source units, opaque positions, and edit splicing.
//!
//! A [`SourceUnits`] document is a sequence of contiguous source units.  Each
//! unit has a stable [`UnitId`] that survives edits to other parts of the
//! document, and each unit stores its bytes together with two digests: a raw
//! content digest and a comment-insensitive token digest (see
//! [`crate::digest`]).
//!
//! The initial unit split is line-oriented: a unit is one input line including
//! its terminator (`\n`, `\r\n` or `\r`), except that a final unterminated line
//! is its own unit.  An edit inside a line replaces only that line (or splits
//! it into several units when the replacement contains line breaks, or merges
//! it with the next line when a terminator is removed).  Units outside the
//! affected line range keep their [`UnitId`]s.  Canonical line splitting is
//! maintained after every edit, so units always partition the document exactly
//! and only the final unit can lack a line terminator.
//!
//! [`Pos`] and [`Span`] are opaque positions: a unit id plus a byte offset
//! within that unit.  No line numbers or absolute document offsets are stored
//! in positions or units, so an edit to an earlier unit does not invalidate
//! positions in later units.
//!
//! The splice is reversible: [`Splice`] records the removed units (with their
//! original ids and bytes) and the slice index, and [`SourceUnits::undo`]
//! restores the exact previous document when the document has not diverged.
//! New ids are never reused after an edit or undo, which keeps stale ids from
//! accidentally resolving to different content.

use std::fmt;
use std::ops::Range;

use crate::digest::{content_digest, visible_bytes_into, Digest, Sha256};

/// Stable identity of a source unit.
///
/// Ids are allocated monotonically by the owning [`SourceUnits`] document and
/// are deterministic for a given edit history; no clock, environment or global
/// counter is involved.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UnitId(u64);

impl UnitId {
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for UnitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "UnitId({})", self.0)
    }
}

/// An opaque source position: a unit id and a byte offset within that unit.
///
/// There is deliberately no line number or absolute document offset here.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Pos {
    unit: UnitId,
    offset: usize,
}

impl Pos {
    #[must_use]
    pub const fn new(unit: UnitId, offset: usize) -> Self {
        Self { unit, offset }
    }

    #[must_use]
    pub const fn unit(self) -> UnitId {
        self.unit
    }

    #[must_use]
    pub const fn offset(self) -> usize {
        self.offset
    }
}

/// A half-open source span between two opaque positions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Span {
    start: Pos,
    end: Pos,
}

impl Span {
    #[must_use]
    pub const fn new(start: Pos, end: Pos) -> Self {
        Self { start, end }
    }

    #[must_use]
    pub const fn start(self) -> Pos {
        self.start
    }

    #[must_use]
    pub const fn end(self) -> Pos {
        self.end
    }

    /// Whether both ends denote the same position.  `false` for a reversed or
    /// cross-unit span, so this is an identity check, not a length check.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// A contiguous source unit with its cached digests.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unit {
    id: UnitId,
    bytes: Box<[u8]>,
    digest: Digest,
    token_digest: Digest,
}

impl Unit {
    fn new(id: UnitId, bytes: &[u8]) -> Self {
        let bytes: Box<[u8]> = bytes.into();
        let digest = content_digest(&bytes);
        let mut visible = Vec::with_capacity(bytes.len());
        visible_bytes_into(&bytes, &mut visible);
        let token_digest = content_digest(&visible);
        Self {
            id,
            bytes,
            digest,
            token_digest,
        }
    }

    #[must_use]
    pub const fn id(&self) -> UnitId {
        self.id
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Raw content hash of this unit's bytes.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.digest
    }

    /// Comment-insensitive token hash of this unit's bytes.
    ///
    /// Because units are line-terminated, a comment cannot span two units, so
    /// this per-unit digest agrees with hashing the visible bytes of the whole
    /// document unit by unit.
    #[must_use]
    pub const fn token_digest(&self) -> Digest {
        self.token_digest
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// Why a splice, position lookup, or undo was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// `start > end`.
    InvalidRange { start: usize, end: usize },
    /// The range extends past the end of the document.
    RangeOutOfBounds { start: usize, end: usize, len: usize },
    /// The position names a unit that is not in the document.
    UnknownUnit(UnitId),
    /// The position's offset lies past the end of its unit.
    OffsetOutOfBounds { unit: UnitId, offset: usize, len: usize },
    /// Undo was requested after the document changed, or the splice does not
    /// describe the current unit sequence.
    UndoMismatch,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange { start, end } => {
                write!(f, "invalid edit range {start}..{end}")
            }
            Self::RangeOutOfBounds { start, end, len } => {
                write!(f, "edit range {start}..{end} is out of bounds for {len} bytes")
            }
            Self::UnknownUnit(id) => write!(f, "unknown source unit {id:?}"),
            Self::OffsetOutOfBounds { unit, offset, len } => {
                write!(
                    f,
                    "offset {offset} is out of bounds for unit {unit:?} of length {len}"
                )
            }
            Self::UndoMismatch => f.write_str("splice no longer matches the document"),
        }
    }
}

impl std::error::Error for EditError {}

/// The result of a splice: which unit ids were removed and created, the
/// document digests before and after, and the private payload needed for undo.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Splice {
    /// Removed unit ids, in document order.
    pub removed_ids: Vec<UnitId>,
    /// Newly created unit ids, in document order.
    pub inserted_ids: Vec<UnitId>,
    /// Raw document digest before the edit.
    pub digest_before: Digest,
    /// Raw document digest after the edit.
    pub digest_after: Digest,
    /// Comment-insensitive document digest before the edit.
    pub token_digest_before: Digest,
    /// Comment-insensitive document digest after the edit.
    pub token_digest_after: Digest,
    index: usize,
    removed_units: Vec<Unit>,
}

impl Splice {
    /// Whether the edit left the comment-insensitive token digest unchanged.
    ///
    /// This is the fast path for a comment-only edit: callers can skip token
    /// re-analysis even though the unit ids and raw digest changed.
    #[must_use]
    pub fn token_unchanged(&self) -> bool {
        self.token_digest_before == self.token_digest_after
    }

    /// Whether the edit changed nothing at all (for example an edit range and
    /// replacement that differ only in their common prefix/suffix).
    #[must_use]
    pub fn is_noop(&self) -> bool {
        self.removed_ids.is_empty() && self.inserted_ids.is_empty()
    }

    /// Undo this splice on `doc`.
    ///
    /// Succeeds only if `doc` is still in the post-edit state this splice
    /// produced and still contains the inserted units at the recorded index.
    /// The removed units return with their original ids and bytes; ids already
    /// allocated for the inserted units are not reused later.
    pub fn undo(&self, doc: &mut SourceUnits) -> Result<(), EditError> {
        doc.undo(self)
    }
}

/// A source document represented as a sequence of stable units.
#[derive(Clone, Debug)]
pub struct SourceUnits {
    units: Vec<Unit>,
    next_id: u64,
    byte_len: usize,
    digest: Digest,
    token_digest: Digest,
}

impl SourceUnits {
    /// Create a document from `bytes`, splitting it into line units.
    #[must_use]
    pub fn new(bytes: impl AsRef<[u8]>) -> Self {
        let bytes = bytes.as_ref();
        let mut doc = Self {
            units: Vec::new(),
            next_id: 0,
            byte_len: 0,
            digest: Digest::ZERO,
            token_digest: Digest::ZERO,
        };
        for (start, end) in line_ranges(bytes) {
            let id = doc.alloc_id();
            doc.units.push(Unit::new(id, &bytes[start..end]));
        }
        doc.rebuild_summary();
        doc
    }

    /// An empty document.
    #[must_use]
    pub fn empty() -> Self {
        let digest = content_digest(b"");
        Self {
            units: Vec::new(),
            next_id: 0,
            byte_len: 0,
            digest,
            token_digest: digest,
        }
    }

    /// Alias of [`SourceUnits::new`] for byte-oriented callers.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self::new(bytes)
    }

    /// Units in document order.
    #[must_use]
    pub fn units(&self) -> &[Unit] {
        &self.units
    }

    /// Number of units.
    #[must_use]
    pub fn len(&self) -> usize {
        self.units.len()
    }

    /// Whether the document has no units (and therefore no bytes).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// Look up a unit by its stable id.
    #[must_use]
    pub fn unit(&self, id: UnitId) -> Option<&Unit> {
        self.units.iter().find(|unit| unit.id() == id)
    }

    /// Total bytes in the document.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.byte_len
    }

    /// The document's bytes, concatenated in unit order.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.byte_len);
        for unit in &self.units {
            out.extend_from_slice(unit.bytes());
        }
        out
    }

    /// Raw content hash of the whole document.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.digest
    }

    /// Comment-insensitive token hash of the whole document.
    #[must_use]
    pub const fn token_digest(&self) -> Digest {
        self.token_digest
    }

    /// Convert a document byte offset into an opaque position.
    ///
    /// An offset at a unit boundary maps to offset `0` of the following unit;
    /// the end of the document maps to the end of the last unit.  Returns
    /// `None` for an out-of-bounds offset or for an empty document (which has
    /// no unit to anchor a position to); use byte ranges for edits on an empty
    /// document.
    #[must_use]
    pub fn pos(&self, byte_offset: usize) -> Option<Pos> {
        if self.units.is_empty() || byte_offset > self.byte_len {
            return None;
        }
        let mut base = 0usize;
        for (index, unit) in self.units.iter().enumerate() {
            let end = base + unit.len();
            if byte_offset < end || (byte_offset == end && index + 1 == self.units.len()) {
                return Some(Pos::new(unit.id(), byte_offset - base));
            }
            base = end;
        }
        None
    }

    /// Convert an opaque position back to a document byte offset.
    #[must_use]
    pub fn offset(&self, pos: Pos) -> Option<usize> {
        self.resolve_pos(pos).ok()
    }

    /// Convert a byte range into an opaque span.
    #[must_use]
    pub fn span(&self, range: Range<usize>) -> Option<Span> {
        if range.start > range.end || range.end > self.byte_len {
            return None;
        }
        let start = self.pos(range.start)?;
        let end = self.pos(range.end)?;
        Some(Span::new(start, end))
    }

    /// Apply an edit replacing the byte range `start..end` with `replacement`.
    ///
    /// Common prefix and suffix bytes of the removed range and `replacement`
    /// are trimmed first, so a replacement that only changes part of a larger
    /// range does not touch unaffected neighboring units.  Only the affected
    /// line units are replaced; all other units keep their ids.  A no-op edit
    /// (including an edit whose replacement equals the removed bytes) returns
    /// a [`Splice`] with empty `removed_ids`/`inserted_ids` and leaves every
    /// unit id unchanged.
    pub fn apply_edit(
        &mut self,
        start: usize,
        end: usize,
        replacement: &[u8],
    ) -> Result<Splice, EditError> {
        if start > end {
            return Err(EditError::InvalidRange { start, end });
        }
        if end > self.byte_len {
            return Err(EditError::RangeOutOfBounds {
                start,
                end,
                len: self.byte_len,
            });
        }

        let digest_before = self.digest;
        let token_digest_before = self.token_digest;

        // Trim unchanged common prefix/suffix between the removed bytes and
        // the replacement so an edit that includes surrounding context does
        // not invalidate units that are actually unchanged.
        let removed = self.bytes_in_range(start, end);
        let mut prefix = 0usize;
        while prefix < removed.len()
            && prefix < replacement.len()
            && removed[prefix] == replacement[prefix]
        {
            prefix += 1;
        }
        let mut suffix = 0usize;
        while suffix < removed.len() - prefix
            && suffix < replacement.len() - prefix
            && removed[removed.len() - 1 - suffix] == replacement[replacement.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let start = start + prefix;
        let end = end - suffix;
        let inserted = &replacement[prefix..replacement.len() - suffix];

        let offsets = self.unit_offsets();

        // A no-op after trimming must not split or re-id the unit around the
        // effective empty range.
        if start == end && inserted.is_empty() {
            let index = offsets
                .iter()
                .position(|&offset| offset >= start)
                .unwrap_or(self.units.len());
            return Ok(Splice {
                removed_ids: Vec::new(),
                inserted_ids: Vec::new(),
                digest_before,
                digest_after: digest_before,
                token_digest_before,
                token_digest_after: token_digest_before,
                index,
                removed_units: Vec::new(),
            });
        }

        let (mut first, mut last_excl, mut region) =
            self.build_replacement_region(&offsets, start, end, inserted);

        // A CRLF terminator must stay in one unit.  If the new region starts
        // with LF while the preceding untouched unit ends with CR, those two
        // bytes are one terminator, so the preceding unit joins the splice.
        if region.first() == Some(&b'\n')
            && first > 0
            && self.units[first - 1].bytes().last() == Some(&b'\r')
        {
            let previous = &self.units[first - 1];
            let mut merged = Vec::with_capacity(previous.len() + region.len());
            merged.extend_from_slice(previous.bytes());
            merged.extend_from_slice(&region);
            region = merged;
            first -= 1;
        }
        if region.last() == Some(&b'\r')
            && last_excl < self.units.len()
            && self.units[last_excl].bytes().first() == Some(&b'\n')
        {
            region.extend_from_slice(self.units[last_excl].bytes());
            last_excl += 1;
        }

        let mut new_units = Vec::new();
        for (line_start, line_end) in line_ranges(&region) {
            let id = self.alloc_id();
            new_units.push(Unit::new(id, &region[line_start..line_end]));
        }

        let removed_units: Vec<Unit> = self.units[first..last_excl].to_vec();
        let removed_ids = removed_units.iter().map(Unit::id).collect();
        let inserted_ids = new_units.iter().map(Unit::id).collect();

        self.units.splice(first..last_excl, new_units);
        self.rebuild_summary();

        Ok(Splice {
            removed_ids,
            inserted_ids,
            digest_before,
            digest_after: self.digest,
            token_digest_before,
            token_digest_after: self.token_digest,
            index: first,
            removed_units,
        })
    }

    /// Alias for [`SourceUnits::apply_edit`].
    pub fn splice(
        &mut self,
        start: usize,
        end: usize,
        replacement: &[u8],
    ) -> Result<Splice, EditError> {
        self.apply_edit(start, end, replacement)
    }

    /// Apply an edit whose range is given by opaque positions.
    ///
    /// Both positions must belong to units currently in the document, with
    /// `start <= end` in document order.
    pub fn apply_edit_at(
        &mut self,
        start: Pos,
        end: Pos,
        replacement: &[u8],
    ) -> Result<Splice, EditError> {
        let start_offset = self.resolve_pos(start)?;
        let end_offset = self.resolve_pos(end)?;
        if start_offset > end_offset {
            return Err(EditError::InvalidRange {
                start: start_offset,
                end: end_offset,
            });
        }
        self.apply_edit(start_offset, end_offset, replacement)
    }

    /// Undo a splice produced by this document.
    ///
    /// This fails with [`EditError::UndoMismatch`] if the document's digest
    /// differs from the splice's `digest_after` or if the inserted unit ids
    /// are no longer present at the recorded position, so an undo can never
    /// silently corrupt a document that has moved on.
    pub fn undo(&mut self, splice: &Splice) -> Result<(), EditError> {
        if self.digest != splice.digest_after {
            return Err(EditError::UndoMismatch);
        }
        let index = splice.index;
        let inserted_len = splice.inserted_ids.len();
        let end = index
            .checked_add(inserted_len)
            .ok_or(EditError::UndoMismatch)?;
        if end > self.units.len() {
            return Err(EditError::UndoMismatch);
        }
        let matches = self.units[index..end]
            .iter()
            .zip(splice.inserted_ids.iter())
            .all(|(unit, id)| unit.id() == *id);
        if !matches {
            return Err(EditError::UndoMismatch);
        }
        self.units
            .splice(index..end, splice.removed_units.iter().cloned());
        self.rebuild_summary();
        Ok(())
    }

    fn alloc_id(&mut self) -> UnitId {
        let id = UnitId(self.next_id);
        self.next_id += 1;
        id
    }

    fn resolve_pos(&self, pos: Pos) -> Result<usize, EditError> {
        let mut base = 0usize;
        for unit in &self.units {
            if unit.id() == pos.unit() {
                if pos.offset() > unit.len() {
                    return Err(EditError::OffsetOutOfBounds {
                        unit: pos.unit(),
                        offset: pos.offset(),
                        len: unit.len(),
                    });
                }
                return Ok(base + pos.offset());
            }
            base += unit.len();
        }
        Err(EditError::UnknownUnit(pos.unit()))
    }

    fn unit_offsets(&self) -> Vec<usize> {
        let mut offsets = Vec::with_capacity(self.units.len() + 1);
        let mut base = 0usize;
        offsets.push(0);
        for unit in &self.units {
            base += unit.len();
            offsets.push(base);
        }
        offsets
    }

    fn bytes_in_range(&self, start: usize, end: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(end - start);
        if start == end {
            return out;
        }
        let mut base = 0usize;
        for unit in &self.units {
            let unit_start = base;
            let unit_end = base + unit.len();
            if unit_end > start && unit_start < end {
                let from = start.saturating_sub(unit_start);
                let to = end.min(unit_end) - unit_start;
                out.extend_from_slice(&unit.bytes()[from..to]);
            }
            base = unit_end;
            if base >= end {
                break;
            }
        }
        out
    }

    /// Determine the affected unit range and the bytes that replace it,
    /// including the partial prefix/suffix of boundary units and any following
    /// unit that must merge because the replacement does not end a line.
    fn build_replacement_region(
        &self,
        offsets: &[usize],
        start: usize,
        end: usize,
        inserted: &[u8],
    ) -> (usize, usize, Vec<u8>) {
        if start == end {
            if self.units.is_empty() {
                return (0, 0, inserted.to_vec());
            }
            // Locate the unit containing the insertion point, or the line
            // boundary at which new units are inserted.
            let mut base = 0usize;
            for (index, unit) in self.units.iter().enumerate() {
                let unit_end = base + unit.len();
                if start < unit_end {
                    if start == base {
                        let region = inserted.to_vec();
                        return self.extend_with_next(index, index, region);
                    }
                    let prefix_len = start - base;
                    let mut region = Vec::with_capacity(unit.len() + inserted.len());
                    region.extend_from_slice(&unit.bytes()[..prefix_len]);
                    region.extend_from_slice(inserted);
                    region.extend_from_slice(&unit.bytes()[prefix_len..]);
                    return self.extend_with_next(index, index + 1, region);
                }
                if start == unit_end {
                    if ends_with_line_break(unit.bytes()) {
                        let region = inserted.to_vec();
                        return self.extend_with_next(index + 1, index + 1, region);
                    }
                    // End of a final unterminated line: insertion extends that
                    // line, so the line is rebuilt as one affected unit.
                    let mut region = Vec::with_capacity(unit.len() + inserted.len());
                    region.extend_from_slice(unit.bytes());
                    region.extend_from_slice(inserted);
                    return self.extend_with_next(index, index + 1, region);
                }
                base = unit_end;
            }
            let index = self.units.len();
            return self.extend_with_next(index, index, inserted.to_vec());
        }

        let first = offsets
            .iter()
            .position(|&offset| offset > start)
            .map(|i| i.saturating_sub(1))
            .unwrap_or(self.units.len());
        let last_excl = offsets
            .iter()
            .position(|&offset| offset >= end)
            .unwrap_or(self.units.len());
        debug_assert!(first < last_excl && last_excl <= self.units.len());

        let first_unit = &self.units[first];
        let last_unit = &self.units[last_excl - 1];
        let prefix_len = start - offsets[first];
        let suffix_start = end - offsets[last_excl - 1];

        let mut region =
            Vec::with_capacity(prefix_len + inserted.len() + (last_unit.len() - suffix_start));
        region.extend_from_slice(&first_unit.bytes()[..prefix_len]);
        region.extend_from_slice(inserted);
        region.extend_from_slice(&last_unit.bytes()[suffix_start..]);
        self.extend_with_next(first, last_excl, region)
    }

    /// If a non-empty replacement region does not end at a line break and a
    /// following unit exists, the following unit shares the unterminated line
    /// and must be merged into the affected region.
    fn extend_with_next(
        &self,
        first: usize,
        last_excl: usize,
        mut region: Vec<u8>,
    ) -> (usize, usize, Vec<u8>) {
        if !region.is_empty() && !ends_with_line_break(&region) && last_excl < self.units.len() {
            region.extend_from_slice(self.units[last_excl].bytes());
            return (first, last_excl + 1, region);
        }
        (first, last_excl, region)
    }

    fn rebuild_summary(&mut self) {
        let mut raw = Sha256::new();
        let mut token = Sha256::new();
        let mut visible = Vec::new();
        let mut len = 0usize;
        for unit in &self.units {
            raw.update(unit.bytes());
            visible.clear();
            visible_bytes_into(unit.bytes(), &mut visible);
            token.update(&visible);
            len += unit.len();
        }
        self.byte_len = len;
        self.digest = raw.finish();
        self.token_digest = token.finish();
    }
}

fn ends_with_line_break(bytes: &[u8]) -> bool {
    matches!(bytes.last(), Some(b'\n' | b'\r'))
}

/// Half-open byte ranges of lines, each range including its terminator.
pub(crate) fn line_ranges(bytes: &[u8]) -> Vec<(usize, usize)> {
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
