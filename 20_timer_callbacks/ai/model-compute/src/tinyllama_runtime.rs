// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded TinyLlama chat inference over a caller-provided model source.

use crate::{
    llama_decoder::Decoder,
    llama_layer::Workspace,
    llama_tensor_catalog::{self, TensorSlot},
    sentencepiece::{
        BpeMerge, Tokenizer, TrieEdge, TrieNode, VocabularyEntry, VocabularySlot, VocabularyStorage,
    },
    tinyllama_merge_table, ModelSource,
};
use alloc::{string::String, vec::Vec};

const MAX_CONTEXT: usize = 512;
const MAX_NEW_TOKENS: usize = 256;
const CODING_CONTEXT: &str = "RustyPi5 is a bare-metal Raspberry Pi OS without Rust std, Linux or Windows APIs. You are its Rust coding assistant. Provide no_std Rust code for programming requests. Do not invent OS APIs. State missing platform interfaces. Request: ";

/// A generated reply and whether generation stopped at its token budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    /// Number of decoded bytes written to the output buffer.
    pub bytes: usize,
    /// The token budget was exhausted; the reply may be incomplete.
    pub token_limit_reached: bool,
}

/// Errors leave the output unspecified; callers must discard it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Request text, token budget, or output storage is outside supported bounds.
    InvalidRequest,
    /// Model dimensions do not match the supported TinyLlama configuration.
    UnsupportedModel,
    /// A runtime buffer could not be allocated.
    OutOfMemory,
    /// Model metadata or tensor inventory could not be validated.
    ModelInventory,
    /// Model vocabulary could not be loaded or materialized.
    Vocabulary,
    /// The tokenizer sidecar could not be validated against the vocabulary.
    MergeTable,
    /// Tokenizer construction or prompt encoding failed.
    Tokenizer,
    /// Prompt and reply budget exceed the supported context length.
    ContextTooLong,
    /// The observer requested cancellation.
    Cancelled,
    /// Decoder setup or transformer evaluation failed.
    Generation,
    /// Generated tokens could not be decoded into the supplied output storage.
    Output,
}

fn buffer<T: Clone>(size: usize, value: T) -> Result<Vec<T>, Error> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(size)
        .map_err(|_| Error::OutOfMemory)?;
    result.resize(size, value);
    Ok(result)
}

/// Generate a single bounded TinyLlama v1 chat reply.
///
/// The model must remain unchanged for the whole call; its sequential source
/// must be positioned at byte zero. The sidecar must contain the matching
/// tokenizer vocabulary and merge ranks. No conversation state is retained.
/// Output bytes may contain a partial UTF-8 sequence if generation stops at the
/// token limit. On any error, discard output. Requests are deliberately bounded
/// to limit memory use; they do not represent the model's full context capacity.
pub fn answer<S>(
    source: &mut S,
    merge_bytes: &[u8],
    prompt: &str,
    max_new: usize,
    output: &mut [u8],
) -> Result<usize, Error>
where
    S: ModelSource + model_format::Source,
{
    answer_observed(source, merge_bytes, prompt, max_new, output, |_, _, _| true)
}

/// Generate a RustyPi5-oriented coding reply without retaining conversation state.
///
/// The project context is guidance, not an isolation boundary or a guarantee that
/// generated code is correct. The caller must review the reply before using it.
pub fn answer_coding_observed<S, F>(
    source: &mut S,
    merge_bytes: &[u8],
    prompt: &str,
    max_new: usize,
    output: &mut [u8],
    observe: F,
) -> Result<Reply, Error>
where
    S: ModelSource + model_format::Source,
    F: FnMut(usize, usize, &[u8]) -> bool,
{
    if prompt.is_empty() || prompt.len() > 512 {
        return Err(Error::InvalidRequest);
    }
    let mut request = String::new();
    request
        .try_reserve_exact(CODING_CONTEXT.len() + prompt.len())
        .map_err(|_| Error::OutOfMemory)?;
    request.push_str(CODING_CONTEXT);
    request.push_str(prompt);
    answer_impl(source, merge_bytes, &request, max_new, output, observe)
}

/// Generate a reply while reporting prompt progress and decoded response prefixes.
///
/// The observer receives completed and total prompt token counts and the current
/// response bytes. Returning false cancels between transformer layers or tokens.
/// On any error the output must be discarded; previously observed bytes may be partial.
pub fn answer_observed<S, F>(
    source: &mut S,
    merge_bytes: &[u8],
    prompt: &str,
    max_new: usize,
    output: &mut [u8],
    observe: F,
) -> Result<usize, Error>
where
    S: ModelSource + model_format::Source,
    F: FnMut(usize, usize, &[u8]) -> bool,
{
    if prompt.len() > 512 {
        return Err(Error::InvalidRequest);
    }
    answer_impl(source, merge_bytes, prompt, max_new, output, observe).map(|reply| reply.bytes)
}

fn answer_impl<S, F>(
    source: &mut S,
    merge_bytes: &[u8],
    prompt: &str,
    max_new: usize,
    output: &mut [u8],
    mut observe: F,
) -> Result<Reply, Error>
where
    S: ModelSource + model_format::Source,
    F: FnMut(usize, usize, &[u8]) -> bool,
{
    if prompt.is_empty()
        || prompt.len() > 512 + CODING_CONTEXT.len()
        || max_new == 0
        || max_new > MAX_NEW_TOKENS
        || output.is_empty()
        || merge_bytes.len() > 2 * 1024 * 1024
    {
        return Err(Error::InvalidRequest);
    }
    let mut slots = buffer(2048, TensorSlot::default())?;
    let mut layers = buffer(1024, 0)?;
    let catalog = llama_tensor_catalog::inspect(source, &mut slots, &mut layers)
        .map_err(|_| Error::ModelInventory)?;
    let config = catalog.config;
    if config.embedding_length != 2048
        || config.block_count != 22
        || config.feed_forward_length != 5632
        || config.head_count != 32
        || config.head_count_kv != 4
        || config.vocabulary_size != 32000
    {
        return Err(Error::UnsupportedModel);
    }
    let vocab_size = config.vocabulary_size as usize;
    let mut vocab_slots = buffer(vocab_size, VocabularySlot::default())?;
    let mut vocab_text = buffer(1024 * 1024, 0)?;
    let mut storage = VocabularyStorage::new(&mut vocab_slots, &mut vocab_text);
    storage.load(source).map_err(|_| Error::Vocabulary)?;
    let empty_entry = VocabularyEntry {
        text: "",
        score: 0.0,
        token_type: 0,
    };
    let mut entries = buffer(vocab_size, empty_entry)?;
    let entries = storage
        .fill_entries(&mut entries)
        .map_err(|_| Error::Vocabulary)?;
    let capacity = merge_bytes.len() / 12;
    let mut merge_storage = buffer(capacity, BpeMerge::default())?;
    let mut seen = buffer(capacity, false)?;
    let merges = tinyllama_merge_table::load(merge_bytes, entries, &mut merge_storage, &mut seen)
        .map_err(|_| Error::MergeTable)?;
    let trie_capacity = entries
        .iter()
        .try_fold(1usize, |total, entry| total.checked_add(entry.text.len()))
        .ok_or(Error::Vocabulary)?;
    let mut nodes = buffer(trie_capacity, TrieNode::default())?;
    let mut edges = buffer(trie_capacity - 1, TrieEdge::default())?;
    let tokenizer =
        Tokenizer::new(entries, &mut nodes, &mut edges).map_err(|_| Error::Tokenizer)?;
    let scratch_len = prompt.len() * 3 + 64;
    let mut normalized = buffer(scratch_len, 0)?;
    let mut previous = buffer(scratch_len + 1, 0)?;
    let mut back_tokens = buffer(scratch_len + 1, 0)?;
    let mut prompt_tokens = buffer(scratch_len + 4, 0)?;
    let count = tokenizer
        .encode_tinyllama_chat(
            prompt,
            merges,
            &mut normalized,
            &mut previous,
            &mut back_tokens,
            &mut prompt_tokens,
        )
        .map_err(|_| Error::Tokenizer)?;
    let context = count.checked_add(max_new).ok_or(Error::ContextTooLong)?;
    if context > MAX_CONTEXT || context > config.context_length as usize {
        return Err(Error::ContextTooLong);
    }
    let width = config.embedding_length as usize;
    let head_width = width / config.head_count as usize;
    let kv_width = head_width * config.head_count_kv as usize;
    let feed = config.feed_forward_length as usize;
    let cache_len = config.block_count as usize * context * kv_width;
    let mut keys = buffer(cache_len, 0.0)?;
    let mut values = buffer(cache_len, 0.0)?;
    let mut decoder = Decoder::new(source, &catalog, &mut keys, &mut values, context)
        .map_err(|_| Error::Generation)?;
    let mut norm_weights = buffer(width, 0.0)?;
    let mut normalized_vector = buffer(width, 0.0)?;
    let mut query = buffer(width, 0.0)?;
    let mut key = buffer(kv_width, 0.0)?;
    let mut value = buffer(kv_width, 0.0)?;
    let mut attention = buffer(width, 0.0)?;
    let mut projection = buffer(width, 0.0)?;
    let mut gate = buffer(feed, 0.0)?;
    let mut up = buffer(feed, 0.0)?;
    let mut scores = buffer(context, 0.0)?;
    let mut probabilities = buffer(context, 0.0)?;
    let mut tensor_scratch = buffer(width.max(feed) * 4, 0)?;
    let mut work = Workspace {
        norm_weights: &mut norm_weights,
        normalized: &mut normalized_vector,
        query: &mut query,
        key: &mut key,
        value: &mut value,
        attention: &mut attention,
        projection: &mut projection,
        gate: &mut gate,
        up: &mut up,
        scores: &mut scores,
        probabilities: &mut probabilities,
        tensor_scratch: &mut tensor_scratch,
    };
    let mut output_tokens = buffer(max_new, 0)?;
    let mut cos = buffer(head_width / 2, 0.0)?;
    let mut sin = buffer(head_width / 2, 0.0)?;
    let mut state = buffer(width, 0.0)?;
    let mut logits = buffer(vocab_size, 0.0)?;
    let mut decode_failed = false;
    let generated = decoder
        .generate_greedy_observed(
            &prompt_tokens[..count],
            tokenizer.token_id("</s>"),
            max_new,
            &mut output_tokens,
            &mut cos,
            &mut sin,
            &mut state,
            &mut logits,
            &mut work,
            |processed, tokens| match tokenizer.decode(tokens, output) {
                Ok(size) => observe(processed, count, &output[..size]),
                Err(_) => {
                    decode_failed = true;
                    false
                }
            },
        )
        .map_err(|error| {
            if decode_failed {
                Error::Output
            } else if matches!(error, crate::llama_decoder::Error::Cancelled) {
                Error::Cancelled
            } else {
                Error::Generation
            }
        })?;
    let bytes = tokenizer
        .decode(&output_tokens[..generated], output)
        .map_err(|_| Error::Output)?;
    Ok(Reply {
        bytes,
        token_limit_reached: generated == max_new,
    })
}
