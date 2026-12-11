// SPDX-License-Identifier: MIT OR Apache-2.0

//! Allocation-free operations for a Llama decoder step.

use crate::{exp_nonpositive, softmax, sqrt_f32, Error};

fn sin_cos(angle: f32) -> (f32, f32) {
    let mut reduced = libm::fmodf(angle, core::f32::consts::TAU);
    if reduced > core::f32::consts::PI {
        reduced -= core::f32::consts::TAU;
    } else if reduced < -core::f32::consts::PI {
        reduced += core::f32::consts::TAU;
    }
    let squared = reduced * reduced;
    let sine = reduced
        * (1.0
            + squared
                * (-1.0 / 6.0
                    + squared
                        * (1.0 / 120.0
                            + squared
                                * (-1.0 / 5040.0
                                    + squared
                                        * (1.0 / 362880.0
                                            + squared
                                                * (-1.0 / 39916800.0 + squared / 6227020800.0))))));
    let cosine = 1.0
        + squared
            * (-1.0 / 2.0
                + squared
                    * (1.0 / 24.0
                        + squared
                            * (-1.0 / 720.0
                                + squared
                                    * (1.0 / 40320.0
                                        + squared * (-1.0 / 3628800.0 + squared / 479001600.0)))));
    (sine, cosine)
}

/// Generate adjacent-pair RoPE factors for one sequence position.
///
/// This allocation-free implementation supports power-of-two head widths and
/// the standard Llama frequency schedule. Invalid dimensions or bases leave
/// both output slices unchanged.
pub fn rope_factors(
    position: usize,
    head_width: usize,
    frequency_base: f32,
    cos: &mut [f32],
    sin: &mut [f32],
) -> Result<(), Error> {
    if head_width < 2
        || !head_width.is_power_of_two()
        || cos.len() != head_width / 2
        || sin.len() != cos.len()
    {
        return Err(Error::InvalidDimensions);
    }
    if !frequency_base.is_finite() || frequency_base <= 1.0 {
        return Err(Error::NonFiniteInput);
    }
    let mut root = frequency_base;
    for _ in 0..head_width.trailing_zeros() - 1 {
        root = sqrt_f32(root);
    }
    if !root.is_finite() || root <= 0.0 {
        return Err(Error::NonFiniteResult);
    }
    let ratio = 1.0 / root;
    let mut frequency = 1.0;
    for index in 0..cos.len() {
        let angle = position as f32 * frequency;
        if !angle.is_finite() {
            return Err(Error::NonFiniteResult);
        }
        let (sine, cosine) = sin_cos(angle);
        if !sine.is_finite() || !cosine.is_finite() {
            return Err(Error::NonFiniteResult);
        }
        cos[index] = cosine;
        sin[index] = sine;
        frequency *= ratio;
    }
    Ok(())
}

/// Rotate adjacent pairs in every head using caller-provided RoPE factors.
///
/// `cos` and `sin` contain one factor per pair in a head, shared by all heads.
/// The caller is responsible for computing the model's positional factors and
/// using a tensor layout that pairs adjacent dimensions. Shape and non-finite
/// inputs are rejected before mutation; arithmetic overflow may partially update
/// the vector and requires the caller to discard it.
pub fn rotate_heads(
    values: &mut [f32],
    head_width: usize,
    cos: &[f32],
    sin: &[f32],
) -> Result<(), Error> {
    if head_width == 0
        || head_width % 2 != 0
        || values.is_empty()
        || values.len() % head_width != 0
        || cos.len() != head_width / 2
        || sin.len() != cos.len()
    {
        return Err(Error::InvalidDimensions);
    }
    if values.iter().chain(cos).chain(sin).any(|x| !x.is_finite()) {
        return Err(Error::NonFiniteInput);
    }
    for head in values.chunks_exact_mut(head_width) {
        for (pair, (&c, &s)) in head.chunks_exact_mut(2).zip(cos.iter().zip(sin)) {
            let first = pair[0] * c - pair[1] * s;
            let second = pair[0] * s + pair[1] * c;
            if !first.is_finite() || !second.is_finite() {
                return Err(Error::NonFiniteResult);
            }
            pair[0] = first;
            pair[1] = second;
        }
    }
    Ok(())
}

/// Multiply SiLU(gate) by the up-projection, producing the Llama MLP input.
///
/// Invalid lengths and non-finite inputs leave output unchanged. Arithmetic
/// overflow may leave a partial output; discard it after any error.
pub fn silu_product(gate: &[f32], up: &[f32], output: &mut [f32]) -> Result<(), Error> {
    if gate.is_empty() || gate.len() != up.len() || gate.len() != output.len() {
        return Err(Error::InvalidDimensions);
    }
    if gate.iter().chain(up).any(|x| !x.is_finite()) {
        return Err(Error::NonFiniteInput);
    }
    for ((&g, &u), result) in gate.iter().zip(up).zip(output) {
        let sigmoid = if g >= 0.0 {
            1.0 / (1.0 + exp_nonpositive(-g))
        } else {
            let e = exp_nonpositive(g);
            e / (1.0 + e)
        };
        let value = (g * sigmoid) * u;
        if !value.is_finite() {
            return Err(Error::NonFiniteResult);
        }
        *result = value;
    }
    Ok(())
}

/// Compute one causal grouped-query attention step using a cache through this position.
///
/// Cache layout is `[position][kv_head][head_dimension]`; query and output are
/// `[query_head][head_dimension]`. The caller must pass only past and current
/// entries, in chronological order, after applying RoPE to keys and queries.
/// Scratch slices hold one value per cached token. Validation failures do not
/// write output, but arithmetic failures can leave a partial result.
// Dimensions and independent caller-owned buffers are part of the numerical contract.
#[allow(clippy::too_many_arguments)]
pub fn grouped_attention(
    query: &[f32],
    keys: &[f32],
    values: &[f32],
    query_heads: usize,
    kv_heads: usize,
    head_width: usize,
    scores: &mut [f32],
    probabilities: &mut [f32],
    output: &mut [f32],
) -> Result<(), Error> {
    if query_heads == 0 || kv_heads == 0 || head_width == 0 || query_heads % kv_heads != 0 {
        return Err(Error::InvalidDimensions);
    }
    let query_width = query_heads
        .checked_mul(head_width)
        .ok_or(Error::SizeOverflow)?;
    let kv_width = kv_heads
        .checked_mul(head_width)
        .ok_or(Error::SizeOverflow)?;
    if query.len() != query_width
        || output.len() != query_width
        || keys.is_empty()
        || keys.len() % kv_width != 0
        || values.len() != keys.len()
    {
        return Err(Error::InvalidDimensions);
    }
    let tokens = keys.len() / kv_width;
    if scores.len() < tokens || probabilities.len() < tokens {
        return Err(Error::InvalidDimensions);
    }
    if query
        .iter()
        .chain(keys)
        .chain(values)
        .any(|x| !x.is_finite())
    {
        return Err(Error::NonFiniteInput);
    }
    let scale = 1.0 / sqrt_f32(head_width as f32);
    let group = query_heads / kv_heads;
    for head in 0..query_heads {
        let q = &query[head * head_width..(head + 1) * head_width];
        let kv_head = head / group;
        for (position, score) in scores.iter_mut().take(tokens).enumerate() {
            let start = position * kv_width + kv_head * head_width;
            let mut dot = 0.0;
            for i in 0..head_width {
                dot += q[i] * keys[start + i];
            }
            *score = dot * scale;
            if !score.is_finite() {
                return Err(Error::NonFiniteResult);
            }
        }
        softmax(&scores[..tokens], &mut probabilities[..tokens])?;
        for dimension in 0..head_width {
            let mut sum = 0.0;
            for position in 0..tokens {
                sum += probabilities[position]
                    * values[position * kv_width + kv_head * head_width + dimension];
            }
            if !sum.is_finite() {
                return Err(Error::NonFiniteResult);
            }
            output[head * head_width + dimension] = sum;
        }
    }
    Ok(())
}
