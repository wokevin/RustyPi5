// SPDX-License-Identifier: MIT OR Apache-2.0

#![no_std]

//! Scalar transformer primitives for quantized matrix-vector multiplication and RMS normalization.
//!
//! GGUF tensor rows can also be read from a caller-provided random-access source.
//! The TinyLlama runtime provides bounded single-turn text generation.

extern crate alloc;

#[cfg(all(feature = "qemu_x86_sse", target_arch = "x86_64"))]
#[path = "quantized_x86.rs"]
mod quantized_x86;

#[path = "llama_decoder.rs"]
pub mod llama_decoder;
#[path = "llama_layer.rs"]
pub mod llama_layer;
#[path = "llama_operations.rs"]
pub mod llama_operations;
#[path = "llama_tensor_catalog.rs"]
pub mod llama_tensor_catalog;
#[path = "sentencepiece.rs"]
pub mod sentencepiece;
#[path = "tinyllama_merge_table.rs"]
pub mod tinyllama_merge_table;
#[path = "tinyllama_runtime.rs"]
pub mod tinyllama_runtime;

const BLOCK_ELEMENTS: usize = 32;
const Q6_K_BLOCK_ELEMENTS: usize = 256;
const Q6_K_BLOCK_BYTES: usize = 210;

/// The supported GGML block layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightFormat {
    /// A little-endian binary16 scale and 16 packed bytes per 32 weights.
    Q4_0,
    /// A little-endian binary16 scale and 32 signed bytes per 32 weights.
    Q8_0,
    /// A Q6_K block with 256 weights, packed values, 16 subscales and a binary16 scale.
    #[allow(non_camel_case_types)]
    Q6_K,
}

impl WeightFormat {
    fn block_layout(self) -> (usize, usize) {
        match self {
            Self::Q4_0 => (BLOCK_ELEMENTS, 18),
            Self::Q8_0 => (BLOCK_ELEMENTS, 34),
            Self::Q6_K => (Q6_K_BLOCK_ELEMENTS, Q6_K_BLOCK_BYTES),
        }
    }
}

/// Invalid dimensions, lengths, parameters, inputs or arithmetic results.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The input and output dimensions must be nonzero and the input a multiple of 32.
    InvalidDimensions,
    /// The required matrix byte length cannot be represented.
    SizeOverflow,
    /// The matrix must contain exactly the expected number of bytes.
    InvalidWeightsLength,
    /// Inputs, scales or operation parameters must be finite and valid.
    NonFiniteInput,
    /// Finite inputs produced a non-finite output during arithmetic.
    NonFiniteResult,
}

fn abs_f32(value: f32) -> f32 {
    f32::from_bits(value.to_bits() & 0x7fff_ffff)
}

fn exp_nonpositive(value: f32) -> f32 {
    if value < -103.972084 {
        return 0.0;
    }
    let scaled = value * core::f32::consts::LOG2_E;
    let exponent = (scaled - 0.5) as i32;
    if exponent < -149 {
        return 0.0;
    }
    let remainder = value - exponent as f32 * core::f32::consts::LN_2;
    let polynomial = 1.0
        + remainder
            * (1.0
                + remainder
                    * (0.5
                        + remainder
                            * (1.0 / 6.0
                                + remainder
                                    * (1.0 / 24.0
                                        + remainder
                                            * (1.0 / 120.0
                                                + remainder
                                                    * (1.0 / 720.0 + remainder / 5040.0))))));
    let power = if exponent < -126 {
        f32::from_bits(1u32 << (exponent + 149))
    } else {
        f32::from_bits(((exponent + 127) as u32) << 23)
    };
    polynomial * power
}

fn sqrt_f32(value: f32) -> f32 {
    // The bare-metal no_std target has no float sqrt; seed Newton iteration from exponent bits.
    if value == 0.0 {
        return value;
    }
    let (value, scale) = if value.to_bits() & 0x7f80_0000 == 0 {
        (value * 16_777_216.0, 1.0 / 4096.0)
    } else {
        (value, 1.0)
    };
    let mut estimate = f32::from_bits((value.to_bits() >> 1) + 0x1fc0_0000);
    for _ in 0..5 {
        estimate = 0.5 * (estimate + value / estimate);
    }
    estimate * scale
}

/// Apply root-mean-square normalization with per-element weights.
///
/// `epsilon` must be positive and finite. The scaled sum-of-squares calculation
/// avoids overflowing when finite inputs are very large. Invalid dimensions,
/// parameters or inputs leave `output` unchanged. If multiplication by a weight
/// overflows, earlier output elements may already have been written.
pub fn rms_norm(
    input: &[f32],
    weights: &[f32],
    epsilon: f32,
    output: &mut [f32],
) -> Result<(), Error> {
    if input.is_empty() || input.len() != weights.len() || input.len() != output.len() {
        return Err(Error::InvalidDimensions);
    }
    if !epsilon.is_finite()
        || epsilon <= 0.0
        || input.iter().any(|value| !value.is_finite())
        || weights.iter().any(|weight| !weight.is_finite())
    {
        return Err(Error::NonFiniteInput);
    }

    let maximum = input.iter().fold(0.0f32, |current, value| {
        let absolute = abs_f32(*value);
        if absolute > current {
            absolute
        } else {
            current
        }
    });
    let scaled_sum = if maximum == 0.0 {
        0.0
    } else {
        input
            .iter()
            .map(|value| {
                let scaled = *value / maximum;
                scaled * scaled
            })
            .sum::<f32>()
    };
    let mean_scaled_square = scaled_sum / input.len() as f32;
    let sqrt_epsilon = sqrt_f32(epsilon);

    if maximum <= sqrt_epsilon {
        let scale = maximum / sqrt_epsilon;
        let divisor = sqrt_f32(1.0 + scale * scale * mean_scaled_square);
        for ((value, weight), result) in input.iter().zip(weights).zip(output.iter_mut()) {
            let normalized = (*value / sqrt_epsilon) / divisor;
            let weighted = normalized * *weight;
            if !weighted.is_finite() {
                return Err(Error::NonFiniteResult);
            }
            *result = weighted;
        }
    } else {
        let epsilon_scale = sqrt_epsilon / maximum;
        let divisor = sqrt_f32(mean_scaled_square + epsilon_scale * epsilon_scale);
        for ((value, weight), result) in input.iter().zip(weights).zip(output.iter_mut()) {
            let normalized = (*value / maximum) / divisor;
            let weighted = normalized * *weight;
            if !weighted.is_finite() {
                return Err(Error::NonFiniteResult);
            }
            *result = weighted;
        }
    }
    Ok(())
}

/// Convert finite logits to probabilities using max-subtracted softmax.
///
/// Uses a bounded-range polynomial exponential and no allocation. Input and
/// output lengths must match and be nonzero. Validation happens before output is
/// modified; the resulting probabilities sum approximately to one. Finite logits
/// can still have a difference too large to represent, which is treated as zero
/// probability for that entry.
pub fn softmax(logits: &[f32], probabilities: &mut [f32]) -> Result<(), Error> {
    if logits.is_empty() || logits.len() != probabilities.len() {
        return Err(Error::InvalidDimensions);
    }
    if logits.iter().any(|logit| !logit.is_finite()) {
        return Err(Error::NonFiniteInput);
    }

    let maximum = logits.iter().fold(f32::NEG_INFINITY, |current, value| {
        if *value > current {
            *value
        } else {
            current
        }
    });
    let mut total = 0.0f32;
    for logit in logits {
        total += exp_nonpositive(*logit - maximum);
    }
    if !total.is_finite() || total <= 0.0 {
        return Err(Error::NonFiniteResult);
    }
    for (logit, probability) in logits.iter().zip(probabilities.iter_mut()) {
        *probability = exp_nonpositive(*logit - maximum) / total;
    }
    Ok(())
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

fn q6_k_dequantize(block: &[u8], output: &mut [f32]) {
    let scale = half_to_f32(u16::from_le_bytes([block[208], block[209]]));
    for group in 0..2 {
        let element_offset = group * 128;
        let low_offset = group * 64;
        let high_offset = 128 + group * 32;
        let scale_offset = group * 8;
        for lane in 0..32 {
            let low0 = block[low_offset + lane];
            let low1 = block[low_offset + lane + 32];
            let high = block[high_offset + lane];
            let scale_index = scale_offset + lane / 16;
            let q0 = (low0 & 0x0f) | ((high & 0x03) << 4);
            let q1 = (low1 & 0x0f) | (((high >> 2) & 0x03) << 4);
            let q2 = (low0 >> 4) | (((high >> 4) & 0x03) << 4);
            let q3 = (low1 >> 4) | (((high >> 6) & 0x03) << 4);
            output[element_offset + lane] =
                scale * (block[192 + scale_index] as i8) as f32 * (q0 as i32 - 32) as f32;
            output[element_offset + lane + 32] =
                scale * (block[192 + scale_index + 2] as i8) as f32 * (q1 as i32 - 32) as f32;
            output[element_offset + lane + 64] =
                scale * (block[192 + scale_index + 4] as i8) as f32 * (q2 as i32 - 32) as f32;
            output[element_offset + lane + 96] =
                scale * (block[192 + scale_index + 6] as i8) as f32 * (q3 as i32 - 32) as f32;
        }
    }
}

/// Multiply a row-major quantized matrix by a vector, writing one value per row.
///
/// Each row has `input.len()` weights and must consist of whole format-specific
/// blocks. Q4_0 uses the low nibbles for the first 16 elements of each block
/// and the high nibbles for the next 16. Q6_K uses 256-element blocks. The exact
/// weight length is required. Invalid dimensions, sizes, or non-finite inputs
/// leave `output` unchanged.
/// Finite inputs can still overflow during arithmetic; IEEE floating-point
/// results are returned without clamping. The opt-in `qemu_x86_sse` feature uses
/// SSE2 for Q4_0 and Q6_K on supported x86_64 callers, otherwise scalar arithmetic.
/// SIMD sums use a different reduction order and can differ in rounding or overflow.
/// These primitives do not establish support for an entire model architecture.
pub fn matvec(
    format: WeightFormat,
    weights: &[u8],
    input: &[f32],
    output: &mut [f32],
) -> Result<(), Error> {
    let (block_elements, block_bytes) = format.block_layout();
    if input.is_empty() || input.len() % block_elements != 0 || output.is_empty() {
        return Err(Error::InvalidDimensions);
    }
    let blocks_per_row = input.len() / block_elements;
    let row_bytes = blocks_per_row
        .checked_mul(block_bytes)
        .ok_or(Error::SizeOverflow)?;
    let total_bytes = row_bytes
        .checked_mul(output.len())
        .ok_or(Error::SizeOverflow)?;
    if weights.len() != total_bytes {
        return Err(Error::InvalidWeightsLength);
    }
    if input.iter().any(|value| !value.is_finite()) {
        return Err(Error::NonFiniteInput);
    }
    matvec_rows(format, weights, input, output, row_bytes)
}

// Callers validate matrix dimensions, exact row sizes and finite activations.
// Scales are checked here before any output row is modified.
fn matvec_rows(
    format: WeightFormat,
    weights: &[u8],
    input: &[f32],
    output: &mut [f32],
    row_bytes: usize,
) -> Result<(), Error> {
    let (block_elements, block_bytes) = format.block_layout();
    for block in weights.chunks_exact(block_bytes) {
        let scale_offset = if format == WeightFormat::Q6_K { 208 } else { 0 };
        let scale_bits = u16::from_le_bytes([block[scale_offset], block[scale_offset + 1]]);
        if scale_bits & 0x7c00 == 0x7c00 {
            return Err(Error::NonFiniteInput);
        }
    }
    for (row, result) in output.iter_mut().enumerate() {
        let mut sum = 0.0f32;
        let row_data = &weights[row * row_bytes..(row + 1) * row_bytes];
        #[cfg(all(feature = "qemu_x86_sse", target_arch = "x86_64"))]
        if let Some(value) = quantized_x86::row(format, row_data, input) {
            *result = value;
            continue;
        }
        for (block_index, block) in row_data.chunks_exact(block_bytes).enumerate() {
            let scale_offset = if format == WeightFormat::Q6_K { 208 } else { 0 };
            let scale = half_to_f32(u16::from_le_bytes([
                block[scale_offset],
                block[scale_offset + 1],
            ]));
            let vector = &input[block_index * block_elements..(block_index + 1) * block_elements];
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
                WeightFormat::Q6_K => {
                    let mut decoded = [0.0; Q6_K_BLOCK_ELEMENTS];
                    q6_k_dequantize(block, &mut decoded);
                    for (weight, value) in decoded.iter().zip(vector) {
                        sum += weight * value;
                    }
                }
            }
        }
        *result = sum;
    }
    Ok(())
}

/// Compute one unmasked scaled dot-product attention result for a single query.
///
/// `keys` and `values` are row-major sequences with `query.len()` elements per
/// row. `scratch` must hold two arrays of `keys.len() / query.len()` floats: scores
/// followed by probabilities. Inputs are validated before output changes. A later
/// arithmetic overflow may leave a prefix of output written. This function does
/// not apply causal or padding masks and does not implement multi-head attention.
pub fn scaled_dot_product_attention(
    query: &[f32],
    keys: &[f32],
    values: &[f32],
    output: &mut [f32],
    scratch: &mut [f32],
) -> Result<(), Error> {
    if query.is_empty()
        || keys.is_empty()
        || keys.len() % query.len() != 0
        || values.len() != keys.len()
        || output.len() != query.len()
    {
        return Err(Error::InvalidDimensions);
    }
    let sequence_length = keys.len() / query.len();
    let required = sequence_length.checked_mul(2).ok_or(Error::SizeOverflow)?;
    if scratch.len() < required {
        return Err(Error::InvalidDimensions);
    }
    if query
        .iter()
        .chain(keys)
        .chain(values)
        .any(|value| !value.is_finite())
    {
        return Err(Error::NonFiniteInput);
    }

    let scale = 1.0 / sqrt_f32(query.len() as f32);
    let (scores, probabilities) = scratch[..required].split_at_mut(sequence_length);
    for (row, score) in keys.chunks_exact(query.len()).zip(scores.iter_mut()) {
        let mut dot = 0.0f32;
        for (query_value, key_value) in query.iter().zip(row) {
            dot += *query_value * *key_value;
        }
        *score = dot * scale;
        if !score.is_finite() {
            return Err(Error::NonFiniteResult);
        }
    }
    softmax(scores, probabilities)?;

    for dimension in 0..query.len() {
        let mut result = 0.0f32;
        for (row, probability) in values.chunks_exact(query.len()).zip(probabilities.iter()) {
            result += row[dimension] * *probability;
        }
        if !result.is_finite() {
            return Err(Error::NonFiniteResult);
        }
        output[dimension] = result;
    }
    Ok(())
}

/// Random-access model bytes. The reported length and file contents must remain
/// stable throughout an operation; implementations must fill the requested slice
/// or return an error.
pub trait ModelSource {
    /// Source-specific read error.
    type Error;

    /// Length of the model file in bytes.
    fn len(&self) -> u64;

    /// Return whether the model source contains no bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Read exactly `out.len()` bytes beginning at an absolute file offset.
    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error>;
}

/// Failure to read or compute a GGUF quantized matrix.
#[derive(Debug, PartialEq, Eq)]
pub enum TensorError<E> {
    /// The descriptor's GGML type is not Q4_0, Q8_0, or Q6_K.
    UnsupportedType(u32),
    /// The descriptor must be a two-dimensional matrix matching the operation.
    InvalidDimensions,
    /// The requested token is outside the embedding matrix.
    TokenOutOfBounds,
    /// A file position or matrix size cannot be represented.
    SizeOverflow,
    /// The complete tensor is not present within the reported source length.
    TensorOutOfBounds,
    /// Scratch space must hold at least one complete quantized row.
    ScratchTooSmall,
    /// An activation or quantization scale is not finite.
    NonFiniteInput,
    /// A computed row produced a non-finite result.
    NonFiniteResult,
    /// Reading a tensor row failed.
    Source(E),
}

fn quantized_tensor_layout<E>(
    tensor: &model_format::Tensor<'_>,
    data_offset: u64,
    source_len: u64,
    width: usize,
    rows: Option<u64>,
) -> Result<(WeightFormat, usize, u64), TensorError<E>> {
    let format = match tensor.kind {
        2 => WeightFormat::Q4_0,
        8 => WeightFormat::Q8_0,
        14 => WeightFormat::Q6_K,
        kind => return Err(TensorError::UnsupportedType(kind)),
    };
    let (block_elements, block_bytes) = format.block_layout();
    if tensor.dimensions.len() != 2
        || width == 0
        || width % block_elements != 0
        || tensor.dimensions[0] != width as u64
        || tensor.dimensions[1] == 0
        || rows.map_or(false, |expected| tensor.dimensions[1] != expected)
    {
        return Err(TensorError::InvalidDimensions);
    }
    let row_bytes = (width / block_elements)
        .checked_mul(block_bytes)
        .ok_or(TensorError::SizeOverflow)?;
    let tensor_bytes = (row_bytes as u64)
        .checked_mul(tensor.dimensions[1])
        .ok_or(TensorError::SizeOverflow)?;
    let start = data_offset
        .checked_add(tensor.offset)
        .ok_or(TensorError::SizeOverflow)?;
    let end = start
        .checked_add(tensor_bytes)
        .ok_or(TensorError::SizeOverflow)?;
    if end > source_len {
        return Err(TensorError::TensorOutOfBounds);
    }
    Ok((format, row_bytes, start))
}

/// Compute one GGUF Q4_0, Q8_0, or Q6_K matrix-vector product by streaming rows.
///
/// `tensor` must come from the directory of the same stable GGUF source and
/// `data_offset` from its successful `model_format::inspect_tensors` call. GGUF
/// dimension 0 is the input width and dimension 1 is the output height. The
/// source length and the complete tensor extent are checked before reading;
/// scratch needs only one quantized row, and no allocation is performed.
///
/// Preflight errors do not modify `output` or read tensor data. If a later read
/// fails or a row contains a non-finite scale, earlier output rows have already
/// been written; the failing row and remaining rows are unchanged. This checks
/// only the selected tensor, not overlap, model integrity, or architecture.
pub fn matvec_tensor<S: ModelSource>(
    source: &mut S,
    data_offset: u64,
    tensor: &model_format::Tensor<'_>,
    input: &[f32],
    output: &mut [f32],
    scratch: &mut [u8],
) -> Result<(), TensorError<S::Error>> {
    let (format, row_bytes, start) = quantized_tensor_layout(
        tensor,
        data_offset,
        source.len(),
        input.len(),
        Some(output.len() as u64),
    )?;
    if scratch.len() < row_bytes {
        return Err(TensorError::ScratchTooSmall);
    }
    if input.iter().any(|value| !value.is_finite()) {
        return Err(TensorError::NonFiniteInput);
    }
    let row_buffer = &mut scratch[..row_bytes];
    for (row, result) in output.iter_mut().enumerate() {
        let position = start + (row as u64) * row_bytes as u64;
        source
            .read_exact_at(position, row_buffer)
            .map_err(TensorError::Source)?;
        match matvec_rows(
            format,
            row_buffer,
            input,
            core::slice::from_mut(result),
            row_bytes,
        ) {
            Ok(()) => {}
            Err(Error::NonFiniteInput) => return Err(TensorError::NonFiniteInput),
            Err(Error::NonFiniteResult) => return Err(TensorError::NonFiniteResult),
            Err(Error::SizeOverflow) => return Err(TensorError::SizeOverflow),
            Err(Error::InvalidDimensions) | Err(Error::InvalidWeightsLength) => {
                return Err(TensorError::InvalidDimensions);
            }
        }
    }
    Ok(())
}

/// Read a GGUF F32 or F16 normalization vector into caller-owned storage.
///
/// The descriptor and data offset must come from the same stable source. The
/// entire vector is read into scratch and validated before output is modified.
/// This checks only this tensor, not overlap or model compatibility.
pub fn read_norm_tensor<S: ModelSource>(
    source: &mut S,
    data_offset: u64,
    tensor: &model_format::Tensor<'_>,
    output: &mut [f32],
    scratch: &mut [u8],
) -> Result<(), TensorError<S::Error>> {
    let element_bytes = match tensor.kind {
        0 => 4usize,
        1 => 2usize,
        kind => return Err(TensorError::UnsupportedType(kind)),
    };
    if output.is_empty() || tensor.dimensions != [output.len() as u64] {
        return Err(TensorError::InvalidDimensions);
    }
    let bytes = output
        .len()
        .checked_mul(element_bytes)
        .ok_or(TensorError::SizeOverflow)?;
    let start = data_offset
        .checked_add(tensor.offset)
        .ok_or(TensorError::SizeOverflow)?;
    let end = start
        .checked_add(bytes as u64)
        .ok_or(TensorError::SizeOverflow)?;
    if end > source.len() {
        return Err(TensorError::TensorOutOfBounds);
    }
    if scratch.len() < bytes {
        return Err(TensorError::ScratchTooSmall);
    }
    let data = &mut scratch[..bytes];
    source
        .read_exact_at(start, data)
        .map_err(TensorError::Source)?;
    let decode = |element: &[u8]| match element_bytes {
        2 => half_to_f32(u16::from_le_bytes([element[0], element[1]])),
        _ => f32::from_le_bytes([element[0], element[1], element[2], element[3]]),
    };
    if data
        .chunks_exact(element_bytes)
        .any(|element| !decode(element).is_finite())
    {
        return Err(TensorError::NonFiniteInput);
    }
    for (result, element) in output.iter_mut().zip(data.chunks_exact(element_bytes)) {
        *result = decode(element);
    }
    Ok(())
}

/// Read one token embedding from a GGUF Q4_0, Q8_0, or Q6_K matrix.
///
/// The tensor and data offset must come from the same stable GGUF source. The
/// dimensions are embedding width by vocabulary size; `token` selects a row.
/// Scratch holds one quantized row. The complete tensor extent is validated,
/// but other tensors, architecture compatibility, and model integrity are not.
/// On any error, `output` is unchanged; scratch may have been modified by a read.
pub fn read_token_embedding<S: ModelSource>(
    source: &mut S,
    data_offset: u64,
    tensor: &model_format::Tensor<'_>,
    token: u64,
    output: &mut [f32],
    scratch: &mut [u8],
) -> Result<(), TensorError<S::Error>> {
    let (format, row_bytes, start) =
        quantized_tensor_layout(tensor, data_offset, source.len(), output.len(), None)?;
    if token >= tensor.dimensions[1] {
        return Err(TensorError::TokenOutOfBounds);
    }
    if scratch.len() < row_bytes {
        return Err(TensorError::ScratchTooSmall);
    }
    let row = &mut scratch[..row_bytes];
    source
        .read_exact_at(start + token * row_bytes as u64, row)
        .map_err(TensorError::Source)?;
    let (block_elements, block_bytes, scale_offset) = match format {
        WeightFormat::Q4_0 => (BLOCK_ELEMENTS, 18, 0),
        WeightFormat::Q8_0 => (BLOCK_ELEMENTS, 34, 0),
        WeightFormat::Q6_K => (Q6_K_BLOCK_ELEMENTS, Q6_K_BLOCK_BYTES, 208),
    };
    for block in row.chunks_exact(block_bytes) {
        let scale = half_to_f32(u16::from_le_bytes([
            block[scale_offset],
            block[scale_offset + 1],
        ]));
        if !scale.is_finite() {
            return Err(TensorError::NonFiniteInput);
        }
    }
    for (block, values) in row
        .chunks_exact(block_bytes)
        .zip(output.chunks_exact_mut(block_elements))
    {
        let scale = half_to_f32(u16::from_le_bytes([
            block[scale_offset],
            block[scale_offset + 1],
        ]));
        match format {
            WeightFormat::Q4_0 => {
                for i in 0..16 {
                    let packed = block[2 + i];
                    values[i] = scale * ((packed & 15) as i32 - 8) as f32;
                    values[i + 16] = scale * ((packed >> 4) as i32 - 8) as f32;
                }
            }
            WeightFormat::Q8_0 => {
                for i in 0..BLOCK_ELEMENTS {
                    values[i] = scale * (block[2 + i] as i8) as f32;
                }
            }
            WeightFormat::Q6_K => q6_k_dequantize(block, values),
        }
    }
    Ok(())
}
