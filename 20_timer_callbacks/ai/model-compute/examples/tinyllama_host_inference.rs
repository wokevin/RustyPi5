// SPDX-License-Identifier: MIT OR Apache-2.0

//! Run the bounded inference primitives against a local TinyLlama GGUF on the host.

use model_compute::{
    llama_decoder::Decoder,
    llama_layer::Workspace,
    llama_tensor_catalog::{self, TensorSlot},
    sentencepiece::{
        BpeMerge, Tokenizer, TrieEdge, TrieNode, VocabularyEntry, VocabularySlot, VocabularyStorage,
    },
    tinyllama_merge_table, ModelSource,
};

struct ModelBytes {
    bytes: Vec<u8>,
    position: usize,
}

impl model_format::Source for ModelBytes {
    type Error = &'static str;

    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        let end = self
            .position
            .checked_add(out.len())
            .ok_or("model offset overflow")?;
        out.copy_from_slice(
            self.bytes
                .get(self.position..end)
                .ok_or("model truncated")?,
        );
        self.position = end;
        Ok(())
    }
}

impl ModelSource for ModelBytes {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        let start = usize::try_from(offset).map_err(|_| "model offset overflow")?;
        let end = start
            .checked_add(out.len())
            .ok_or("model offset overflow")?;
        out.copy_from_slice(self.bytes.get(start..end).ok_or("model truncated")?);
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os();
    let program = args.next().unwrap_or_default();
    let (path, merge_path, prompt, max_new) = match (
        args.next(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) {
        (Some(path), Some(merge_path), Some(prompt), Some(max_new), None) => {
            (path, merge_path, prompt, max_new)
        }
        _ => {
            return Err(format!(
                "Usage: {} <model.gguf> <merges.bin> <prompt> <max-new-tokens>",
                program.to_string_lossy()
            )
            .into())
        }
    };
    let prompt = prompt.into_string().map_err(|_| "prompt is not UTF-8")?;
    let max_new: usize = max_new
        .into_string()
        .map_err(|_| "token count is not UTF-8")?
        .parse()?;
    if max_new == 0 || max_new > 128 {
        return Err("max-new-tokens must be between 1 and 128".into());
    }
    let mut source = ModelBytes {
        bytes: std::fs::read(path)?,
        position: 0,
    };
    let mut slots = vec![TensorSlot::default(); 2048];
    let mut layers = vec![0; 1024];
    let catalog = llama_tensor_catalog::inspect(&mut source, &mut slots, &mut layers)
        .map_err(|error| format!("model inventory: {error:?}"))?;
    let config = catalog.config;
    let vocab_size = config.vocabulary_size as usize;
    let mut vocab_slots = vec![VocabularySlot::default(); vocab_size];
    let mut vocab_text = vec![0; 4 * 1024 * 1024];
    let mut storage = VocabularyStorage::new(&mut vocab_slots, &mut vocab_text);
    storage
        .load(&mut source)
        .map_err(|error| format!("vocabulary: {error:?}"))?;
    let mut entries = vec![
        VocabularyEntry {
            text: "",
            score: 0.0,
            token_type: 0
        };
        vocab_size
    ];
    let entries = storage
        .fill_entries(&mut entries)
        .map_err(|error| format!("vocabulary entries: {error:?}"))?;
    let merge_bytes = std::fs::read(merge_path)?;
    let max_merges = merge_bytes.len() / 12;
    let mut merge_storage = vec![BpeMerge::default(); max_merges];
    let mut seen_ranks = vec![false; max_merges];
    let merges =
        tinyllama_merge_table::load(&merge_bytes, entries, &mut merge_storage, &mut seen_ranks)
            .map_err(|error| format!("BPE merge table: {error:?}"))?;
    let trie_capacity = 1 + entries.iter().map(|entry| entry.text.len()).sum::<usize>();
    let mut nodes = vec![TrieNode::default(); trie_capacity];
    let mut edges = vec![TrieEdge::default(); trie_capacity - 1];
    let tokenizer = Tokenizer::new(entries, &mut nodes, &mut edges)
        .map_err(|error| format!("tokenizer: {error:?}"))?;
    let scratch_len = prompt
        .len()
        .checked_mul(3)
        .and_then(|n| n.checked_add(64))
        .ok_or("prompt too long")?;
    let mut normalized = vec![0; scratch_len];
    let mut previous = vec![0; scratch_len + 1];
    let mut back_tokens = vec![0; scratch_len + 1];
    let mut prompt_tokens = vec![0; scratch_len + 4];
    let prompt_count = tokenizer
        .encode_tinyllama_chat(
            &prompt,
            merges,
            &mut normalized,
            &mut previous,
            &mut back_tokens,
            &mut prompt_tokens,
        )
        .map_err(|error| format!("prompt tokenization: {error:?}"))?;
    eprintln!("Prompt tokens: {:?}", &prompt_tokens[..prompt_count]);
    let context = prompt_count
        .checked_add(max_new)
        .ok_or("context overflow")?;
    if context > config.context_length as usize {
        return Err("prompt exceeds model context".into());
    }
    let width = config.embedding_length as usize;
    let head_width = width / config.head_count as usize;
    let kv_width = head_width * config.head_count_kv as usize;
    let feed = config.feed_forward_length as usize;
    let cache_len = config.block_count as usize * context * kv_width;
    let mut keys = vec![0.0; cache_len];
    let mut values = vec![0.0; cache_len];
    let mut decoder = Decoder::new(&mut source, &catalog, &mut keys, &mut values, context)
        .map_err(|error| format!("decoder: {error:?}"))?;
    let mut norm_weights = vec![0.0; width];
    let mut normalized_vector = vec![0.0; width];
    let mut query = vec![0.0; width];
    let mut key = vec![0.0; kv_width];
    let mut value = vec![0.0; kv_width];
    let mut attention = vec![0.0; width];
    let mut projection = vec![0.0; width];
    let mut gate = vec![0.0; feed];
    let mut up = vec![0.0; feed];
    let mut attention_scores = vec![0.0; context];
    let mut probabilities = vec![0.0; context];
    let mut tensor_scratch = vec![0; width.max(feed) * 4];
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
        scores: &mut attention_scores,
        probabilities: &mut probabilities,
        tensor_scratch: &mut tensor_scratch,
    };
    let mut output_tokens = vec![0; max_new];
    let mut cos = vec![0.0; head_width / 2];
    let mut sin = vec![0.0; head_width / 2];
    let mut state = vec![0.0; width];
    let mut logits = vec![0.0; vocab_size];
    let generated = decoder
        .generate_greedy(
            &prompt_tokens[..prompt_count],
            tokenizer.token_id("</s>"),
            max_new,
            &mut output_tokens,
            &mut cos,
            &mut sin,
            &mut state,
            &mut logits,
            &mut work,
        )
        .map_err(|error| format!("generation: {error:?}"))?;
    let mut output = vec![0; max_new * 1024];
    let used = tokenizer
        .decode(&output_tokens[..generated], &mut output)
        .map_err(|error| format!("decode: {error:?}"))?;
    println!("{}", std::str::from_utf8(&output[..used])?);
    Ok(())
}
