//! L0: bytes to tokens.
//!
//! The first layer of the pipeline in `docs/01-architecture.md`: an input stack,
//! a catcode table, and TeX's tokenizing state machine.  No expansion, no
//! macros, no eqtb — those are L1.
//!
//! The behaviour is specified in `prelum/spec/lexer.allium`; `allium plan`
//! derives the test matrix from it.

pub mod catcode;
pub mod lexer;
pub mod source;
pub mod span;
pub mod token;

pub use catcode::{Catcode, CatcodeTable};
pub use lexer::{Lexer, State, MEM_MAX};
pub use source::{BytesSource, Source};
pub use span::{SourceId, SourceSpan};
pub use token::{Cs, Interner, NameKind, Spanned, Token};
