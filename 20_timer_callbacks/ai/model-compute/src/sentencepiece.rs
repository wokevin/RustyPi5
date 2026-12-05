// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded SentencePiece-style unigram tokenization for preloaded GGUF vocabulary entries.

const UNUSED: u32 = u32::MAX;
const SPACE_MARKER: &[u8] = "▁".as_bytes();

/// One GGUF vocabulary entry; `text` must remain stable while the tokenizer is used.
#[derive(Clone, Copy, Debug)]
pub struct VocabularyEntry<'a> {
    /// UTF-8 token spelling from `tokenizer.ggml.tokens`.
    pub text: &'a str,
    /// Score from `tokenizer.ggml.scores`.
    pub score: f32,
    /// GGML token type from `tokenizer.ggml.token_type`.
    pub token_type: i32,
}

/// One caller-owned slot used while streaming a GGUF vocabulary.
#[derive(Clone, Copy, Debug, Default)]
pub struct VocabularySlot {
    text_start: usize,
    text_len: usize,
    score: f32,
    token_type: i32,
    fields: u8,
}

/// Caller-owned storage for a bounded, streamed vocabulary.
pub struct VocabularyStorage<'a> {
    slots: &'a mut [VocabularySlot],
    text: &'a mut [u8],
    count: usize,
}

/// Failure while loading a streamed GGUF vocabulary.
#[derive(Debug, PartialEq)]
pub enum VocabularyLoadError<E> {
    /// GGUF parsing failed; any partially loaded vocabulary is unavailable.
    Format(model_format::Error<E>),
    /// There are not enough caller-owned slots for all token IDs.
    SlotsTooSmall,
    /// The caller-owned byte arena cannot hold all token strings.
    TextTooSmall,
    /// A token, score, or token type is invalid or missing.
    InvalidVocabulary,
}

/// Failure while materializing entries for tokenizer construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntriesError {
    /// No complete vocabulary has been loaded.
    NotLoaded,
    /// The output slice cannot hold all entries.
    OutputTooSmall,
}

/// Caller-owned storage for a byte trie.
#[derive(Clone, Copy, Debug, Default)]
pub struct TrieNode {
    first_edge: u32,
    token_id: u32,
}

/// Caller-owned storage for one trie transition.
#[derive(Clone, Copy, Debug, Default)]
pub struct TrieEdge {
    byte: u8,
    next_node: u32,
    next_edge: u32,
}

/// Tokenizer construction or encoding failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Vocabulary IDs or workspace lengths exceed the supported 32-bit bound.
    LimitExceeded,
    /// A vocabulary token is empty or has a non-finite score.
    InvalidVocabulary,
    /// Trie node or edge storage is too small.
    TrieTooSmall,
    /// Normalized input, dynamic-programming, or output storage is too small.
    ScratchTooSmall,
    /// No vocabulary segmentation covers all normalized input bytes.
    NoSegmentation,
    /// A finite token score sum overflowed to a non-finite value.
    ScoreOverflow,
}

/// SentencePiece-style unigram tokenizer with caller-supplied fixed storage.
///
/// Normalization prepends the SentencePiece `▁` marker and replaces ASCII spaces
/// with that marker. It does not implement Unicode normalization, control-symbol
/// handling, or byte fallback. Only Normal, Unknown, and UserDefined token types
/// (1, 2, and 4) are inserted; special control and byte tokens are excluded.
pub struct Tokenizer<'v, 'w> {
    vocabulary: &'v [VocabularyEntry<'v>],
    nodes: &'w mut [TrieNode],
    edges: &'w mut [TrieEdge],
    node_count: usize,
    edge_count: usize,
}

impl<'a> VocabularyStorage<'a> {
    /// Create an empty loader over fixed slot and token-text buffers.
    pub fn new(slots: &'a mut [VocabularySlot], text: &'a mut [u8]) -> Self {
        Self {
            slots,
            text,
            count: 0,
        }
    }

    /// Stream and validate all tokenizer arrays into caller-owned memory.
    ///
    /// On any failure, the storage is marked unloaded. The text buffer is not
    /// cleared, but no partial entries can be materialized through this API.
    pub fn load<S: model_format::Source>(
        &mut self,
        source: &mut S,
    ) -> Result<model_format::Metadata, VocabularyLoadError<S::Error>> {
        self.count = 0;
        self.slots.fill(VocabularySlot::default());
        let mut text_used = 0usize;
        let mut count = 0usize;
        let mut slots_too_small = false;
        let mut text_too_small = false;
        let mut invalid = false;
        let parsed = model_format::inspect_tokenizer(source, |entry| {
            let id = match entry {
                model_format::TokenizerEntry::Token(id, _)
                | model_format::TokenizerEntry::Score(id, _)
                | model_format::TokenizerEntry::TokenType(id, _) => id as usize,
            };
            count = count.max(id.saturating_add(1));
            if id >= self.slots.len() {
                slots_too_small = true;
                return;
            }
            let slot = &mut self.slots[id];
            match entry {
                model_format::TokenizerEntry::Token(_, token) => {
                    if slot.fields & 1 != 0 || token.is_empty() {
                        invalid = true;
                        return;
                    }
                    let Some(end) = text_used.checked_add(token.len()) else {
                        text_too_small = true;
                        return;
                    };
                    if end > self.text.len() {
                        text_too_small = true;
                        return;
                    }
                    self.text[text_used..end].copy_from_slice(token.as_bytes());
                    slot.text_start = text_used;
                    slot.text_len = token.len();
                    slot.fields |= 1;
                    text_used = end;
                }
                model_format::TokenizerEntry::Score(_, score) => {
                    if slot.fields & 2 != 0 || !score.is_finite() {
                        invalid = true;
                        return;
                    }
                    slot.score = score;
                    slot.fields |= 2;
                }
                model_format::TokenizerEntry::TokenType(_, token_type) => {
                    if slot.fields & 4 != 0 || !(1..=6).contains(&token_type) {
                        invalid = true;
                        return;
                    }
                    slot.token_type = token_type;
                    slot.fields |= 4;
                }
            }
        });
        let metadata = match parsed {
            Ok(metadata) => metadata,
            Err(error) => return Err(VocabularyLoadError::Format(error)),
        };
        if slots_too_small {
            return Err(VocabularyLoadError::SlotsTooSmall);
        }
        if text_too_small {
            return Err(VocabularyLoadError::TextTooSmall);
        }
        if invalid || count == 0 || self.slots[..count].iter().any(|slot| slot.fields != 7) {
            return Err(VocabularyLoadError::InvalidVocabulary);
        }
        self.count = count;
        Ok(metadata)
    }

    /// Materialize token entries whose strings borrow this storage's text arena.
    pub fn fill_entries<'b>(
        &'b self,
        output: &'b mut [VocabularyEntry<'b>],
    ) -> Result<&'b [VocabularyEntry<'b>], EntriesError> {
        if self.count == 0 {
            return Err(EntriesError::NotLoaded);
        }
        if output.len() < self.count {
            return Err(EntriesError::OutputTooSmall);
        }
        let text: &'b [u8] = self.text;
        for (index, slot) in self.slots[..self.count].iter().enumerate() {
            let token =
                core::str::from_utf8(&text[slot.text_start..slot.text_start + slot.text_len])
                    .map_err(|_| EntriesError::NotLoaded)?;
            output[index] = VocabularyEntry {
                text: token,
                score: slot.score,
                token_type: slot.token_type,
            };
        }
        Ok(&output[..self.count])
    }
}

impl<'v, 'w> Tokenizer<'v, 'w> {
    /// Build a token trie in caller-provided arrays. Entries retain their slice index as token ID.
    pub fn new(
        vocabulary: &'v [VocabularyEntry<'v>],
        nodes: &'w mut [TrieNode],
        edges: &'w mut [TrieEdge],
    ) -> Result<Self, Error> {
        if vocabulary.len() >= UNUSED as usize || nodes.is_empty() {
            return Err(Error::LimitExceeded);
        }
        nodes[0] = TrieNode {
            first_edge: UNUSED,
            token_id: UNUSED,
        };
        let mut tokenizer = Self {
            vocabulary,
            nodes,
            edges,
            node_count: 1,
            edge_count: 0,
        };
        for (token_id, entry) in vocabulary.iter().enumerate() {
            if entry.text.is_empty() || !entry.score.is_finite() {
                return Err(Error::InvalidVocabulary);
            }
            if !matches!(entry.token_type, 1 | 2 | 4) {
                continue;
            }
            let mut node = 0usize;
            for &byte in entry.text.as_bytes() {
                node = tokenizer.child(node, byte)?;
            }
            let terminal = &mut tokenizer.nodes[node];
            if terminal.token_id == UNUSED
                || entry.score > tokenizer.vocabulary[terminal.token_id as usize].score
            {
                terminal.token_id = token_id as u32;
            }
        }
        Ok(tokenizer)
    }

    fn child(&mut self, node: usize, byte: u8) -> Result<usize, Error> {
        let mut edge = self.nodes[node].first_edge;
        while edge != UNUSED {
            let current = &self.edges[edge as usize];
            if current.byte == byte {
                return Ok(current.next_node as usize);
            }
            edge = current.next_edge;
        }
        if self.node_count >= self.nodes.len() || self.edge_count >= self.edges.len() {
            return Err(Error::TrieTooSmall);
        }
        let next_node = self.node_count;
        let next_edge = self.edge_count;
        self.node_count += 1;
        self.edge_count += 1;
        self.nodes[next_node] = TrieNode {
            first_edge: UNUSED,
            token_id: UNUSED,
        };
        self.edges[next_edge] = TrieEdge {
            byte,
            next_node: next_node as u32,
            next_edge: self.nodes[node].first_edge,
        };
        self.nodes[node].first_edge = next_edge as u32;
        Ok(next_node)
    }

    /// Encode UTF-8 input into token IDs using maximum-score unigram segmentation.
    ///
    /// `normalized` needs `3 + input.len() + 2 * spaces` bytes. `scores`,
    /// `previous`, and `back_tokens` each need one slot per normalized byte plus
    /// one. Output is unchanged on any error; scratch buffers may be modified.
    /// Empty input produces no tokens.
    pub fn encode(
        &self,
        input: &str,
        normalized: &mut [u8],
        scores: &mut [f32],
        previous: &mut [u32],
        back_tokens: &mut [u32],
        output: &mut [u32],
    ) -> Result<usize, Error> {
        if input.is_empty() {
            return Ok(0);
        }
        let spaces = input
            .as_bytes()
            .iter()
            .filter(|byte| **byte == b' ')
            .count();
        let length = 3usize
            .checked_add(input.len())
            .and_then(|n| n.checked_add(spaces.checked_mul(2)?))
            .ok_or(Error::LimitExceeded)?;
        let states = length.checked_add(1).ok_or(Error::LimitExceeded)?;
        if length > u32::MAX as usize {
            return Err(Error::LimitExceeded);
        }
        if normalized.len() < length
            || scores.len() < states
            || previous.len() < states
            || back_tokens.len() < states
        {
            return Err(Error::ScratchTooSmall);
        }
        normalized[..3].copy_from_slice(SPACE_MARKER);
        let mut position = 3;
        for &byte in input.as_bytes() {
            if byte == b' ' {
                normalized[position..position + 3].copy_from_slice(SPACE_MARKER);
                position += 3;
            } else {
                normalized[position] = byte;
                position += 1;
            }
        }

        scores[..states].fill(f32::NEG_INFINITY);
        previous[..states].fill(UNUSED);
        back_tokens[..states].fill(UNUSED);
        scores[0] = 0.0;
        for start in 0..length {
            if !scores[start].is_finite() {
                continue;
            }
            let mut node = 0usize;
            for end in start..length {
                let mut edge = self.nodes[node].first_edge;
                while edge != UNUSED && self.edges[edge as usize].byte != normalized[end] {
                    edge = self.edges[edge as usize].next_edge;
                }
                if edge == UNUSED {
                    break;
                }
                node = self.edges[edge as usize].next_node as usize;
                let token_id = self.nodes[node].token_id;
                if token_id != UNUSED {
                    let candidate = scores[start] + self.vocabulary[token_id as usize].score;
                    if !candidate.is_finite() {
                        return Err(Error::ScoreOverflow);
                    }
                    if candidate > scores[end + 1] {
                        scores[end + 1] = candidate;
                        previous[end + 1] = start as u32;
                        back_tokens[end + 1] = token_id;
                    }
                }
            }
        }
        if !scores[length].is_finite() {
            return Err(Error::NoSegmentation);
        }
        let mut count = 0usize;
        let mut end = length;
        while end != 0 {
            let start = previous[end];
            if start == UNUSED || start as usize >= end {
                return Err(Error::NoSegmentation);
            }
            count += 1;
            if count > output.len() {
                return Err(Error::ScratchTooSmall);
            }
            end = start as usize;
        }
        end = length;
        for index in (0..count).rev() {
            output[index] = back_tokens[end];
            end = previous[end] as usize;
        }
        Ok(count)
    }
}
