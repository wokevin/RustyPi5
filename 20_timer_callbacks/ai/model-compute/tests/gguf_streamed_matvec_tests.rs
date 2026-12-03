// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{matvec_tensor, read_token_embedding, ModelSource, TensorError};
use model_format::{inspect, inspect_tensors, Source, Tensor};

struct Sequential<'a>(&'a [u8]);

impl Source for Sequential<'_> {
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

struct Model<'a> {
    bytes: &'a [u8],
    reads: usize,
    fail_at: Option<usize>,
}

impl ModelSource for Model<'_> {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        self.reads += 1;
        if self.fail_at == Some(self.reads) {
            return Err("read failure");
        }
        let start = usize::try_from(offset).map_err(|_| "offset")?;
        let end = start.checked_add(out.len()).ok_or("offset")?;
        let data = self.bytes.get(start..end).ok_or("truncated")?;
        out.copy_from_slice(data);
        Ok(())
    }
}

#[test]
fn source_empty_matches_length() {
    let mut model = Model {
        bytes: &[],
        reads: 0,
        fail_at: None,
    };
    assert!(model.is_empty());
    model.bytes = b"x";
    assert!(!model.is_empty());
    assert_eq!(model.reads, 0);
}

fn file(kind: u32, rows: &[u8]) -> Vec<u8> {
    let mut bytes = b"GGUF".to_vec();
    bytes.extend(3u32.to_le_bytes());
    bytes.extend(1u64.to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    bytes.extend(6u64.to_le_bytes());
    bytes.extend(b"weight");
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(32u64.to_le_bytes());
    bytes.extend(2u64.to_le_bytes());
    bytes.extend(kind.to_le_bytes());
    bytes.extend(32u64.to_le_bytes());
    let padding = (32 - bytes.len() % 32) % 32;
    bytes.resize(bytes.len() + padding + 32, 0);
    bytes.extend(rows);
    bytes
}

fn descriptor(bytes: &[u8]) -> (u64, u32, u64) {
    let mut source = Sequential(bytes);
    let metadata = inspect(&mut source).unwrap();
    let mut result = None;
    let data_offset = inspect_tensors(&mut source, &metadata, |tensor| {
        assert_eq!(tensor.name, "weight");
        assert_eq!(tensor.dimensions, &[32, 2]);
        result = Some((tensor.kind, tensor.offset));
    })
    .unwrap();
    let (kind, offset) = result.unwrap();
    (data_offset, kind, offset)
}

#[test]
fn inspected_gguf_matrices_are_read_one_row_at_a_time() {
    for (kind, block, expected) in [(2, 18, [32.0, -32.0]), (8, 34, [32.0, -32.0])] {
        let row1 = if kind == 2 { 0x99 } else { 1 };
        let row2 = if kind == 2 { 0x77 } else { 255 };
        let mut rows = vec![0; block * 2];
        rows[0..2].copy_from_slice(&0x3c00u16.to_le_bytes());
        rows[2..block].fill(row1);
        rows[block..block + 2].copy_from_slice(&0x3c00u16.to_le_bytes());
        rows[block + 2..].fill(row2);
        let bytes = file(kind, &rows);
        let (data_offset, kind, offset) = descriptor(&bytes);
        let tensor = Tensor {
            name: "weight",
            dimensions: &[32, 2],
            kind,
            offset,
        };
        let mut source = Model {
            bytes: &bytes,
            reads: 0,
            fail_at: None,
        };
        let mut output = [0.0; 2];
        let mut scratch = vec![0; block];
        matvec_tensor(
            &mut source,
            data_offset,
            &tensor,
            &[1.0; 32],
            &mut output,
            &mut scratch,
        )
        .unwrap();
        assert_eq!(output, expected);
        assert_eq!(source.reads, 2);
    }
}

#[test]
fn embedding_reads_only_selected_quantized_row() {
    for (kind, block, first, second) in [(2, 18, 0x9a, 0x76), (8, 34, 3, 0xfe)] {
        let mut rows = vec![0; block * 2];
        rows[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
        rows[2..block].fill(first);
        rows[block..block + 2].copy_from_slice(&0x4000u16.to_le_bytes());
        rows[block + 2..].fill(second);
        let bytes = file(kind, &rows);
        let (data_offset, _, offset) = descriptor(&bytes);
        let tensor = Tensor {
            name: "token_embd.weight",
            dimensions: &[32, 2],
            kind,
            offset,
        };
        let mut source = Model {
            bytes: &bytes,
            reads: 0,
            fail_at: None,
        };
        let mut output = [0.0; 32];
        let mut scratch = vec![0; block];
        read_token_embedding(
            &mut source,
            data_offset,
            &tensor,
            1,
            &mut output,
            &mut scratch,
        )
        .unwrap();
        if kind == 2 {
            assert_eq!(&output[..16], &[-4.0; 16]);
            assert_eq!(&output[16..], &[-2.0; 16]);
        } else {
            assert_eq!(output, [-4.0; 32]);
        }
        assert_eq!(source.reads, 1);
    }
}

#[test]
fn embedding_errors_leave_output_unchanged() {
    let mut rows = vec![0; 36];
    rows[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
    rows[18..20].copy_from_slice(&0x7c00u16.to_le_bytes());
    let bytes = file(2, &rows);
    let (data_offset, _, offset) = descriptor(&bytes);
    let tensor = Tensor {
        name: "token_embd.weight",
        dimensions: &[32, 2],
        kind: 2,
        offset,
    };
    let mut source = Model {
        bytes: &bytes,
        reads: 0,
        fail_at: None,
    };
    let mut output = [42.0; 32];
    let mut scratch = [0; 18];
    assert_eq!(
        read_token_embedding(
            &mut source,
            data_offset,
            &tensor,
            2,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::TokenOutOfBounds)
    );
    assert_eq!(
        read_token_embedding(
            &mut source,
            data_offset,
            &tensor,
            0,
            &mut output,
            &mut scratch[..17]
        ),
        Err(TensorError::ScratchTooSmall)
    );
    assert_eq!(source.reads, 0);
    source.fail_at = Some(1);
    assert_eq!(
        read_token_embedding(
            &mut source,
            data_offset,
            &tensor,
            0,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::Source("read failure"))
    );
    source.fail_at = None;
    assert_eq!(
        read_token_embedding(
            &mut source,
            data_offset,
            &tensor,
            1,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::NonFiniteInput)
    );
    assert_eq!(output, [42.0; 32]);
    let short = Model {
        bytes: &bytes[..bytes.len() - 1],
        reads: 0,
        fail_at: None,
    };
    source = short;
    assert_eq!(
        read_token_embedding(
            &mut source,
            data_offset,
            &tensor,
            0,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::TensorOutOfBounds)
    );
    assert_eq!(source.reads, 0);
    assert_eq!(output, [42.0; 32]);
}

#[test]
fn embedding_validates_all_blocks_before_output() {
    let mut bytes = [0u8; 36];
    bytes[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
    bytes[2..18].fill(0x99);
    bytes[18..20].copy_from_slice(&0x4000u16.to_le_bytes());
    bytes[20..].fill(0x77);
    let tensor = Tensor {
        name: "token_embd.weight",
        dimensions: &[64, 1],
        kind: 2,
        offset: 0,
    };
    let mut output = [42.0; 64];
    let mut scratch = [0; 36];
    let mut source = Model {
        bytes: &bytes,
        reads: 0,
        fail_at: None,
    };
    read_token_embedding(&mut source, 0, &tensor, 0, &mut output, &mut scratch).unwrap();
    assert_eq!(&output[..32], &[1.0; 32]);
    assert_eq!(&output[32..], &[-2.0; 32]);
    bytes[18..20].copy_from_slice(&0x7c00u16.to_le_bytes());
    let mut source = Model {
        bytes: &bytes,
        reads: 0,
        fail_at: None,
    };
    output.fill(42.0);
    assert_eq!(
        read_token_embedding(&mut source, 0, &tensor, 0, &mut output, &mut scratch),
        Err(TensorError::NonFiniteInput)
    );
    assert_eq!(output, [42.0; 64]);
}

#[test]
fn preflight_rejects_bad_descriptors_without_reading_or_writing() {
    let bytes = file(2, &[0; 36]);
    let (data_offset, _, _) = descriptor(&bytes);
    let mut source = Model {
        bytes: &bytes,
        reads: 0,
        fail_at: None,
    };
    let mut output = [7.0, 9.0];
    let mut scratch = [0; 18];
    let input = [1.0; 32];
    let unsupported = Tensor {
        name: "x",
        dimensions: &[32, 2],
        kind: 12,
        offset: 32,
    };
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &unsupported,
            &input,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::UnsupportedType(12))
    );
    let bad_shape = Tensor {
        name: "x",
        dimensions: &[32, 3],
        kind: 2,
        offset: 32,
    };
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &bad_shape,
            &input,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::InvalidDimensions)
    );
    let valid = Tensor {
        name: "x",
        dimensions: &[32, 2],
        kind: 2,
        offset: 32,
    };
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &valid,
            &input,
            &mut output,
            &mut scratch[..17]
        ),
        Err(TensorError::ScratchTooSmall)
    );
    let mut bad_input = input;
    bad_input[0] = f32::NAN;
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &valid,
            &bad_input,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::NonFiniteInput)
    );
    let truncated = Tensor {
        name: "x",
        dimensions: &[32, 2],
        kind: 2,
        offset: 64,
    };
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &truncated,
            &input,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::TensorOutOfBounds)
    );
    let overflow = Tensor {
        name: "x",
        dimensions: &[32, 2],
        kind: 2,
        offset: u64::MAX,
    };
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &overflow,
            &input,
            &mut output,
            &mut scratch
        ),
        Err(TensorError::SizeOverflow)
    );
    assert_eq!(source.reads, 0);
    assert_eq!(output, [7.0, 9.0]);
}

#[test]
fn later_read_or_invalid_scale_preserves_unfinished_rows() {
    let mut rows = [0x99; 36];
    rows[0..2].copy_from_slice(&0x3c00u16.to_le_bytes());
    rows[18..20].copy_from_slice(&0x3c00u16.to_le_bytes());
    let mut bytes = file(2, &rows);
    let (data_offset, kind, offset) = descriptor(&bytes);
    let tensor = Tensor {
        name: "weight",
        dimensions: &[32, 2],
        kind,
        offset,
    };
    let mut scratch = [0; 18];
    let mut output = [7.0, 9.0];
    let mut source = Model {
        bytes: &bytes,
        reads: 0,
        fail_at: Some(2),
    };
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &tensor,
            &[1.0; 32],
            &mut output,
            &mut scratch
        ),
        Err(TensorError::Source("read failure"))
    );
    assert_eq!(output, [32.0, 9.0]);
    let second_scale = (data_offset + offset + 18) as usize;
    bytes[second_scale..second_scale + 2].copy_from_slice(&0x7c00u16.to_le_bytes());
    let mut source = Model {
        bytes: &bytes,
        reads: 0,
        fail_at: None,
    };
    output = [7.0, 9.0];
    assert_eq!(
        matvec_tensor(
            &mut source,
            data_offset,
            &tensor,
            &[1.0; 32],
            &mut output,
            &mut scratch
        ),
        Err(TensorError::NonFiniteInput)
    );
    assert_eq!(output, [32.0, 9.0]);
}
