// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::sentencepiece::{
    EntriesError, Tokenizer, TrieEdge, TrieNode, VocabularyEntry, VocabularyLoadError,
    VocabularySlot, VocabularyStorage,
};
use model_format::Source;

struct Bytes<'a>(&'a [u8]);
impl Source for Bytes<'_> {
    type Error = &'static str;
    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        if self.0.len() < out.len() {
            return Err("truncated");
        }
        out.copy_from_slice(&self.0[..out.len()]);
        self.0 = &self.0[out.len()..];
        Ok(())
    }
}
fn u32v(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}
fn u64v(out: &mut Vec<u8>, value: u64) {
    out.extend(value.to_le_bytes());
}
fn string(out: &mut Vec<u8>, value: &[u8]) {
    u64v(out, value.len() as u64);
    out.extend(value);
}
fn tokens() -> Vec<u8> {
    let mut out = b"GGUF".to_vec();
    u32v(&mut out, 3);
    u64v(&mut out, 0);
    u64v(&mut out, 3);
    string(&mut out, b"tokenizer.ggml.tokens");
    u32v(&mut out, 9);
    u32v(&mut out, 8);
    u64v(&mut out, 4);
    for token in ["▁", "hello", "▁world", "▁hello"] {
        string(&mut out, token.as_bytes());
    }
    string(&mut out, b"tokenizer.ggml.scores");
    u32v(&mut out, 9);
    u32v(&mut out, 6);
    u64v(&mut out, 4);
    for score in [-1.0f32, -1.0, -1.0, -0.5] {
        u32v(&mut out, score.to_bits());
    }
    string(&mut out, b"tokenizer.ggml.token_type");
    u32v(&mut out, 9);
    u32v(&mut out, 5);
    u64v(&mut out, 4);
    for kind in [1i32, 1, 1, 1] {
        u32v(&mut out, kind as u32);
    }
    out
}

#[test]
fn gguf_vocabulary_streams_into_bounded_sentencepiece_tokenizer() {
    let bytes = tokens();
    let mut source = Bytes(&bytes);
    let mut slots = [VocabularySlot::default(); 4];
    let mut text = [0; 32];
    let storage = &mut VocabularyStorage::new(&mut slots, &mut text);
    storage.load(&mut source).unwrap();

    let mut entries = [VocabularyEntry {
        text: "",
        score: 0.0,
        token_type: 0,
    }; 4];
    let vocabulary = storage.fill_entries(&mut entries).unwrap();
    assert_eq!(
        vocabulary
            .iter()
            .map(|entry| entry.text)
            .collect::<Vec<_>>(),
        ["▁", "hello", "▁world", "▁hello"]
    );
    let capacity: usize = vocabulary.iter().map(|token| token.text.len()).sum();
    let mut nodes = vec![TrieNode::default(); capacity + 1];
    let mut edges = vec![TrieEdge::default(); capacity];
    let tokenizer = Tokenizer::new(vocabulary, &mut nodes, &mut edges).unwrap();
    let mut normalized = [0; 32];
    let mut dp_scores = [0.0; 33];
    let mut previous = [0; 33];
    let mut back_tokens = [0; 33];
    let mut output = [0; 8];
    let count = tokenizer
        .encode(
            "hello world",
            &mut normalized,
            &mut dp_scores,
            &mut previous,
            &mut back_tokens,
            &mut output,
        )
        .unwrap();
    assert_eq!(&output[..count], &[3, 2]);
}

#[test]
fn failed_loads_never_expose_partial_vocabulary() {
    let bytes = tokens();
    let mut source = Bytes(&bytes);
    let mut slots = [VocabularySlot::default(); 3];
    let mut text = [0; 32];
    let mut storage = VocabularyStorage::new(&mut slots, &mut text);
    assert_eq!(
        storage.load(&mut source),
        Err(VocabularyLoadError::SlotsTooSmall)
    );
    let mut entries = [VocabularyEntry {
        text: "",
        score: 0.0,
        token_type: 0,
    }; 4];
    assert_eq!(
        storage.fill_entries(&mut entries).err(),
        Some(EntriesError::NotLoaded)
    );

    let mut source = Bytes(&bytes);
    let mut slots = [VocabularySlot::default(); 4];
    let mut text = [0; 8];
    let mut storage = VocabularyStorage::new(&mut slots, &mut text);
    assert_eq!(
        storage.load(&mut source),
        Err(VocabularyLoadError::TextTooSmall)
    );
    let mut entries = [VocabularyEntry {
        text: "",
        score: 0.0,
        token_type: 0,
    }; 4];
    assert_eq!(
        storage.fill_entries(&mut entries).err(),
        Some(EntriesError::NotLoaded)
    );

    let mut source = Bytes(&bytes[..bytes.len() - 1]);
    let mut slots = [VocabularySlot::default(); 4];
    let mut text = [0; 32];
    let mut storage = VocabularyStorage::new(&mut slots, &mut text);
    assert!(matches!(
        storage.load(&mut source),
        Err(VocabularyLoadError::Format(_))
    ));
    let mut entries = [VocabularyEntry {
        text: "",
        score: 0.0,
        token_type: 0,
    }; 4];
    assert_eq!(
        storage.fill_entries(&mut entries).err(),
        Some(EntriesError::NotLoaded)
    );
}
