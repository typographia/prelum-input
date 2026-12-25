//! L0: bytes to tokens.
//!
//! The first layer of the pipeline in `docs/01-architecture.md`: an input stack,
//! a catcode table, and TeX's tokenizing state machine.  No expansion, no
//! macros, no eqtb — those are L1.
//!
//! The behaviour is specified in `prelum/spec/lexer.allium`; `allium plan`
//! derives the test matrix from it.

pub mod catcode;
pub mod digest;
pub mod document;
pub mod key;
pub mod lexer;
pub mod memo;
pub mod paragraph;
pub mod personality;
pub mod source;
pub mod span;
pub mod store;
pub mod token;
pub mod units;

pub use catcode::{Catcode, CatcodeTable};
pub use digest::{content_digest, token_digest, visible_bytes, Digest, Sha256};
pub use document::{run_to_fixed_point, run_to_fixed_point_memo, DocumentMemo, DocumentState, RoundStop};
pub use key::KeyBuilder;
pub use lexer::{ContextFrame, Lexer, LexerNotice, State, MEM_MAX};
pub use memo::{Memo, MemoStats};
pub use paragraph::{
    content_defined_chunks, content_defined_chunks_default, paragraph_cuts, split_paragraphs,
    Chunk, ChunkConfig, ParagraphRegion,
};
pub use personality::Personality;
pub use source::{
    BytesSource, FileEvent, Source, SYNTHETIC_EOF_LINE, SYNTHETIC_EOF_NAME,
};
pub use span::{SourceId, SourceSpan};
pub use store::{ContentStore, HostStorage, HostStore, MemoryHost, MemoryStore};
pub use token::{name_code, push_char_code, Cs, Interner, NameKind, Spanned, Token};
pub use units::{EditError, Pos, SourceUnits, Span, Splice, Unit, UnitId};
