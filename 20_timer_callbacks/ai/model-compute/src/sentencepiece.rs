// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded SentencePiece-style unigram tokenization for preloaded GGUF vocabulary entries.

const UNUSED: u32 = u32::MAX;
const SPACE_MARKER: &[u8] = "▁".as_bytes();

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn byte_fallback(piece: &str) -> Option<u8> {
    let bytes = piece.as_bytes();
    if bytes.len() != 6 || &bytes[..3] != b"<0x" || bytes[5] != b'>' {
        return None;
    }
    Some((hex_digit(bytes[3])? << 4) | hex_digit(bytes[4])?)
}

fn decoded_piece_len(piece: &str) -> usize {
    let bytes = piece.as_bytes();
    let mut index = 0;
    let mut length = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(SPACE_MARKER) {
            index += SPACE_MARKER.len();
        } else {
            index += 1;
        }
        length += 1;
    }
    length
}

fn decode_piece(piece: &str, output: &mut [u8]) -> usize {
    let bytes = piece.as_bytes();
    let mut index = 0;
    let mut used = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(SPACE_MARKER) {
            output[used] = b' ';
            index += SPACE_MARKER.len();
        } else {
            output[used] = bytes[index];
            index += 1;
        }
        used += 1;
    }
    used
}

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

/// One BPE merge from the matching tokenizer, sorted by `(left, right)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BpeMerge {
    /// Vocabulary ID of the left token.
    pub left: u32,
    /// Vocabulary ID of the right token.
    pub right: u32,
    /// Merge priority; lower ranks are applied first.
    pub rank: u32,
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
    /// A required model-specific special token is absent.
    SpecialTokenMissing,
    /// The prompt contains a model control-token spelling.
    SpecialTokenInPrompt,
    /// BPE merges are empty, unsorted, duplicated, or refer to invalid token IDs.
    InvalidMerges,
    /// A finite token score sum overflowed to a non-finite value.
    ScoreOverflow,
}

/// Caller-buffered SentencePiece-style tokenizer.
///
/// The general `encode` methods use unigram scoring and do not implement byte
/// fallback. The TinyLlama chat method uses an explicit BPE merge table and byte
/// fallback. Both replace ASCII spaces with `▁` and do not normalize Unicode.
/// Only Normal, Unknown, and UserDefined token types are inserted into the trie.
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

    /// Find a token ID by its exact vocabulary spelling, including control tokens.
    pub fn token_id(&self, piece: &str) -> Option<u32> {
        self.vocabulary
            .iter()
            .position(|entry| entry.text == piece)
            .map(|index| index as u32)
    }

    /// Encode UTF-8 input with SentencePiece's leading space marker.
    pub fn encode(
        &self,
        input: &str,
        normalized: &mut [u8],
        scores: &mut [f32],
        previous: &mut [u32],
        back_tokens: &mut [u32],
        output: &mut [u32],
    ) -> Result<usize, Error> {
        self.encode_inner(
            input,
            true,
            normalized,
            scores,
            previous,
            back_tokens,
            output,
        )
    }

    /// Encode a text fragment without adding a leading space marker.
    pub fn encode_fragment(
        &self,
        input: &str,
        normalized: &mut [u8],
        scores: &mut [f32],
        previous: &mut [u32],
        back_tokens: &mut [u32],
        output: &mut [u32],
    ) -> Result<usize, Error> {
        self.encode_inner(
            input,
            false,
            normalized,
            scores,
            previous,
            back_tokens,
            output,
        )
    }

    /// Encode one TinyLlama v1 chat message using its explicit BPE merge ranks.
    ///
    /// `merges` must come from the tokenizer matching this exact vocabulary and
    /// be sorted by unique `(left, right)` pairs. The model template is
    /// `<|user|>\n{prompt}</s>\n<|assistant|>`. Each text span following a
    /// special token receives the SentencePiece leading space marker.
    /// `normalized`, `previous` and `back_tokens` must fit the normalized span
    /// in bytes. Embedded control tokens are rejected. On failure output may
    /// contain a partial prefix and scratch may be modified.
    pub fn encode_tinyllama_chat(
        &self,
        prompt: &str,
        merges: &[BpeMerge],
        normalized: &mut [u8],
        previous: &mut [u32],
        back_tokens: &mut [u32],
        output: &mut [u32],
    ) -> Result<usize, Error> {
        if merges.is_empty()
            || merges.iter().any(|entry| {
                entry.left as usize >= self.vocabulary.len()
                    || entry.right as usize >= self.vocabulary.len()
            })
            || merges
                .windows(2)
                .any(|pair| (pair[0].left, pair[0].right) >= (pair[1].left, pair[1].right))
        {
            return Err(Error::InvalidMerges);
        }
        if prompt.contains("<s>") || prompt.contains("</s>") || prompt.contains("<unk>") {
            return Err(Error::SpecialTokenInPrompt);
        }
        if output.len() < 2 {
            return Err(Error::ScratchTooSmall);
        }
        let bos = self.token_id("<s>").ok_or(Error::SpecialTokenMissing)?;
        let eos = self.token_id("</s>").ok_or(Error::SpecialTokenMissing)?;
        output[0] = bos;
        let mut used = 1;
        used += self.encode_bpe(
            &["<|user|>\n", prompt],
            merges,
            normalized,
            previous,
            back_tokens,
            &mut output[used..],
        )?;
        if used == output.len() {
            return Err(Error::ScratchTooSmall);
        }
        output[used] = eos;
        used += 1;
        used += self.encode_bpe(
            &["\n<|assistant|>"],
            merges,
            normalized,
            previous,
            back_tokens,
            &mut output[used..],
        )?;
        Ok(used)
    }

    fn trie_token(&self, piece: &[u8]) -> Option<u32> {
        let mut node = 0usize;
        for &byte in piece {
            let mut edge = self.nodes[node].first_edge;
            while edge != UNUSED && self.edges[edge as usize].byte != byte {
                edge = self.edges[edge as usize].next_edge;
            }
            if edge == UNUSED {
                return None;
            }
            node = self.edges[edge as usize].next_node as usize;
        }
        let token = self.nodes[node].token_id;
        if token == UNUSED {
            None
        } else {
            Some(token)
        }
    }

    fn encode_bpe(
        &self,
        parts: &[&str],
        merges: &[BpeMerge],
        normalized: &mut [u8],
        ends: &mut [u32],
        next: &mut [u32],
        output: &mut [u32],
    ) -> Result<usize, Error> {
        let mut length = SPACE_MARKER.len();
        for part in parts {
            length = length
                .checked_add(part.len())
                .and_then(|n| {
                    n.checked_add(part.bytes().filter(|&b| b == b' ').count().checked_mul(2)?)
                })
                .ok_or(Error::LimitExceeded)?;
        }
        if length >= UNUSED as usize {
            return Err(Error::LimitExceeded);
        }
        if normalized.len() < length || ends.len() < length || next.len() < length {
            return Err(Error::ScratchTooSmall);
        }
        normalized[..SPACE_MARKER.len()].copy_from_slice(SPACE_MARKER);
        let mut pos = SPACE_MARKER.len();
        for part in parts {
            for byte in part.bytes() {
                if byte == b' ' {
                    normalized[pos..pos + SPACE_MARKER.len()].copy_from_slice(SPACE_MARKER);
                    pos += SPACE_MARKER.len();
                } else {
                    normalized[pos] = byte;
                    pos += 1;
                }
            }
        }
        let text =
            core::str::from_utf8(&normalized[..length]).map_err(|_| Error::InvalidVocabulary)?;
        for (start, ch) in text.char_indices() {
            let end = start + ch.len_utf8();
            ends[start] = end as u32;
            next[start] = if end == length { UNUSED } else { end as u32 };
        }
        loop {
            let mut current = 0usize;
            let mut best = None;
            while next[current] != UNUSED {
                let right = next[current] as usize;
                let left_token = self.trie_token(&normalized[current..ends[current] as usize]);
                let right_token = self.trie_token(&normalized[right..ends[right] as usize]);
                if let (Some(left), Some(right_token)) = (left_token, right_token) {
                    if let Ok(index) = merges.binary_search_by_key(&(left, right_token), |entry| {
                        (entry.left, entry.right)
                    }) {
                        let rank = merges[index].rank;
                        if best.map_or(true, |(_, best_rank)| rank < best_rank) {
                            best = Some((current, rank));
                        }
                    }
                }
                current = right;
            }
            let Some((left, _)) = best else { break; };
            let merged_end = ends[next[left] as usize] as usize;
            if self.trie_token(&normalized[left..merged_end]).is_none() {
                return Err(Error::InvalidMerges);
            }
            let right = next[left] as usize;
            ends[left] = ends[right];
            next[left] = next[right];
        }
        let mut used = 0;
        let mut current = 0usize;
        loop {
            let piece = &normalized[current..ends[current] as usize];
            if let Some(token) = self.trie_token(piece) {
                if used == output.len() {
                    return Err(Error::ScratchTooSmall);
                }
                output[used] = token;
                used += 1;
            } else {
                for &byte in piece {
                    let token = self
                        .vocabulary
                        .iter()
                        .position(|entry| {
                            entry.token_type == 6 && byte_fallback(entry.text) == Some(byte)
                        })
                        .ok_or(Error::NoSegmentation)?;
                    if used == output.len() {
                        return Err(Error::ScratchTooSmall);
                    }
                    output[used] = token as u32;
                    used += 1;
                }
            }
            if next[current] == UNUSED {
                break;
            }
            current = next[current] as usize;
        }
        Ok(used)
    }

    /// Decode token IDs into SentencePiece text and byte-fallback bytes.
    ///
    /// Control and unused tokens are skipped; unknown tokens become U+FFFD.
    /// The output is unchanged on invalid IDs, malformed byte-fallback tokens,
    /// or insufficient output capacity. Byte fallbacks can produce non-UTF-8.
    pub fn decode(&self, tokens: &[u32], output: &mut [u8]) -> Result<usize, Error> {
        let mut required = 0usize;
        for &token in tokens {
            let entry = self
                .vocabulary
                .get(token as usize)
                .ok_or(Error::InvalidVocabulary)?;
            let length = match entry.token_type {
                1 | 4 => decoded_piece_len(entry.text),
                2 => "�".len(),
                3 | 5 => 0,
                6 => {
                    byte_fallback(entry.text).ok_or(Error::InvalidVocabulary)?;
                    1
                }
                _ => return Err(Error::InvalidVocabulary),
            };
            required = required.checked_add(length).ok_or(Error::LimitExceeded)?;
        }
        if output.len() < required {
            return Err(Error::ScratchTooSmall);
        }
        let mut used = 0;
        for &token in tokens {
            let entry = &self.vocabulary[token as usize];
            match entry.token_type {
                1 | 4 => used += decode_piece(entry.text, &mut output[used..]),
                2 => {
                    output[used..used + 3].copy_from_slice("�".as_bytes());
                    used += 3;
                }
                3 | 5 => {}
                6 => {
                    output[used] = byte_fallback(entry.text).unwrap();
                    used += 1;
                }
                _ => unreachable!(),
            }
        }
        Ok(used)
    }

    // Scratch buffers remain independently owned by the caller.
    #[allow(clippy::too_many_arguments)]
    fn encode_inner(
        &self,
        input: &str,
        prepend_marker: bool,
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
        let prefix_len = if prepend_marker {
            SPACE_MARKER.len()
        } else {
            0
        };
        let length = prefix_len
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
        if prepend_marker {
            normalized[..prefix_len].copy_from_slice(SPACE_MARKER);
        }
        let mut position = prefix_len;
        for &byte in input.as_bytes() {
            if byte == b' ' {
                normalized[position..position + SPACE_MARKER.len()].copy_from_slice(SPACE_MARKER);
                position += SPACE_MARKER.len();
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
