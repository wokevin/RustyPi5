// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sequential, caller-buffered Llama token decoding.

use crate::{
    llama_layer::{self, Workspace},
    llama_operations::rope_factors,
    llama_tensor_catalog::Catalog,
    matvec_tensor, read_norm_tensor, read_token_embedding, rms_norm, ModelSource, TensorError,
};

/// Errors from sequence setup or token evaluation.
#[derive(Debug, PartialEq)]
pub enum Error<E> {
    /// A dimension, token, position, or buffer is outside its supported range.
    InvalidDimensions,
    /// A previous evaluation failed; reset the session before trying again.
    ResetRequired,
    /// The caller stopped generation between evaluated tokens.
    Cancelled,
    /// A required tensor is absent from the model catalog.
    MissingTensor,
    /// Embedding, output normalization, or output projection failed.
    Tensor(TensorError<E>),
    /// A transformer layer failed; discard its partial result.
    Layer(llama_layer::Error<E>),
    /// The output normalization failed.
    Compute(crate::Error),
}

/// One model sequence with caller-owned, layer-major key and value caches.
///
/// This does not tokenize, create rotary factors, select a token, or decode text.
/// The catalog and source must refer to the same stable GGUF bytes throughout
/// the session. Workspace and result buffers passed to each call are temporary.
pub struct Decoder<'a, 'catalog, S: ModelSource> {
    source: &'a mut S,
    catalog: &'a Catalog<'catalog>,
    keys: &'a mut [f32],
    values: &'a mut [f32],
    context: usize,
    layer_cache: usize,
    position: usize,
    valid: bool,
}

impl<'a, 'catalog, S: ModelSource> Decoder<'a, 'catalog, S> {
    /// Create a sequence using `context` cache positions per transformer layer.
    ///
    /// Each cache requires `block_count * context * kv_width` floats, where
    /// `kv_width = embedding_length / head_count * head_count_kv`. The model's
    /// declared context length is an upper bound; initial cache data is ignored.
    pub fn new(
        source: &'a mut S,
        catalog: &'a Catalog<'catalog>,
        keys: &'a mut [f32],
        values: &'a mut [f32],
        context: usize,
    ) -> Result<Self, Error<S::Error>> {
        let config = catalog.config;
        let width = config.embedding_length as usize;
        let heads = config.head_count as usize;
        let kv_heads = config.head_count_kv as usize;
        if width == 0
            || heads == 0
            || kv_heads == 0
            || width % heads != 0
            || heads % kv_heads != 0
            || (width / heads) % 2 != 0
            || config.block_count == 0
            || config.vocabulary_size == 0
            || context == 0
            || context > config.context_length as usize
        {
            return Err(Error::InvalidDimensions);
        }
        let layer_cache = (width / heads)
            .checked_mul(kv_heads)
            .and_then(|kv_width| kv_width.checked_mul(context))
            .ok_or(Error::InvalidDimensions)?;
        let total = layer_cache
            .checked_mul(config.block_count as usize)
            .ok_or(Error::InvalidDimensions)?;
        if keys.len() < total || values.len() < total {
            return Err(Error::InvalidDimensions);
        }
        Ok(Self {
            source,
            catalog,
            keys,
            values,
            context,
            layer_cache,
            position: 0,
            valid: true,
        })
    }

    /// Number of successfully evaluated input tokens in this sequence.
    pub fn position(&self) -> usize {
        self.position
    }

    /// Generate up to `max_new_tokens` tokens using greedy next-token selection.
    ///
    /// `prompt` is evaluated after any tokens already in this decoder sequence.
    /// `cos` and `sin` need `head_width / 2` elements; `state` and `logits` need
    /// the model embedding and vocabulary lengths. On failure, the decoder may
    /// require reset, and `output_tokens` may contain a generated prefix.
    // Independent caller-owned buffers preserve the allocation-free decoder API.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_greedy(
        &mut self,
        prompt: &[u32],
        end_token: Option<u32>,
        max_new_tokens: usize,
        output_tokens: &mut [u32],
        cos: &mut [f32],
        sin: &mut [f32],
        state: &mut [f32],
        logits: &mut [f32],
        work: &mut Workspace<'_>,
    ) -> Result<usize, Error<S::Error>> {
        self.generate_greedy_observed(
            prompt,
            end_token,
            max_new_tokens,
            output_tokens,
            cos,
            sin,
            state,
            logits,
            work,
            |_, _| true,
        )
    }

    /// Generate with progress callbacks during token evaluation and after output tokens.
    ///
    /// The callback receives the number of completed prompt tokens and the
    /// generated token prefix. Returning false cancels between layers or tokens;
    /// cancellation during a token poisons the decoder until reset.
    // Matches generate_greedy's caller-buffered contract, with an observer.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_greedy_observed<F>(
        &mut self,
        prompt: &[u32],
        end_token: Option<u32>,
        max_new_tokens: usize,
        output_tokens: &mut [u32],
        cos: &mut [f32],
        sin: &mut [f32],
        state: &mut [f32],
        logits: &mut [f32],
        work: &mut Workspace<'_>,
        mut observe: F,
    ) -> Result<usize, Error<S::Error>>
    where
        F: FnMut(usize, &[u32]) -> bool,
    {
        let config = self.catalog.config;
        let heads = config.head_count as usize;
        if prompt.is_empty()
            || max_new_tokens == 0
            || max_new_tokens > output_tokens.len()
            || heads == 0
            || config.embedding_length as usize % heads != 0
            || prompt.iter().any(|token| *token >= config.vocabulary_size)
            || end_token.map_or(false, |token| token >= config.vocabulary_size)
            || state.len() != config.embedding_length as usize
            || logits.len() != config.vocabulary_size as usize
        {
            return Err(Error::InvalidDimensions);
        }
        if !self.valid {
            return Err(Error::ResetRequired);
        }
        let head_width = config.embedding_length as usize / heads;
        if cos.len() != head_width / 2 || sin.len() != cos.len() {
            return Err(Error::InvalidDimensions);
        }
        let required_position = self
            .position
            .checked_add(prompt.len())
            .and_then(|position| position.checked_add(max_new_tokens - 1))
            .ok_or(Error::InvalidDimensions)?;
        if required_position > self.context {
            return Err(Error::InvalidDimensions);
        }

        for (index, &token) in prompt.iter().enumerate() {
            rope_factors(
                self.position,
                head_width,
                config.rope_frequency_base,
                cos,
                sin,
            )
            .map_err(Error::Compute)?;
            let token_logits = if index + 1 == prompt.len() {
                Some(&mut *logits)
            } else {
                None
            };
            self.evaluate_token(token, cos, sin, state, token_logits, work, &mut || {
                observe(index, &[])
            })?;
            if !observe(index + 1, &[]) {
                return Err(Error::Cancelled);
            }
        }

        let mut generated = 0;
        while generated < max_new_tokens {
            let mut next = 0usize;
            for index in 1..logits.len() {
                if logits[index] > logits[next] {
                    next = index;
                }
            }
            let token = next as u32;
            if Some(token) == end_token {
                break;
            }
            output_tokens[generated] = token;
            generated += 1;
            if !observe(prompt.len(), &output_tokens[..generated]) {
                return Err(Error::Cancelled);
            }
            if generated < max_new_tokens {
                rope_factors(
                    self.position,
                    head_width,
                    config.rope_frequency_base,
                    cos,
                    sin,
                )
                .map_err(Error::Compute)?;
                self.evaluate_token(token, cos, sin, state, Some(logits), work, &mut || {
                    observe(prompt.len(), &output_tokens[..generated])
                })?;
            }
        }
        Ok(generated)
    }

    /// Start a fresh sequence. Existing cache bytes are not securely erased.
    pub fn reset(&mut self) {
        self.position = 0;
        self.valid = true;
    }

    /// Evaluate one input token, producing logits for the next token.
    ///
    /// `state` holds one embedding-width vector; `logits` has exactly one value
    /// per vocabulary token. `cos` and `sin` are RoPE factors for the current
    /// sequence position, supplied according to the particular model's RoPE
    /// configuration. `work` must meet the requirements of [`llama_layer::step`].
    ///
    /// On any failure, state, logits, work, and caches may contain partial data.
    /// The decoder is poisoned until [`Self::reset`], so a partial layer cannot
    /// be mistaken for a valid cached sequence.
    pub fn evaluate(
        &mut self,
        token: u32,
        cos: &[f32],
        sin: &[f32],
        state: &mut [f32],
        logits: &mut [f32],
        work: &mut Workspace<'_>,
    ) -> Result<(), Error<S::Error>> {
        self.evaluate_token(token, cos, sin, state, Some(logits), work, &mut || true)
    }

    // Preserves the public decoder's independent caller-owned buffer contract.
    #[allow(clippy::too_many_arguments)]
    fn evaluate_token(
        &mut self,
        token: u32,
        cos: &[f32],
        sin: &[f32],
        state: &mut [f32],
        logits: Option<&mut [f32]>,
        work: &mut Workspace<'_>,
        observe_layer: &mut dyn FnMut() -> bool,
    ) -> Result<(), Error<S::Error>> {
        if !self.valid {
            return Err(Error::ResetRequired);
        }
        self.valid = false;
        let result = self.evaluate_inner(token, cos, sin, state, logits, work, observe_layer);
        if result.is_ok() {
            self.position += 1;
            self.valid = true;
        }
        result
    }

    // Uses the same buffers as evaluate_token while isolating its failure state.
    #[allow(clippy::too_many_arguments)]
    fn evaluate_inner(
        &mut self,
        token: u32,
        cos: &[f32],
        sin: &[f32],
        state: &mut [f32],
        logits: Option<&mut [f32]>,
        work: &mut Workspace<'_>,
        observe_layer: &mut dyn FnMut() -> bool,
    ) -> Result<(), Error<S::Error>> {
        let config = self.catalog.config;
        if self.position >= self.context
            || token >= config.vocabulary_size
            || state.len() != config.embedding_length as usize
            || logits.as_ref().map_or(false, |values| {
                values.len() != config.vocabulary_size as usize
            })
        {
            return Err(Error::InvalidDimensions);
        }
        let embeddings = self
            .catalog
            .find("token_embd.weight")
            .ok_or(Error::MissingTensor)?;
        let offset = self.catalog.data_offset;
        read_token_embedding(
            self.source,
            offset,
            &embeddings,
            token as u64,
            state,
            work.tensor_scratch,
        )
        .map_err(Error::Tensor)?;
        for layer in 0..config.block_count as usize {
            let start = layer * self.layer_cache;
            let end = start + self.layer_cache;
            llama_layer::step(
                self.source,
                self.catalog,
                layer,
                self.position,
                state,
                &mut self.keys[start..end],
                &mut self.values[start..end],
                cos,
                sin,
                work,
            )
            .map_err(Error::Layer)?;
            if !observe_layer() {
                return Err(Error::Cancelled);
            }
        }
        let logits = match logits {
            Some(logits) => logits,
            None => return Ok(()),
        };
        let output_norm = self
            .catalog
            .find("output_norm.weight")
            .ok_or(Error::MissingTensor)?;
        let output = self.catalog.find("output.weight");
        let output = output.as_ref().unwrap_or(&embeddings);
        read_norm_tensor(
            self.source,
            offset,
            &output_norm,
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
            self.source,
            offset,
            output,
            work.normalized,
            logits,
            work.tensor_scratch,
        )
        .map_err(Error::Tensor)?;
        if logits.iter().any(|value| !value.is_finite()) {
            return Err(Error::Compute(crate::Error::NonFiniteResult));
        }
        Ok(())
    }
}
