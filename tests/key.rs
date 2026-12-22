use prelum_input::{Digest, KeyBuilder, Personality};

#[test]
fn same_fields_produce_the_same_key() {
    let mut a = KeyBuilder::new("prelum.paragraph.v1");
    a.str("personality", "pdftex").u64("schema", 4).bool("hyphen", true);
    let mut b = KeyBuilder::new("prelum.paragraph.v1");
    b.str("personality", "pdftex").u64("schema", 4).bool("hyphen", true);
    assert_eq!(a.finish(), b.finish());
}

#[test]
fn domains_fields_and_boundaries_are_separated() {
    let mut a = KeyBuilder::new("domain-a");
    a.str("x", "ab").str("y", "c");
    let mut b = KeyBuilder::new("domain-b");
    b.str("x", "ab").str("y", "c");
    assert_ne!(a.finish(), b.finish());

    let mut c = KeyBuilder::new("domain-a");
    c.str("x", "a").str("y", "bc");
    let mut d = KeyBuilder::new("domain-a");
    d.str("x", "ab").str("y", "c");
    assert_ne!(c.finish(), d.finish());

    let mut e = KeyBuilder::new("domain-a");
    e.bytes("blob", b"abc");
    let mut f = KeyBuilder::new("domain-a");
    f.bytes("blob", b"abd");
    assert_ne!(e.finish(), f.finish());
}

#[test]
fn digest_and_integer_fields_round_trip() {
    let digest = Digest::of(b"inputs");
    let mut a = KeyBuilder::new("k");
    a.digest("input", digest).i64("offset", -7);
    let mut b = KeyBuilder::new("k");
    b.digest("input", digest).i64("offset", -7);
    let b_key = b.finish();
    assert_eq!(a.finish(), b_key);
    let mut c = KeyBuilder::new("k");
    c.digest("input", digest).i64("offset", -6);
    assert_ne!(b_key, c.finish());
}


#[test]
fn personality_is_part_of_the_key() {
    let mut a = KeyBuilder::new("k");
    a.personality("engine", Personality::PdfTeX);
    let mut b = KeyBuilder::new("k");
    b.personality("engine", Personality::XeTeX);
    let mut c = KeyBuilder::new("k");
    c.personality("engine", Personality::LuaTeX);
    let keys = [a.finish(), b.finish(), c.finish()];
    assert_ne!(keys[0], keys[1]);
    assert_ne!(keys[0], keys[2]);
    assert_ne!(keys[1], keys[2]);
}
