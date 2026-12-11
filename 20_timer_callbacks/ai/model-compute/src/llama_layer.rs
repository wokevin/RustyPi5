// SPDX-License-Identifier: MIT OR Apache-2.0

//! One streamed Llama transformer layer for a single token.

use crate::{
    llama_operations::{grouped_attention, rotate_heads, silu_product},
    llama_tensor_catalog::Catalog,
    matvec_tensor, read_norm_tensor, rms_norm, ModelSource, TensorError,
};
use core::fmt::{self, Write};

/// Temporary buffers for one layer. Sizes are specified on [`step`].
pub struct Workspace<'a> {
    /// Loaded normalization weights, with embedding width.
    pub norm_weights: &'a mut [f32],
    /// Normalized state, with embedding width.
    pub normalized: &'a mut [f32],
    /// Query projection, with embedding width.
    pub query: &'a mut [f32],
    /// Key projection, with KV width.
    pub key: &'a mut [f32],
    /// Value projection, with KV width.
    pub value: &'a mut [f32],
    /// Attention result, with embedding width.
    pub attention: &'a mut [f32],
    /// Residual projection scratch, with embedding width.
    pub projection: &'a mut [f32],
    /// Feed-forward gate, with feed-forward width.
    pub gate: &'a mut [f32],
    /// Feed-forward up projection, with feed-forward width.
    pub up: &'a mut [f32],
    /// Attention scores, with at least one entry per cached token.
    pub scores: &'a mut [f32],
    /// Attention probabilities, with at least one entry per cached token.
    pub probabilities: &'a mut [f32],
    /// Byte scratch large enough for the largest matrix row and norm vector.
    pub tensor_scratch: &'a mut [u8],
}

/// A layer failed validation, model I/O, or arithmetic.
#[derive(Debug, PartialEq)]
pub enum Error<E> {
    /// A dimension, position, or supplied workspace is invalid.
    InvalidDimensions,
    /// A validated catalog did not contain a required tensor.
    MissingTensor,
    /// A weight read or matrix operation failed.
    Tensor(TensorError<E>),
    /// A numerical operation failed.
    Compute(crate::Error),
}

struct Name {
    bytes: [u8; 64],
    len: usize,
}
impl Write for Name {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.len.checked_add(value.len()).ok_or(fmt::Error)?;
        if end > self.bytes.len() {
            return Err(fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(value.as_bytes());
        self.len = end;
        Ok(())
    }
}

fn layer_tensor<'a, E>(
    catalog: &'a Catalog<'_>,
    layer: usize,
    suffix: &str,
) -> Result<model_format::Tensor<'a>, Error<E>> {
    let mut name = Name {
        bytes: [0; 64],
        len: 0,
    };
    write!(&mut name, "blk.{}.{}", layer, suffix).map_err(|_| Error::MissingTensor)?;
    let name = core::str::from_utf8(&name.bytes[..name.len]).map_err(|_| Error::MissingTensor)?;
    catalog.find(name).ok_or(Error::MissingTensor)
}

fn add_residual<E>(state: &mut [f32], delta: &[f32]) -> Result<(), Error<E>> {
    for (state, delta) in state.iter_mut().zip(delta) {
        let sum = *state + delta;
        if !sum.is_finite() {
            return Err(Error::Compute(crate::Error::NonFiniteResult));
        }
        *state = sum;
    }
    Ok(())
}

/// Execute one transformer block for `position` and update its key/value cache.
///
/// `state` has embedding width. Cache arrays hold at least `(position + 1)` rows
/// of `head_count_kv * head_width`, in chronological order; earlier positions must
/// already have been produced by this same layer and sequence. RoPE arrays contain
/// factors for the current position, one per pair in a head. The workspace vectors
/// must match their respective embedding, KV, and feed-forward widths. Score and
/// probability buffers need `position + 1` entries. Tensor scratch must fit the
/// largest matrix row and normalization vector used by the layer.
///
/// After any error, discard the state, caches for this layer, and workspace: an
/// error can occur after they have been partially updated. The catalog and stable
/// source must describe the same validated model; this does not implement model
/// tokenization, factor generation, sampling, or a full inference session.
// Independent caller-owned buffers keep allocation and cache ownership explicit.
#[allow(clippy::too_many_arguments)]
pub fn step<S: ModelSource>(
    source: &mut S,
    catalog: &Catalog<'_>,
    layer: usize,
    position: usize,
    state: &mut [f32],
    keys: &mut [f32],
    values: &mut [f32],
    cos: &[f32],
    sin: &[f32],
    work: &mut Workspace<'_>,
) -> Result<(), Error<S::Error>> {
    let config = catalog.config;
    let width = config.embedding_length as usize;
    let heads = config.head_count as usize;
    let kv_heads = config.head_count_kv as usize;
    if heads == 0 || kv_heads == 0 || width == 0 || width % heads != 0 || heads % kv_heads != 0 {
        return Err(Error::InvalidDimensions);
    }
    let head_width = width / heads;
    if head_width % 2 != 0 {
        return Err(Error::InvalidDimensions);
    }
    let kv_width = head_width
        .checked_mul(kv_heads)
        .ok_or(Error::InvalidDimensions)?;
    let tokens = position.checked_add(1).ok_or(Error::InvalidDimensions)?;
    let cache_len = tokens
        .checked_mul(kv_width)
        .ok_or(Error::InvalidDimensions)?;
    let feed = config.feed_forward_length as usize;
    if layer >= config.block_count as usize
        || tokens > config.context_length as usize
        || state.len() != width
        || keys.len() < cache_len
        || values.len() < cache_len
        || cos.len() != head_width / 2
        || sin.len() != head_width / 2
        || work.norm_weights.len() != width
        || work.normalized.len() != width
        || work.query.len() != width
        || work.key.len() != kv_width
        || work.value.len() != kv_width
        || work.attention.len() != width
        || work.projection.len() != width
        || work.gate.len() != feed
        || work.up.len() != feed
        || work.scores.len() < tokens
        || work.probabilities.len() < tokens
    {
        return Err(Error::InvalidDimensions);
    }

    let norm = layer_tensor(catalog, layer, "attn_norm.weight")?;
    let q = layer_tensor(catalog, layer, "attn_q.weight")?;
    let k = layer_tensor(catalog, layer, "attn_k.weight")?;
    let v = layer_tensor(catalog, layer, "attn_v.weight")?;
    let output = layer_tensor(catalog, layer, "attn_output.weight")?;
    let ffn_norm = layer_tensor(catalog, layer, "ffn_norm.weight")?;
    let gate = layer_tensor(catalog, layer, "ffn_gate.weight")?;
    let up = layer_tensor(catalog, layer, "ffn_up.weight")?;
    let down = layer_tensor(catalog, layer, "ffn_down.weight")?;
    let offset = catalog.data_offset;
    read_norm_tensor(
        source,
        offset,
        &norm,
        work.norm_weights,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    rms_norm(
        state,
        work.norm_weights,
        config.rms_epsilon,
        work.normalized,
    )
    .map_err(Error::Compute)?;
    matvec_tensor(
        source,
        offset,
        &q,
        work.normalized,
        work.query,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    matvec_tensor(
        source,
        offset,
        &k,
        work.normalized,
        work.key,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    matvec_tensor(
        source,
        offset,
        &v,
        work.normalized,
        work.value,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    rotate_heads(work.query, head_width, cos, sin).map_err(Error::Compute)?;
    rotate_heads(work.key, head_width, cos, sin).map_err(Error::Compute)?;
    keys[position * kv_width..cache_len].copy_from_slice(work.key);
    values[position * kv_width..cache_len].copy_from_slice(work.value);
    grouped_attention(
        work.query,
        &keys[..cache_len],
        &values[..cache_len],
        heads,
        kv_heads,
        head_width,
        work.scores,
        work.probabilities,
        work.attention,
    )
    .map_err(Error::Compute)?;
    matvec_tensor(
        source,
        offset,
        &output,
        work.attention,
        work.projection,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    add_residual(state, work.projection)?;
    read_norm_tensor(
        source,
        offset,
        &ffn_norm,
        work.norm_weights,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    rms_norm(
        state,
        work.norm_weights,
        config.rms_epsilon,
        work.normalized,
    )
    .map_err(Error::Compute)?;
    matvec_tensor(
        source,
        offset,
        &gate,
        work.normalized,
        work.gate,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    matvec_tensor(
        source,
        offset,
        &up,
        work.normalized,
        work.up,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    // Reuse normalized as the MLP output only when it is large enough; feed width
    // is not generally equal to embedding width, so reuse the gate buffer instead.
    for i in 0..feed {
        let g = work.gate[i];
        silu_product(
            core::slice::from_ref(&g),
            &work.up[i..i + 1],
            &mut work.gate[i..i + 1],
        )
        .map_err(Error::Compute)?;
    }
    matvec_tensor(
        source,
        offset,
        &down,
        work.gate,
        work.projection,
        work.tensor_scratch,
    )
    .map_err(Error::Tensor)?;
    add_residual(state, work.projection)
}
