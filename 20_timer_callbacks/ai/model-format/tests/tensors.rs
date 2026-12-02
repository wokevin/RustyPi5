// SPDX-License-Identifier: MIT OR Apache-2.0

use model_format::{inspect, inspect_tensors, Error, Source};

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
fn header(count: u64, align: Option<u32>) -> Vec<u8> {
    let mut out = b"GGUF".to_vec();
    u32v(&mut out, 3);
    u64v(&mut out, count);
    u64v(&mut out, if align.is_some() { 1 } else { 0 });
    if let Some(alignment) = align {
        string(&mut out, b"general.alignment");
        u32v(&mut out, 4);
        u32v(&mut out, alignment);
    }
    out
}
fn tensor(out: &mut Vec<u8>, name: &[u8], dims: &[u64], offset: u64) {
    string(out, name);
    u32v(out, dims.len() as u32);
    for dim in dims {
        u64v(out, *dim);
    }
    u32v(out, 12);
    u64v(out, offset);
}

#[test]
fn reads_directory_and_alignment_without_consuming_weights() {
    let mut data = header(2, Some(24));
    tensor(&mut data, b"first", &[32, 16], 0);
    tensor(&mut data, b"second", &[8], 48);
    let end = data.len();
    data.resize(end + (24 - end % 24) % 24, 0);
    let expected = data.len();
    data.extend(b"weights");
    let mut source = Bytes(&data);
    let metadata = inspect(&mut source).unwrap();
    assert_eq!(metadata.alignment(), 24);
    let mut seen = Vec::new();
    let start = inspect_tensors(&mut source, &metadata, |t| {
        seen.push((t.name.to_owned(), t.dimensions.to_vec(), t.kind, t.offset))
    })
    .unwrap();
    assert_eq!(start, expected as u64);
    assert_eq!(
        seen,
        [
            ("first".into(), vec![32, 16], 12, 0),
            ("second".into(), vec![8], 12, 48)
        ]
    );
    assert_eq!(source.0, b"weights");
}

#[test]
fn rejects_truncated_directory_and_padding() {
    let mut data = header(1, None);
    tensor(&mut data, b"weight", &[10], 0);
    let end = data.len();
    data.resize(end + (32 - end % 32) % 32, 0);
    for length in 24..data.len() {
        let mut source = Bytes(&data[..length]);
        let metadata = inspect(&mut source).unwrap();
        assert_eq!(
            inspect_tensors(&mut source, &metadata, |_| {}),
            Err(Error::Source("truncated")),
            "prefix {length}"
        );
    }
}

#[test]
fn rejects_invalid_shape_offset_and_alignment() {
    for (dims, offset, expected) in [
        (vec![], 0, Error::InvalidMetadata),
        (vec![0], 0, Error::InvalidMetadata),
        (vec![1, 1, 1, 1, 1], 0, Error::InvalidMetadata),
        (vec![u64::MAX, 2], 0, Error::LimitExceeded),
        (vec![1], 1, Error::InvalidMetadata),
    ] {
        let mut data = header(1, None);
        tensor(&mut data, b"x", &dims, offset);
        let mut source = Bytes(&data);
        let metadata = inspect(&mut source).unwrap();
        assert_eq!(
            inspect_tensors(&mut source, &metadata, |_| {}),
            Err(expected)
        );
    }
    for alignment in [0, 7] {
        assert_eq!(
            inspect(&mut Bytes(&header(0, Some(alignment)))),
            Err(Error::InvalidMetadata)
        );
    }
    let data = header(1_000_001, None);
    let mut source = Bytes(&data);
    let metadata = inspect(&mut source).unwrap();
    assert_eq!(
        inspect_tensors(&mut source, &metadata, |_| {}),
        Err(Error::LimitExceeded)
    );
    for name in [&b""[..], &[0xff][..], &[b'x'; 65][..]] {
        let mut data = header(1, None);
        tensor(&mut data, name, &[1], 0);
        let mut source = Bytes(&data);
        let metadata = inspect(&mut source).unwrap();
        let expected = if name.len() > 64 {
            Error::LimitExceeded
        } else {
            Error::InvalidMetadata
        };
        assert_eq!(
            inspect_tensors(&mut source, &metadata, |_| {}),
            Err(expected)
        );
    }
}
