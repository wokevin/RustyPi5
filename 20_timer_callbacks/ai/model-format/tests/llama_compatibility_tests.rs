// SPDX-License-Identifier: MIT OR Apache-2.0

use model_format::{inspect_llama, Error, Source, TokenizerEntry};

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

fn field(out: &mut Vec<u8>, key: &[u8], kind: u32) {
    string(out, key);
    u32v(out, kind);
}

fn model(architecture: &str, head_count: u32, head_count_kv: u32) -> Vec<u8> {
    model_with_dimensions(architecture, head_count, head_count_kv, 32, 64)
}

fn model_with_dimensions(
    architecture: &str,
    head_count: u32,
    head_count_kv: u32,
    embedding: u32,
    feed_forward: u32,
) -> Vec<u8> {
    let mut out = b"GGUF".to_vec();
    u32v(&mut out, 3);
    u64v(&mut out, 0);
    u64v(&mut out, 12);
    field(&mut out, b"general.architecture", 8);
    string(&mut out, architecture.as_bytes());
    for (key, value) in [
        (b"llama.embedding_length".as_slice(), embedding),
        (b"llama.block_count".as_slice(), 2),
        (b"llama.feed_forward_length".as_slice(), feed_forward),
        (b"llama.attention.head_count".as_slice(), head_count),
        (b"llama.attention.head_count_kv".as_slice(), head_count_kv),
        (b"llama.context_length".as_slice(), 128),
    ] {
        field(&mut out, key, 4);
        u32v(&mut out, value);
    }
    field(&mut out, b"llama.rope.freq_base", 6);
    u32v(&mut out, 10_000.0f32.to_bits());
    field(&mut out, b"llama.attention.layer_norm_rms_epsilon", 6);
    u32v(&mut out, 1e-5f32.to_bits());
    field(&mut out, b"tokenizer.ggml.tokens", 9);
    u32v(&mut out, 8);
    u64v(&mut out, 1);
    string(&mut out, "▁".as_bytes());
    field(&mut out, b"tokenizer.ggml.scores", 9);
    u32v(&mut out, 6);
    u64v(&mut out, 1);
    u32v(&mut out, (-1.0f32).to_bits());
    field(&mut out, b"tokenizer.ggml.token_type", 9);
    u32v(&mut out, 5);
    u64v(&mut out, 1);
    u32v(&mut out, 1);
    out
}

#[test]
fn reads_supported_llama_dimensions_and_streams_vocabulary() {
    let input = model("llama", 4, 2);
    let mut seen = Vec::new();
    let (metadata, config) = inspect_llama(&mut Bytes(&input), |entry| match entry {
        TokenizerEntry::Token(id, text) => seen.push(format!("token {id} {text}")),
        TokenizerEntry::Score(id, score) => seen.push(format!("score {id} {score}")),
        TokenizerEntry::TokenType(id, kind) => seen.push(format!("type {id} {kind}")),
    })
    .unwrap();
    assert_eq!(metadata.architecture(), Some("llama"));
    assert_eq!(config.embedding_length, 32);
    assert_eq!(config.block_count, 2);
    assert_eq!(config.feed_forward_length, 64);
    assert_eq!(config.head_count, 4);
    assert_eq!(config.head_count_kv, 2);
    assert_eq!(config.context_length, 128);
    assert_eq!(config.vocabulary_size, 1);
    assert_eq!(config.rope_frequency_base, 10_000.0);
    assert_eq!(config.rms_epsilon, 1e-5);
    assert_eq!(seen, ["token 0 ▁", "score 0 -1", "type 0 1"]);
}

fn tensor(out: &mut Vec<u8>, name: &str, dimensions: &[u64], kind: u32, offset: u64) {
    string(out, name.as_bytes());
    u32v(out, dimensions.len() as u32);
    for dimension in dimensions {
        u64v(out, *dimension);
    }
    u32v(out, kind);
    u64v(out, offset);
}

fn llama_with_tensors(omit: Option<&str>, malformed: Option<&str>) -> Vec<u8> {
    llama_with_profile(omit, malformed, 32, 64, 8)
}

fn llama_with_profile(
    omit: Option<&str>,
    malformed: Option<&str>,
    embedding: u32,
    feed_forward: u32,
    output_kind: u32,
) -> Vec<u8> {
    let mut out = model_with_dimensions("llama", 4, 2, embedding, feed_forward);
    let kv_width = embedding / 2;
    let mut tensors = vec![
        (
            "token_embd.weight".to_string(),
            vec![embedding as u64, 1],
            2,
        ),
        ("output_norm.weight".to_string(), vec![embedding as u64], 1),
        (
            "output.weight".to_string(),
            vec![embedding as u64, 1],
            output_kind,
        ),
    ];
    for layer in 0..2 {
        let prefix = format!("blk.{layer}.");
        tensors.extend([
            (
                format!("{prefix}attn_norm.weight"),
                vec![embedding as u64],
                0,
            ),
            (
                format!("{prefix}attn_q.weight"),
                vec![embedding as u64, embedding as u64],
                2,
            ),
            (
                format!("{prefix}attn_k.weight"),
                vec![embedding as u64, kv_width as u64],
                8,
            ),
            (
                format!("{prefix}attn_v.weight"),
                vec![embedding as u64, kv_width as u64],
                2,
            ),
            (
                format!("{prefix}attn_output.weight"),
                vec![embedding as u64, embedding as u64],
                8,
            ),
            (
                format!("{prefix}ffn_norm.weight"),
                vec![embedding as u64],
                1,
            ),
            (
                format!("{prefix}ffn_gate.weight"),
                vec![embedding as u64, feed_forward as u64],
                2,
            ),
            (
                format!("{prefix}ffn_up.weight"),
                vec![embedding as u64, feed_forward as u64],
                8,
            ),
            (
                format!("{prefix}ffn_down.weight"),
                vec![feed_forward as u64, embedding as u64],
                2,
            ),
        ]);
    }
    if let Some(omit) = omit {
        tensors.retain(|(name, _, _)| name != omit);
    }
    out[8..16].copy_from_slice(&(tensors.len() as u64).to_le_bytes());
    for (index, (name, mut dimensions, mut kind)) in tensors.into_iter().enumerate() {
        if malformed == Some(name.as_str()) {
            if name == "blk.0.attn_q.weight" {
                dimensions[1] = 16;
            } else {
                kind = 0;
            }
        }
        tensor(&mut out, &name, &dimensions, kind, index as u64 * 32);
    }
    let padding = (32 - out.len() % 32) % 32;
    out.resize(out.len() + padding, 0);
    out
}

#[test]
fn accepts_q6_k_output_projection_with_256_aligned_input_width() {
    let input = llama_with_profile(None, None, 256, 512, 14);
    let mut source = Bytes(&input);
    let (metadata, config) = inspect_llama(&mut source, |_| {}).unwrap();
    assert!(
        model_format::inspect_llama_tensors(&mut source, &metadata, &config, &mut [0; 2]).is_ok()
    );
}

#[test]
fn validates_llama_tensor_shapes_types_and_required_inventory() {
    let input = llama_with_tensors(None, None);
    let mut source = Bytes(&input);
    let (metadata, config) = inspect_llama(&mut source, |_| {}).unwrap();
    let mut seen_layers = [u16::MAX; 2];
    let data_offset =
        model_format::inspect_llama_tensors(&mut source, &metadata, &config, &mut seen_layers)
            .unwrap();
    assert_eq!(seen_layers, [0x01ff; 2]);
    assert_eq!(data_offset % 32, 0);

    let tied_output = llama_with_tensors(Some("output.weight"), None);
    let mut source = Bytes(&tied_output);
    let (metadata, config) = inspect_llama(&mut source, |_| {}).unwrap();
    assert!(
        model_format::inspect_llama_tensors(&mut source, &metadata, &config, &mut [0; 2],).is_ok()
    );

    let mut source = Bytes(&tied_output);
    let (metadata, mut invalid_config) = inspect_llama(&mut source, |_| {}).unwrap();
    invalid_config.head_count = 0;
    assert_eq!(
        model_format::inspect_llama_tensors(&mut source, &metadata, &invalid_config, &mut [0; 2],),
        Err(Error::InvalidMetadata)
    );

    for input in [
        llama_with_tensors(Some("blk.1.ffn_up.weight"), None),
        llama_with_tensors(None, Some("blk.0.attn_q.weight")),
        llama_with_tensors(None, Some("blk.0.ffn_gate.weight")),
    ] {
        let mut source = Bytes(&input);
        let (metadata, config) = inspect_llama(&mut source, |_| {}).unwrap();
        let mut seen_layers = [u16::MAX; 2];
        assert_eq!(
            model_format::inspect_llama_tensors(&mut source, &metadata, &config, &mut seen_layers,),
            Err(Error::InvalidMetadata)
        );
        assert_eq!(seen_layers, [0; 2]);
    }
}

#[test]
fn rejects_other_architectures_and_invalid_head_relationships() {
    assert_eq!(
        inspect_llama(&mut Bytes(&model("qwen2", 4, 2)), |_| {}).map(|_| ()),
        Err(Error::InvalidMetadata)
    );
    assert_eq!(
        inspect_llama(&mut Bytes(&model("llama", 3, 2)), |_| {}).map(|_| ()),
        Err(Error::InvalidMetadata)
    );
    assert_eq!(
        inspect_llama(&mut Bytes(&model("llama", 4, 3)), |_| {}).map(|_| ()),
        Err(Error::InvalidMetadata)
    );
    assert_eq!(
        inspect_llama(&mut Bytes(&model("llama", 32, 32)), |_| {}).map(|_| ()),
        Err(Error::InvalidMetadata)
    );
}
