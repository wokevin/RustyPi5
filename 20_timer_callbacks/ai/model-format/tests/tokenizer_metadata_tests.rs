// SPDX-License-Identifier: MIT OR Apache-2.0

use model_format::{inspect_tokenizer, Error, Source, TokenizerEntry};

struct Bytes<'a>(&'a [u8]);
impl Source for Bytes<'_> {
    type Error = &'static str;
    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        if self.0.len() < out.len() {
            return Err("truncated");
        }
        out.copy_from_slice(&self.0[..out.len()]);
        self.0 = &self.0[out.len()..];
        Ok(())
    }
}
fn u32v(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}
fn u64v(out: &mut Vec<u8>, value: u64) {
    out.extend(value.to_le_bytes());
}
fn string(out: &mut Vec<u8>, value: &[u8]) {
    u64v(out, value.len() as u64);
    out.extend(value);
}
fn header(count: u64) -> Vec<u8> {
    let mut out = b"GGUF".to_vec();
    u32v(&mut out, 3);
    u64v(&mut out, 0);
    u64v(&mut out, count);
    out
}
fn array(out: &mut Vec<u8>, key: &[u8], kind: u32, count: u64) {
    string(out, key);
    u32v(out, 9);
    u32v(out, kind);
    u64v(out, count);
}
fn fixture() -> Vec<u8> {
    let mut out = header(3);
    array(&mut out, b"tokenizer.ggml.scores", 6, 2);
    u32v(&mut out, (-1.5f32).to_bits());
    u32v(&mut out, 2.0f32.to_bits());
    array(&mut out, b"tokenizer.ggml.tokens", 8, 2);
    string(&mut out, b"hello");
    string(&mut out, "世界".as_bytes());
    array(&mut out, b"tokenizer.ggml.token_type", 5, 2);
    u32v(&mut out, 1);
    u32v(&mut out, 3);
    out
}
#[test]
fn streams_order_independent_arrays_and_leaves_directory_unread() {
    let mut data = fixture();
    data.extend(b"tail");
    let mut source = Bytes(&data);
    let mut seen = Vec::new();
    inspect_tokenizer(&mut source, |entry| match entry {
        TokenizerEntry::Token(id, text) => seen.push(format!("token {id} {text}")),
        TokenizerEntry::Score(id, score) => seen.push(format!("score {id} {score}")),
        TokenizerEntry::TokenType(id, kind) => seen.push(format!("type {id} {kind}")),
    })
    .unwrap();
    assert_eq!(
        seen,
        [
            "score 0 -1.5",
            "score 1 2",
            "token 0 hello",
            "token 1 世界",
            "type 0 1",
            "type 1 3"
        ]
    );
    assert_eq!(source.0, b"tail");
}
#[test]
fn rejects_truncation_missing_duplicates_wrong_types_and_counts() {
    let data = fixture();
    for len in 0..data.len() {
        assert!(
            inspect_tokenizer(&mut Bytes(&data[..len]), |_| {}).is_err(),
            "prefix {len}"
        );
    }
    let mut missing = header(1);
    array(&mut missing, b"tokenizer.ggml.tokens", 8, 1);
    string(&mut missing, b"x");
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&missing), |_| {}),
        Err(Error::InvalidMetadata)
    );
    let mut duplicate = header(2);
    for _ in 0..2 {
        array(&mut duplicate, b"tokenizer.ggml.tokens", 8, 1);
        string(&mut duplicate, b"x");
    }
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&duplicate), |_| {}),
        Err(Error::InvalidMetadata)
    );
    let mut wrong = header(1);
    array(&mut wrong, b"tokenizer.ggml.tokens", 6, 1);
    u32v(&mut wrong, 0);
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&wrong), |_| {}),
        Err(Error::InvalidMetadata)
    );
    let mut unequal = header(3);
    array(&mut unequal, b"tokenizer.ggml.tokens", 8, 1);
    string(&mut unequal, b"x");
    array(&mut unequal, b"tokenizer.ggml.scores", 6, 2);
    u32v(&mut unequal, 0);
    u32v(&mut unequal, 0);
    array(&mut unequal, b"tokenizer.ggml.token_type", 5, 1);
    u32v(&mut unequal, 1);
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&unequal), |_| {}),
        Err(Error::InvalidMetadata)
    );
}
#[test]
fn rejects_invalid_text_empty_arrays_and_limits() {
    let mut invalid = header(1);
    array(&mut invalid, b"tokenizer.ggml.tokens", 8, 1);
    string(&mut invalid, &[0xff]);
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&invalid), |_| {}),
        Err(Error::InvalidMetadata)
    );
    let mut empty = header(1);
    array(&mut empty, b"tokenizer.ggml.tokens", 8, 0);
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&empty), |_| {}),
        Err(Error::InvalidMetadata)
    );
    let mut long = header(1);
    array(&mut long, b"tokenizer.ggml.tokens", 8, 1);
    string(&mut long, &[b'x'; 1025]);
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&long), |_| {}),
        Err(Error::LimitExceeded)
    );
    let mut many = header(1);
    array(&mut many, b"tokenizer.ggml.tokens", 8, u64::MAX);
    assert_eq!(
        inspect_tokenizer(&mut Bytes(&many), |_| {}),
        Err(Error::LimitExceeded)
    );
}
