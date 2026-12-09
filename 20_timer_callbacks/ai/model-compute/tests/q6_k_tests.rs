// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{
    matvec, matvec_tensor, read_token_embedding, Error, ModelSource, TensorError, WeightFormat,
};
use model_format::Tensor;

struct Bytes(Vec<u8>);

impl ModelSource for Bytes {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        let start = usize::try_from(offset).map_err(|_| "offset")?;
        let end = start.checked_add(out.len()).ok_or("offset")?;
        out.copy_from_slice(self.0.get(start..end).ok_or("truncated")?);
        Ok(())
    }
}

fn q6_row() -> [u8; 210] {
    let mut row = [0; 210];
    row[0..128].fill(0x88);
    row[192..208].fill(1);
    row[208..210].copy_from_slice(&0x3c00u16.to_le_bytes());
    row
}

#[test]
fn q6_k_matrix_and_embedding_decode_all_256_values() {
    let row = q6_row();
    let mut result = [0.0; 1];
    matvec(WeightFormat::Q6_K, &row, &[1.0; 256], &mut result).unwrap();
    assert_eq!(result, [-6144.0]);

    let mut bytes = row.to_vec();
    bytes.extend(row);
    let tensor = Tensor {
        name: "output.weight",
        dimensions: &[256, 2],
        kind: 14,
        offset: 0,
    };
    let mut source = Bytes(bytes);
    let mut logits = [0.0; 2];
    let mut scratch = [0; 420];
    matvec_tensor(
        &mut source,
        0,
        &tensor,
        &[1.0; 256],
        &mut logits,
        &mut scratch,
    )
    .unwrap();
    assert_eq!(logits, [-6144.0; 2]);

    let mut embedding = [0.0; 256];
    read_token_embedding(&mut source, 0, &tensor, 1, &mut embedding, &mut scratch).unwrap();
    assert_eq!(embedding, [-24.0; 256]);
}

#[test]
fn q6_k_rejects_bad_shapes_and_nonfinite_scale_without_output_changes() {
    let row = q6_row();
    let mut result = [42.0; 1];
    assert_eq!(
        matvec(WeightFormat::Q6_K, &row, &[1.0; 32], &mut result),
        Err(Error::InvalidDimensions)
    );
    let mut invalid = row;
    invalid[208..210].copy_from_slice(&0x7c00u16.to_le_bytes());
    assert_eq!(
        matvec(WeightFormat::Q6_K, &invalid, &[1.0; 256], &mut result),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(result, [42.0]);

    let tensor = Tensor {
        name: "token_embd.weight",
        dimensions: &[256, 1],
        kind: 14,
        offset: 0,
    };
    let mut source = Bytes(invalid.to_vec());
    let mut embedding = [42.0; 256];
    let mut scratch = [0; 210];
    assert_eq!(
        read_token_embedding(&mut source, 0, &tensor, 0, &mut embedding, &mut scratch,),
        Err(TensorError::NonFiniteInput)
    );
    assert_eq!(embedding, [42.0; 256]);
}
