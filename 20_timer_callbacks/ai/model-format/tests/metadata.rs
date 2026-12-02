// SPDX-License-Identifier: MIT OR Apache-2.0

use model_format::{inspect, Error, Source};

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
    u64v(&mut out, 42);
    u64v(&mut out, count);
    out
}
fn field(out: &mut Vec<u8>, key: &[u8], kind: u32) {
    string(out, key);
    u32v(out, kind);
}

#[test]
fn inspect_metadata_and_leave_tensor_data_unread() {
    let mut input = header(4);
    field(&mut input, b"general.name", 8);
    string(&mut input, b"test model");
    field(&mut input, b"general.architecture", 8);
    string(&mut input, b"qwen2");
    field(&mut input, b"tokenizer.tokens", 9);
    u32v(&mut input, 8);
    u64v(&mut input, 2);
    string(&mut input, b"one");
    string(&mut input, b"two");
    field(&mut input, b"other", 9);
    u32v(&mut input, 9);
    u64v(&mut input, 1);
    u32v(&mut input, 4);
    u64v(&mut input, 2);
    u32v(&mut input, 5);
    u32v(&mut input, 6);
    input.extend(b"tensor data");
    let mut source = Bytes(&input);
    let meta = inspect(&mut source).unwrap();
    assert_eq!(meta.tensor_count, 42);
    assert_eq!(meta.metadata_count, 4);
    assert_eq!(meta.name(), Some("test model"));
    assert_eq!(meta.architecture(), Some("qwen2"));
    assert_eq!(source.0, b"tensor data");
}

#[test]
fn truncation_is_always_an_error() {
    let mut input = header(2);
    field(&mut input, b"general.name", 8);
    string(&mut input, b"test");
    field(&mut input, b"tokens", 9);
    u32v(&mut input, 8);
    u64v(&mut input, 1);
    string(&mut input, b"token");
    for len in 0..input.len() {
        assert_eq!(
            inspect(&mut Bytes(&input[..len])),
            Err(Error::Source("truncated")),
            "prefix {len}"
        );
    }
    assert!(inspect(&mut Bytes(&input)).is_ok());
}

#[test]
fn invalid_headers_values_and_duplicates_fail() {
    let mut input = header(0);
    input[0] = 0;
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::InvalidMagic));
    input[0] = b'G';
    input[4] = 2;
    assert_eq!(
        inspect(&mut Bytes(&input)),
        Err(Error::UnsupportedVersion(2))
    );
    let mut input = header(1);
    field(&mut input, b"boolean", 7);
    input.push(2);
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::InvalidMetadata));
    let mut input = header(1);
    field(&mut input, b"general.name", 4);
    u32v(&mut input, 1);
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::InvalidMetadata));
    let mut input = header(2);
    field(&mut input, b"general.name", 8);
    string(&mut input, b"");
    field(&mut input, b"general.name", 8);
    string(&mut input, b"x");
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::InvalidMetadata));
    let mut input = header(1);
    field(&mut input, b"general.architecture", 8);
    string(&mut input, &[0xff]);
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::InvalidMetadata));
    let mut input = header(1);
    field(&mut input, b"unknown", 99);
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::InvalidMetadata));
}

#[test]
fn excessive_sizes_and_nesting_fail() {
    let input = header(1_000_001);
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::LimitExceeded));
    let mut input = header(1);
    field(&mut input, b"values", 9);
    u32v(&mut input, 0);
    u64v(&mut input, u64::MAX);
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::LimitExceeded));
    let mut input = header(1);
    field(&mut input, b"values", 9);
    for _ in 0..4 {
        u32v(&mut input, 9);
        u64v(&mut input, 1);
    }
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::LimitExceeded));
    let mut input = header(1);
    field(&mut input, b"general.name", 8);
    u64v(&mut input, 257);
    assert_eq!(inspect(&mut Bytes(&input)), Err(Error::LimitExceeded));
}
