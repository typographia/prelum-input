use prelum_input::{Cs, Digest, SourceSpan, Spanned, Token};

#[test]
fn hot_token_types_stay_compact() {
    // PERF-01/PERF-08 layout guard: growth here makes every token list and
    // paragraph node list more expensive across the pipeline.
    assert!(core::mem::size_of::<Cs>() <= 4);
    assert!(core::mem::size_of::<Token>() <= 8);
    assert!(core::mem::size_of::<SourceSpan>() == 12);
    assert!(core::mem::size_of::<Spanned>() <= 24);
    assert!(core::mem::size_of::<Digest>() == 32);
}
