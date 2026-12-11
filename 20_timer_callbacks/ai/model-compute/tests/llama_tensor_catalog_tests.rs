// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{
    llama_tensor_catalog::{inspect, Error, ReadError, TensorSlot},
    read_norm_tensor, ModelSource,
};

struct Bytes<'a> {
    data: &'a [u8],
    fail_at: Option<u64>,
}

impl ModelSource for Bytes<'_> {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        if self.fail_at == Some(offset) {
            return Err("read failure");
        }
        let start = usize::try_from(offset).map_err(|_| "offset")?;
        let end = start.checked_add(out.len()).ok_or("offset")?;
        out.copy_from_slice(self.data.get(start..end).ok_or("truncated")?);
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
fn field(out: &mut Vec<u8>, name: &str, kind: u32) {
    string(out, name.as_bytes());
    u32v(out, kind);
}

fn model(tied: bool, overlap: bool) -> Vec<u8> {
    model_with_vocabulary(tied, overlap, 1)
}

fn model_with_vocabulary(tied: bool, overlap: bool, vocabulary: u64) -> Vec<u8> {
    let mut out = b"GGUF".to_vec();
    u32v(&mut out, 3);
    u64v(&mut out, if tied { 11 } else { 12 });
    u64v(&mut out, 12);
    field(&mut out, "general.architecture", 8);
    string(&mut out, b"llama");
    for (name, value) in [
        ("llama.embedding_length", 32),
        ("llama.block_count", 1),
        ("llama.feed_forward_length", 64),
        ("llama.attention.head_count", 4),
        ("llama.attention.head_count_kv", 2),
        ("llama.context_length", 128),
    ] {
        field(&mut out, name, 4);
        u32v(&mut out, value);
    }
    for (name, value) in [
        ("llama.rope.freq_base", 10000.0f32),
        ("llama.attention.layer_norm_rms_epsilon", 0.00001f32),
    ] {
        field(&mut out, name, 6);
        u32v(&mut out, value.to_bits());
    }
    field(&mut out, "tokenizer.ggml.tokens", 9);
    u32v(&mut out, 8);
    u64v(&mut out, vocabulary);
    for _ in 0..vocabulary {
        string(&mut out, "▁".as_bytes());
    }
    field(&mut out, "tokenizer.ggml.scores", 9);
    u32v(&mut out, 6);
    u64v(&mut out, vocabulary);
    for _ in 0..vocabulary {
        u32v(&mut out, (-1.0f32).to_bits());
    }
    field(&mut out, "tokenizer.ggml.token_type", 9);
    u32v(&mut out, 5);
    u64v(&mut out, vocabulary);
    for _ in 0..vocabulary {
        u32v(&mut out, 1);
    }
    let mut tensors = vec![
        ("token_embd.weight", vec![32, vocabulary], 2),
        ("output_norm.weight", vec![32], 0),
        ("blk.0.attn_norm.weight", vec![32], 1),
        ("blk.0.attn_q.weight", vec![32, 32], 2),
        ("blk.0.attn_k.weight", vec![32, 16], 8),
        ("blk.0.attn_v.weight", vec![32, 16], 2),
        ("blk.0.attn_output.weight", vec![32, 32], 8),
        ("blk.0.ffn_norm.weight", vec![32], 0),
        ("blk.0.ffn_gate.weight", vec![32, 64], 2),
        ("blk.0.ffn_up.weight", vec![32, 64], 8),
        ("blk.0.ffn_down.weight", vec![64, 32], 2),
    ];
    if !tied {
        tensors.push(("output.weight", vec![32, vocabulary], 8));
    }
    let mut offset = 0u64;
    for (index, (name, dimensions, kind)) in tensors.iter().enumerate() {
        string(&mut out, name.as_bytes());
        u32v(&mut out, dimensions.len() as u32);
        for &dimension in dimensions {
            u64v(&mut out, dimension);
        }
        u32v(&mut out, *kind);
        u64v(&mut out, if overlap && index == 1 { 0 } else { offset });
        let elements: u64 = dimensions.iter().product();
        let size = match kind {
            0 => elements * 4,
            1 => elements * 2,
            2 => elements / 32 * 18,
            8 => elements / 32 * 34,
            _ => unreachable!(),
        };
        offset = (offset + size + 31) & !31;
    }
    let data_start = (out.len() + 31) & !31;
    out.resize(data_start + offset as usize, 0);
    out
}

#[test]
fn decoder_produces_distinct_next_token_logits_and_resets_after_failure() {
    use model_compute::{
        llama_decoder::{Decoder, Error as DecoderError},
        llama_layer::Workspace,
    };
    for tied in [true, false] {
        let mut bytes = model_with_vocabulary(tied, false, 2);
        let (embedding, norm, output) = {
            let mut source = Bytes {
                data: &bytes,
                fail_at: None,
            };
            let mut slots = [TensorSlot::default(); 12];
            let catalog = inspect(&mut source, &mut slots, &mut [0; 1]).unwrap();
            let position = |name| {
                catalog
                    .find(name)
                    .map(|t| (catalog.data_offset + t.offset) as usize)
            };
            (
                position("token_embd.weight").unwrap(),
                position("output_norm.weight").unwrap(),
                position("output.weight"),
            )
        };
        for (row, packed) in [0x99, 0x77].iter().enumerate() {
            let block = &mut bytes[embedding + row * 18..embedding + (row + 1) * 18];
            block[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
            block[2..].fill(*packed);
        }
        for element in bytes[norm..norm + 128].chunks_exact_mut(4) {
            element.copy_from_slice(&1.0f32.to_le_bytes());
        }
        if let Some(output) = output {
            for (row, weight) in [1u8, 255].iter().enumerate() {
                let block = &mut bytes[output + row * 34..output + (row + 1) * 34];
                block[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
                block[2..].fill(*weight);
            }
        }
        let mut source = Bytes {
            data: &bytes,
            fail_at: None,
        };
        let mut slots = [TensorSlot::default(); 12];
        let catalog = inspect(&mut source, &mut slots, &mut [0; 1]).unwrap();
        let mut keys = [0.0; 32];
        let mut values = [0.0; 32];
        let mut decoder = Decoder::new(&mut source, &catalog, &mut keys, &mut values, 2).unwrap();
        let mut work = Workspace {
            norm_weights: &mut [0.0; 32],
            normalized: &mut [0.0; 32],
            query: &mut [0.0; 32],
            key: &mut [0.0; 16],
            value: &mut [0.0; 16],
            attention: &mut [0.0; 32],
            projection: &mut [0.0; 32],
            gate: &mut [0.0; 64],
            up: &mut [0.0; 64],
            scores: &mut [0.0; 2],
            probabilities: &mut [0.0; 2],
            tensor_scratch: &mut [0; 128],
        };
        let mut state = [0.0; 32];
        let mut logits = [0.0; 2];
        let expected = 32.0f32 / (1.0f32 + 0.00001).sqrt();
        decoder
            .evaluate(0, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work)
            .unwrap();
        assert!((logits[0] - expected).abs() < 0.001);
        assert!((logits[1] + expected).abs() < 0.001);
        assert_eq!(decoder.position(), 1);
        decoder
            .evaluate(1, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work)
            .unwrap();
        assert!((logits[0] + expected).abs() < 0.001);
        assert!((logits[1] - expected).abs() < 0.001);
        assert_eq!(decoder.position(), 2);
        assert!(matches!(
            decoder.evaluate(0, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work),
            Err(DecoderError::InvalidDimensions)
        ));
        assert!(matches!(
            decoder.evaluate(0, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work),
            Err(DecoderError::ResetRequired)
        ));
        decoder.reset();
        assert_eq!(decoder.position(), 0);
        decoder
            .evaluate(0, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work)
            .unwrap();
        assert!((logits[0] - expected).abs() < 0.001);

        decoder.reset();
        let mut generated = [99; 2];
        let mut cos = [0.0; 4];
        let mut sin = [0.0; 4];
        let count = decoder
            .generate_greedy(
                &[0],
                Some(1),
                2,
                &mut generated,
                &mut cos,
                &mut sin,
                &mut state,
                &mut logits,
                &mut work,
            )
            .unwrap();
        assert_eq!(count, 2);
        assert_eq!(generated, [0, 0]);
        assert_eq!(decoder.position(), 2);

        decoder.reset();
        let mut events = Vec::new();
        let result = decoder.generate_greedy_observed(
            &[0],
            Some(1),
            2,
            &mut generated,
            &mut cos,
            &mut sin,
            &mut state,
            &mut logits,
            &mut work,
            |processed, tokens| {
                events.push((processed, tokens.to_vec()));
                tokens.is_empty()
            },
        );
        assert_eq!(result, Err(DecoderError::Cancelled));
        assert_eq!(events, vec![(0, vec![]), (1, vec![]), (1, vec![0])]);
        assert_eq!(decoder.position(), 1);

        decoder.reset();
        decoder
            .evaluate(0, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work)
            .unwrap();
        model_compute::llama_operations::rope_factors(1, 8, 10_000.0, &mut cos, &mut sin).unwrap();
        decoder
            .evaluate(1, &cos, &sin, &mut state, &mut logits, &mut work)
            .unwrap();
        let expected_logits = logits;
        decoder.reset();
        let mut prompt_events = Vec::new();
        decoder
            .generate_greedy_observed(
                &[0, 1],
                None,
                1,
                &mut generated,
                &mut cos,
                &mut sin,
                &mut state,
                &mut logits,
                &mut work,
                |processed, tokens| {
                    prompt_events.push((processed, tokens.to_vec()));
                    true
                },
            )
            .unwrap();
        assert_eq!(logits, expected_logits);
        assert_eq!(
            prompt_events,
            vec![
                (0, vec![]),
                (1, vec![]),
                (1, vec![]),
                (2, vec![]),
                (2, vec![1])
            ]
        );

        decoder.reset();
        let interrupted = decoder.generate_greedy_observed(
            &[0],
            None,
            1,
            &mut generated,
            &mut cos,
            &mut sin,
            &mut state,
            &mut logits,
            &mut work,
            |_, _| false,
        );
        assert_eq!(interrupted, Err(DecoderError::Cancelled));
        assert_eq!(decoder.position(), 0);
        assert_eq!(
            decoder.evaluate(0, &cos, &sin, &mut state, &mut logits, &mut work),
            Err(DecoderError::ResetRequired)
        );

        decoder.reset();
        assert_eq!(
            decoder
                .generate_greedy(
                    &[0],
                    Some(0),
                    2,
                    &mut generated,
                    &mut cos,
                    &mut sin,
                    &mut state,
                    &mut logits,
                    &mut work,
                )
                .unwrap(),
            0
        );
    }
}

#[test]
fn decoder_refuses_short_caches_and_poisoned_io() {
    use model_compute::{
        llama_decoder::{Decoder, Error as DecoderError},
        llama_layer::Workspace,
        TensorError,
    };
    let bytes = model_with_vocabulary(false, false, 2);
    let mut source = Bytes {
        data: &bytes,
        fail_at: None,
    };
    let mut slots = [TensorSlot::default(); 12];
    let catalog = inspect(&mut source, &mut slots, &mut [0; 1]).unwrap();
    assert!(matches!(
        Decoder::new(&mut source, &catalog, &mut [0.0; 31], &mut [0.0; 32], 2),
        Err(DecoderError::InvalidDimensions)
    ));
    assert!(matches!(
        Decoder::new(&mut source, &catalog, &mut [0.0; 32], &mut [0.0; 32], 0),
        Err(DecoderError::InvalidDimensions)
    ));
    source.fail_at = Some(catalog.data_offset + catalog.find("token_embd.weight").unwrap().offset);
    let mut keys = [0.0; 32];
    let mut values = [0.0; 32];
    let mut decoder = Decoder::new(&mut source, &catalog, &mut keys, &mut values, 2).unwrap();
    let mut work = Workspace {
        norm_weights: &mut [0.0; 32],
        normalized: &mut [0.0; 32],
        query: &mut [0.0; 32],
        key: &mut [0.0; 16],
        value: &mut [0.0; 16],
        attention: &mut [0.0; 32],
        projection: &mut [0.0; 32],
        gate: &mut [0.0; 64],
        up: &mut [0.0; 64],
        scores: &mut [0.0; 2],
        probabilities: &mut [0.0; 2],
        tensor_scratch: &mut [0; 128],
    };
    let mut state = [0.0; 32];
    let mut logits = [0.0; 2];
    assert!(matches!(
        decoder.evaluate(0, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work),
        Err(DecoderError::Tensor(TensorError::Source("read failure")))
    ));
    assert_eq!(decoder.position(), 0);
    assert!(matches!(
        decoder.evaluate(1, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work),
        Err(DecoderError::ResetRequired)
    ));
    decoder.reset();
    decoder
        .evaluate(1, &[1.0; 4], &[0.0; 4], &mut state, &mut logits, &mut work)
        .unwrap();
    assert_eq!(decoder.position(), 1);
}

#[test]
fn inventories_supported_models_and_feeds_existing_readers() {
    for tied in [true, false] {
        let bytes = model(tied, false);
        let mut source = Bytes {
            data: &bytes,
            fail_at: None,
        };
        let mut slots = [TensorSlot::default(); 12];
        let catalog = inspect(&mut source, &mut slots, &mut [0; 1]).unwrap();
        assert_eq!(catalog.config.embedding_length, 32);
        assert_eq!(catalog.tensors().len(), if tied { 11 } else { 12 });
        assert_eq!(catalog.find("output.weight").is_none(), tied);
        assert!(catalog.find("missing").is_none());
        let norm = catalog.find("output_norm.weight").unwrap();
        let mut output = [1.0; 32];
        read_norm_tensor(
            &mut source,
            catalog.data_offset,
            &norm,
            &mut output,
            &mut [0; 128],
        )
        .unwrap();
        assert_eq!(output, [0.0; 32]);
    }
}

#[test]
fn streamed_zero_weight_layer_preserves_residual_and_populates_cache() {
    use model_compute::llama_layer::{step, Error as LayerError, Workspace};
    let bytes = model(true, false);
    let mut source = Bytes {
        data: &bytes,
        fail_at: None,
    };
    let mut slots = [TensorSlot::default(); 11];
    let mut catalog = inspect(&mut source, &mut slots, &mut [0; 1]).unwrap();
    let mut work = Workspace {
        norm_weights: &mut [0.0; 32],
        normalized: &mut [0.0; 32],
        query: &mut [0.0; 32],
        key: &mut [0.0; 16],
        value: &mut [0.0; 16],
        attention: &mut [0.0; 32],
        projection: &mut [0.0; 32],
        gate: &mut [0.0; 64],
        up: &mut [0.0; 64],
        scores: &mut [0.0; 2],
        probabilities: &mut [0.0; 2],
        tensor_scratch: &mut [0; 128],
    };
    let mut state = [1.0; 32];
    let mut keys = [7.0; 32];
    let mut values = [7.0; 32];
    for position in 0..2 {
        step(
            &mut source,
            &catalog,
            0,
            position,
            &mut state,
            &mut keys,
            &mut values,
            &[1.0; 4],
            &[0.0; 4],
            &mut work,
        )
        .unwrap();
        assert_eq!(state, [1.0; 32]);
    }
    assert_eq!(keys, [0.0; 32]);
    assert_eq!(values, [0.0; 32]);
    assert!(matches!(
        step(
            &mut source,
            &catalog,
            1,
            0,
            &mut state,
            &mut keys,
            &mut values,
            &[1.0; 4],
            &[0.0; 4],
            &mut work
        ),
        Err(LayerError::InvalidDimensions)
    ));
    catalog.config.head_count = 0;
    assert!(matches!(
        step(
            &mut source,
            &catalog,
            0,
            0,
            &mut state,
            &mut keys,
            &mut values,
            &[1.0; 4],
            &[0.0; 4],
            &mut work
        ),
        Err(LayerError::InvalidDimensions)
    ));
}

#[test]
fn streamed_nonzero_layer_matches_analytic_reference() {
    use model_compute::llama_layer::{step, Workspace};
    let mut bytes = model(true, false);
    let offsets = {
        let mut source = Bytes {
            data: &bytes,
            fail_at: None,
        };
        let mut slots = [TensorSlot::default(); 11];
        let catalog = inspect(&mut source, &mut slots, &mut [0; 1]).unwrap();
        [
            "blk.0.ffn_norm.weight",
            "blk.0.ffn_gate.weight",
            "blk.0.ffn_up.weight",
            "blk.0.ffn_down.weight",
            "blk.0.attn_norm.weight",
            "blk.0.attn_v.weight",
            "blk.0.attn_output.weight",
        ]
        .map(|name| (catalog.data_offset + catalog.find(name).unwrap().offset) as usize)
    };
    for element in bytes[offsets[0]..offsets[0] + 128].chunks_exact_mut(4) {
        element.copy_from_slice(&1.0f32.to_le_bytes());
    }
    for block in bytes[offsets[1]..offsets[1] + 64 * 18].chunks_exact_mut(18) {
        block[..2].copy_from_slice(&0x2800u16.to_le_bytes());
        block[2..].fill(0x99);
    }
    for block in bytes[offsets[2]..offsets[2] + 64 * 34].chunks_exact_mut(34) {
        block[..2].copy_from_slice(&0x2800u16.to_le_bytes());
        block[2..].fill(1);
    }
    for block in bytes[offsets[3]..offsets[3] + 32 * 2 * 18].chunks_exact_mut(18) {
        block[..2].copy_from_slice(&0x2400u16.to_le_bytes());
        block[2..].fill(0x99);
    }
    for element in bytes[offsets[4]..offsets[4] + 64].chunks_exact_mut(2) {
        element.copy_from_slice(&0x3c00u16.to_le_bytes());
    }
    for block in bytes[offsets[5]..offsets[5] + 16 * 18].chunks_exact_mut(18) {
        block[..2].copy_from_slice(&0x2800u16.to_le_bytes());
        block[2..].fill(0x99);
    }
    for block in bytes[offsets[6]..offsets[6] + 32 * 34].chunks_exact_mut(34) {
        block[..2].copy_from_slice(&0x2800u16.to_le_bytes());
        block[2..].fill(1);
    }
    let mut source = Bytes {
        data: &bytes,
        fail_at: None,
    };
    let mut slots = [TensorSlot::default(); 11];
    let catalog = inspect(&mut source, &mut slots, &mut [0; 1]).unwrap();
    let mut work = Workspace {
        norm_weights: &mut [0.0; 32],
        normalized: &mut [0.0; 32],
        query: &mut [0.0; 32],
        key: &mut [0.0; 16],
        value: &mut [0.0; 16],
        attention: &mut [0.0; 32],
        projection: &mut [0.0; 32],
        gate: &mut [0.0; 64],
        up: &mut [0.0; 64],
        scores: &mut [0.0; 1],
        probabilities: &mut [0.0; 1],
        tensor_scratch: &mut [0; 128],
    };
    let mut state = [1.0; 32];
    step(
        &mut source,
        &catalog,
        0,
        0,
        &mut state,
        &mut [0.0; 16],
        &mut [0.0; 16],
        &[1.0; 4],
        &[0.0; 4],
        &mut work,
    )
    .unwrap();
    let attention_residual = 1.0f32 + 1.0 / (1.0f32 + 0.00001).sqrt();
    let normalized =
        attention_residual / (attention_residual * attention_residual + 0.00001).sqrt();
    let expected = attention_residual + normalized * normalized / (1.0 + (-normalized).exp());
    for value in state {
        assert!((value - expected).abs() < 0.00002, "{value} != {expected}");
    }
}

#[test]
fn rejects_overlap_and_truncated_tensor_data() {
    let bytes = model(true, true);
    let mut slots = [TensorSlot::default(); 12];
    let result = inspect(
        &mut Bytes {
            data: &bytes,
            fail_at: None,
        },
        &mut slots,
        &mut [0; 1],
    );
    assert!(matches!(result, Err(Error::OverlappingTensors)));
    let mut bytes = model(false, false);
    bytes.truncate(bytes.len() - 64);
    let result = inspect(
        &mut Bytes {
            data: &bytes,
            fail_at: None,
        },
        &mut slots,
        &mut [0; 1],
    );
    assert!(matches!(result, Err(Error::InvalidTensorExtent)));
}

#[test]
fn rejects_insufficient_workspace_truncated_header_and_source_failure() {
    let bytes = model(true, false);
    assert!(matches!(
        inspect(
            &mut Bytes {
                data: &bytes,
                fail_at: None
            },
            &mut [TensorSlot::default(); 10],
            &mut [0; 1]
        ),
        Err(Error::WorkspaceTooSmall)
    ));
    assert!(matches!(
        inspect(
            &mut Bytes {
                data: &bytes,
                fail_at: None
            },
            &mut [TensorSlot::default(); 11],
            &mut []
        ),
        Err(Error::WorkspaceTooSmall)
    ));
    assert!(matches!(
        inspect(
            &mut Bytes {
                data: &bytes[..2],
                fail_at: None
            },
            &mut [TensorSlot::default(); 11],
            &mut [0; 1]
        ),
        Err(Error::Format(model_format::Error::Source(
            ReadError::OutOfBounds
        )))
    ));
    assert!(matches!(
        inspect(
            &mut Bytes {
                data: &bytes,
                fail_at: Some(0)
            },
            &mut [TensorSlot::default(); 11],
            &mut [0; 1]
        ),
        Err(Error::Format(model_format::Error::Source(
            ReadError::Source("read failure")
        )))
    ));
}
