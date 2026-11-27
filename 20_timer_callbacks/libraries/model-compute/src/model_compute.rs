// SPDX-License-Identifier: MIT OR Apache-2.0

#![no_std]

//! Scalar matrix-vector multiplication for two GGML quantized weight formats.
//!
//! This is a computation primitive, not a model loader or inference runtime.

const BLOCK_ELEMENTS: usize = 32;

/// The supported GGML block layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightFormat {
    /// A little-endian binary16 scale and 16 packed bytes per 32 weights.
    Q4_0,
    /// A little-endian binary16 scale and 32 signed bytes per 32 weights.
    Q8_0,
}

/// Invalid matrix dimensions, data length, or non-finite inputs.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The input and output dimensions must be nonzero and the input a multiple of 32.
    InvalidDimensions,
    /// The required matrix byte length cannot be represented.
    SizeOverflow,
    /// The matrix must contain exactly the expected number of bytes.
    InvalidWeightsLength,
    /// Input activations and block scales must be finite.
    NonFiniteInput,
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = ((bits as u32) & 0x8000) << 16;
    let exponent = ((bits as u32) >> 10) & 0x1f;
    let fraction = (bits as u32) & 0x3ff;
    let result = if exponent == 0 {
        if fraction == 0 {
            sign
        } else {
            let shift = fraction.leading_zeros() - 21;
            sign | ((113 - shift) << 23) | ((fraction << shift & 0x3ff) << 13)
        }
    } else if exponent == 31 {
        sign | 0x7f80_0000 | (fraction << 13)
    } else {
        sign | ((exponent + 112) << 23) | (fraction << 13)
    };
    f32::from_bits(result)
}

/// Multiply a row-major quantized matrix by a vector, writing one value per row.
///
/// Each row has `input.len()` weights and must consist of whole 32-element
/// blocks. Q4_0 uses the low nibbles for the first 16 elements of each block
/// and the high nibbles for the next 16. The exact weight length is required.
/// Invalid dimensions, sizes, or non-finite inputs leave `output` unchanged.
/// Finite inputs can still overflow during arithmetic; IEEE floating-point
/// results are returned without clamping. This scalar implementation is not
/// optimized and does not establish support for an entire model architecture.
pub fn matvec(
    format: WeightFormat,
    weights: &[u8],
    input: &[f32],
    output: &mut [f32],
) -> Result<(), Error> {
    if input.is_empty() || input.len() % BLOCK_ELEMENTS != 0 || output.is_empty() {
        return Err(Error::InvalidDimensions);
    }
    let block_bytes = match format { WeightFormat::Q4_0 => 18, WeightFormat::Q8_0 => 34 };
    let blocks_per_row = input.len() / BLOCK_ELEMENTS;
    let row_bytes = blocks_per_row.checked_mul(block_bytes).ok_or(Error::SizeOverflow)?;
    let total_bytes = row_bytes.checked_mul(output.len()).ok_or(Error::SizeOverflow)?;
    if weights.len() != total_bytes { return Err(Error::InvalidWeightsLength); }
    if input.iter().any(|value| !value.is_finite()) { return Err(Error::NonFiniteInput); }
    for block in weights.chunks_exact(block_bytes) {
        let scale = half_to_f32(u16::from_le_bytes([block[0], block[1]]));
        if !scale.is_finite() { return Err(Error::NonFiniteInput); }
    }
    for (row, result) in output.iter_mut().enumerate() {
        let mut sum = 0.0f32;
        let row_data = &weights[row * row_bytes..(row + 1) * row_bytes];
        for (block_index, block) in row_data.chunks_exact(block_bytes).enumerate() {
            let scale = half_to_f32(u16::from_le_bytes([block[0], block[1]]));
            let vector = &input[block_index * BLOCK_ELEMENTS..(block_index + 1) * BLOCK_ELEMENTS];
            match format {
                WeightFormat::Q4_0 => {
                    for i in 0..16 {
                        let packed = block[2 + i];
                        sum += scale * ((packed & 15) as i32 - 8) as f32 * vector[i];
                        sum += scale * ((packed >> 4) as i32 - 8) as f32 * vector[i + 16];
                    }
                }
                WeightFormat::Q8_0 => {
                    for i in 0..BLOCK_ELEMENTS {
                        sum += scale * (block[2 + i] as i8) as f32 * vector[i];
                    }
                }
            }
        }
        *result = sum;
    }
    Ok(())
}
