// SPDX-License-Identifier: MIT OR Apache-2.0

#![no_std]

//! Bounded streaming inspection of little-endian GGUF v3 metadata and tensor descriptors.
//!
//! This does not read weights or verify model completeness or compatibility.
//! Successful inspection does not mean the file is a valid or supported model.

const MAX_METADATA: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: u64 = 1_000_000;
const MAX_DEPTH: u8 = 4;
const MAX_KEY: usize = 255;
const MAX_FIELD: usize = 256;

/// Errors from the source or the bounded metadata reader.
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The underlying read failed, including unexpected end of input.
    Source(E),
    /// Not a little-endian GGUF file.
    InvalidMagic,
    /// Only GGUF version 3 is currently supported.
    UnsupportedVersion(u32),
    /// The input contains invalid or unsupported metadata.
    InvalidMetadata,
    /// A configured inspection limit was exceeded.
    LimitExceeded,
}

/// Sequential byte source. Implementations must fill the entire slice or fail.
pub trait Source {
    /// Read exactly `out.len()` bytes from the current position.
    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error>;
    /// Source-specific error type.
    type Error;
}

/// Relevant model identity; fields may be absent in a valid metadata header.
#[derive(Debug, PartialEq, Eq)]
pub struct Metadata {
    /// Number of tensors declared in the file; not validated by this reader.
    pub tensor_count: u64,
    /// Number of key-value entries declared in the file.
    pub metadata_count: u64,
    alignment: u32,
    metadata_end: u64,
    name: [u8; MAX_FIELD],
    name_len: usize,
    architecture: [u8; MAX_FIELD],
    architecture_len: usize,
}

impl Metadata {
    /// Global alignment for tensor data offsets.
    pub fn alignment(&self) -> u32 {
        self.alignment
    }

    /// UTF-8 model name, when present.
    pub fn name(&self) -> Option<&str> {
        if self.name_len == 0 {
            None
        } else {
            core::str::from_utf8(&self.name[..self.name_len]).ok()
        }
    }

    /// UTF-8 architecture name, when present.
    pub fn architecture(&self) -> Option<&str> {
        if self.architecture_len == 0 {
            None
        } else {
            core::str::from_utf8(&self.architecture[..self.architecture_len]).ok()
        }
    }
}

struct Reader<'a, S: Source> {
    source: &'a mut S,
    bytes: u64,
    values: u64,
}

impl<S: Source> Reader<'_, S> {
    fn read(&mut self, out: &mut [u8]) -> Result<(), Error<S::Error>> {
        let count = u64::try_from(out.len()).map_err(|_| Error::LimitExceeded)?;
        self.bytes = self
            .bytes
            .checked_add(count)
            .filter(|n| *n <= MAX_METADATA)
            .ok_or(Error::LimitExceeded)?;
        self.source.read_exact(out).map_err(Error::Source)
    }

    fn u32(&mut self) -> Result<u32, Error<S::Error>> {
        let mut bytes = [0; 4];
        self.read(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, Error<S::Error>> {
        let mut bytes = [0; 8];
        self.read(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn skip(&mut self, mut count: u64) -> Result<(), Error<S::Error>> {
        let mut buffer = [0; 512];
        while count != 0 {
            let chunk = core::cmp::min(count, buffer.len() as u64) as usize;
            self.read(&mut buffer[..chunk])?;
            count -= chunk as u64;
        }
        Ok(())
    }

    fn string_into(&mut self, out: &mut [u8]) -> Result<usize, Error<S::Error>> {
        let len = self.u64()?;
        if len > out.len() as u64 {
            return Err(Error::LimitExceeded);
        }
        let len = len as usize;
        self.read(&mut out[..len])?;
        if core::str::from_utf8(&out[..len]).is_err() {
            return Err(Error::InvalidMetadata);
        }
        Ok(len)
    }

    fn value(&mut self, kind: u32, depth: u8) -> Result<(), Error<S::Error>> {
        self.values = self
            .values
            .checked_add(1)
            .filter(|n| *n <= MAX_ENTRIES)
            .ok_or(Error::LimitExceeded)?;
        match kind {
            0 | 1 => self.skip(1),
            2 | 3 => self.skip(2),
            4 | 5 | 6 => self.skip(4),
            10 | 11 | 12 => self.skip(8),
            7 => {
                let mut value = [0];
                self.read(&mut value)?;
                if value[0] > 1 {
                    return Err(Error::InvalidMetadata);
                }
                Ok(())
            }
            8 => {
                let len = self.u64()?;
                self.skip(len)
            }
            9 => {
                if depth >= MAX_DEPTH {
                    return Err(Error::LimitExceeded);
                }
                let item_kind = self.u32()?;
                if item_kind > 12 {
                    return Err(Error::InvalidMetadata);
                }
                let count = self.u64()?;
                if count > MAX_ENTRIES - self.values {
                    return Err(Error::LimitExceeded);
                }
                for _ in 0..count {
                    self.value(item_kind, depth + 1)?;
                }
                Ok(())
            }
            _ => Err(Error::InvalidMetadata),
        }
    }
}

/// Required architectural dimensions for the currently targeted Llama decoder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LlamaConfig {
    /// Hidden-state width.
    pub embedding_length: u32,
    /// Number of transformer blocks.
    pub block_count: u32,
    /// MLP intermediate width.
    pub feed_forward_length: u32,
    /// Number of query heads.
    pub head_count: u32,
    /// Number of key/value heads.
    pub head_count_kv: u32,
    /// Maximum declared context length.
    pub context_length: u32,
    /// Number of token IDs in the GGUF vocabulary arrays.
    pub vocabulary_size: u32,
    /// Rotary embedding frequency base.
    pub rope_frequency_base: f32,
    /// RMS normalization epsilon.
    pub rms_epsilon: f32,
}

/// One streamed GGUF tokenizer array element, indexed by token ID.
#[derive(Debug, PartialEq)]
pub enum TokenizerEntry<'a> {
    /// A vocabulary token's UTF-8 representation.
    Token(u32, &'a str),
    /// A vocabulary token's raw score.
    Score(u32, f32),
    /// A vocabulary token's GGML token type.
    TokenType(u32, i32),
}

/// Inspect GGUF v3 metadata from a sequential source without loading tensors.
///
/// Limits: 64 MiB total header/metadata, one million values, four nested
/// arrays, 255-byte keys, and 256-byte selected name/architecture fields.
/// Unknown string values are skipped without UTF-8 validation. Duplicate
/// selected fields, wrong types, malformed booleans and truncated data fail.
pub fn inspect<S: Source>(source: &mut S) -> Result<Metadata, Error<S::Error>> {
    inspect_inner(source, None, None)
}

/// Inspect metadata and stream the GGUF token, score and token-type arrays.
///
/// All three arrays are required, must have equal nonzero lengths, and may
/// occur in any order. Tokens must be UTF-8 and at most 1024 bytes. Scores and
/// token types are returned as stored; this does not validate tokenizer model,
/// special tokens, score semantics, vocabulary uniqueness or model support.
/// Callbacks can have already run when a later error is returned: discard all
/// collected entries on failure. The callback must copy token text it retains.
/// The same overall inspection limits as [`inspect`] apply.
pub fn inspect_tokenizer<S: Source>(
    source: &mut S,
    mut visit: impl FnMut(TokenizerEntry<'_>),
) -> Result<Metadata, Error<S::Error>> {
    inspect_inner(source, Some(&mut visit), None)
}

/// Inspect a Llama GGUF v3 model and stream its tokenizer arrays.
///
/// Requires the `llama` architecture, the listed dimensions and numerical
/// parameters, and all three tokenizer arrays. It rejects zero dimensions,
/// invalid head relationships, non-finite/non-positive numeric parameters, and
/// models whose head dimensions are odd or whose query heads cannot be evenly
/// grouped over key/value heads. The visitor can have received entries before
/// any later error; discard them if this function returns an error. This is a
/// metadata compatibility gate, not a guarantee that tensor descriptors or
/// model weights are supported by an inference runtime.
pub fn inspect_llama<S: Source>(
    source: &mut S,
    mut visit: impl FnMut(TokenizerEntry<'_>),
) -> Result<(Metadata, LlamaConfig), Error<S::Error>> {
    let mut values = LlamaMetadata::default();
    let mut vocabulary_size = 0;
    let metadata = inspect_inner(
        source,
        Some(&mut |entry| {
            if let TokenizerEntry::Token(id, _) = entry {
                vocabulary_size = id + 1;
            }
            visit(entry);
        }),
        Some(&mut values),
    )?;
    if metadata.architecture() != Some("llama") {
        return Err(Error::InvalidMetadata);
    }
    let config = values.finish(vocabulary_size)?;
    Ok((metadata, config))
}

#[derive(Default)]
struct LlamaMetadata {
    values: [Option<u32>; 6],
    rope_frequency_base: Option<f32>,
    rms_epsilon: Option<f32>,
}

impl LlamaMetadata {
    fn set_u32<E>(&mut self, index: usize, value: u32) -> Result<(), Error<E>> {
        if self.values[index].replace(value).is_some() {
            return Err(Error::InvalidMetadata);
        }
        Ok(())
    }

    fn finish<E>(self, vocabulary_size: u32) -> Result<LlamaConfig, Error<E>> {
        let embedding_length = self.values[0].ok_or(Error::InvalidMetadata)?;
        let block_count = self.values[1].ok_or(Error::InvalidMetadata)?;
        let feed_forward_length = self.values[2].ok_or(Error::InvalidMetadata)?;
        let head_count = self.values[3].ok_or(Error::InvalidMetadata)?;
        let head_count_kv = self.values[4].ok_or(Error::InvalidMetadata)?;
        let context_length = self.values[5].ok_or(Error::InvalidMetadata)?;
        let rope_frequency_base = self.rope_frequency_base.ok_or(Error::InvalidMetadata)?;
        let rms_epsilon = self.rms_epsilon.ok_or(Error::InvalidMetadata)?;
        if embedding_length == 0
            || block_count == 0
            || feed_forward_length == 0
            || head_count == 0
            || head_count_kv == 0
            || context_length == 0
            || vocabulary_size == 0
            || embedding_length % head_count != 0
            || (embedding_length / head_count) % 2 != 0
            || head_count % head_count_kv != 0
            || !rope_frequency_base.is_finite()
            || rope_frequency_base <= 0.0
            || !rms_epsilon.is_finite()
            || rms_epsilon <= 0.0
        {
            return Err(Error::InvalidMetadata);
        }
        Ok(LlamaConfig {
            embedding_length,
            block_count,
            feed_forward_length,
            head_count,
            head_count_kv,
            context_length,
            vocabulary_size,
            rope_frequency_base,
            rms_epsilon,
        })
    }
}

fn inspect_inner<S: Source>(
    source: &mut S,
    mut tokenizer: Option<&mut dyn FnMut(TokenizerEntry<'_>)>,
    mut llama: Option<&mut LlamaMetadata>,
) -> Result<Metadata, Error<S::Error>> {
    let mut reader = Reader {
        source,
        bytes: 0,
        values: 0,
    };
    let mut magic = [0; 4];
    reader.read(&mut magic)?;
    if &magic != b"GGUF" {
        return Err(Error::InvalidMagic);
    }
    let version = reader.u32()?;
    if version != 3 {
        return Err(Error::UnsupportedVersion(version));
    }
    let tensor_count = reader.u64()?;
    let metadata_count = reader.u64()?;
    if metadata_count > MAX_ENTRIES {
        return Err(Error::LimitExceeded);
    }
    let mut result = Metadata {
        tensor_count,
        metadata_count,
        alignment: 32,
        metadata_end: 0,
        name: [0; MAX_FIELD],
        name_len: 0,
        architecture: [0; MAX_FIELD],
        architecture_len: 0,
    };
    let mut seen_name = false;
    let mut seen_architecture = false;
    let mut seen_alignment = false;
    let mut tokenizer_counts = [None; 3];
    let mut key = [0; MAX_KEY];
    for _ in 0..metadata_count {
        let length = reader.string_into(&mut key)?;
        if length == 0 || !key[..length].is_ascii() {
            return Err(Error::InvalidMetadata);
        }
        let kind = reader.u32()?;
        if &key[..length] == b"general.name" {
            if seen_name || kind != 8 {
                return Err(Error::InvalidMetadata);
            }
            seen_name = true;
            result.name_len = reader.string_into(&mut result.name)?;
        } else if &key[..length] == b"general.architecture" {
            if seen_architecture || kind != 8 {
                return Err(Error::InvalidMetadata);
            }
            seen_architecture = true;
            result.architecture_len = reader.string_into(&mut result.architecture)?;
        } else if &key[..length] == b"general.alignment" {
            if seen_alignment || kind != 4 {
                return Err(Error::InvalidMetadata);
            }
            seen_alignment = true;
            result.alignment = reader.u32()?;
            if result.alignment == 0 || result.alignment % 8 != 0 {
                return Err(Error::InvalidMetadata);
            }
        } else if llama.is_some()
            && matches!(
                &key[..length],
                b"llama.embedding_length"
                    | b"llama.block_count"
                    | b"llama.feed_forward_length"
                    | b"llama.attention.head_count"
                    | b"llama.attention.head_count_kv"
                    | b"llama.context_length"
                    | b"llama.rope.freq_base"
                    | b"llama.attention.layer_norm_rms_epsilon"
            )
        {
            let config = llama.as_deref_mut().ok_or(Error::InvalidMetadata)?;
            let index = match &key[..length] {
                b"llama.embedding_length" => Some(0),
                b"llama.block_count" => Some(1),
                b"llama.feed_forward_length" => Some(2),
                b"llama.attention.head_count" => Some(3),
                b"llama.attention.head_count_kv" => Some(4),
                b"llama.context_length" => Some(5),
                _ => None,
            };
            if let Some(index) = index {
                if kind != 4 {
                    return Err(Error::InvalidMetadata);
                }
                config.set_u32(index, reader.u32()?)?;
            } else if &key[..length] == b"llama.rope.freq_base" {
                if kind != 6 {
                    return Err(Error::InvalidMetadata);
                }
                let value = reader.u32()?;
                if config
                    .rope_frequency_base
                    .replace(f32::from_bits(value))
                    .is_some()
                {
                    return Err(Error::InvalidMetadata);
                }
            } else {
                if kind != 6 {
                    return Err(Error::InvalidMetadata);
                }
                let value = reader.u32()?;
                if config.rms_epsilon.replace(f32::from_bits(value)).is_some() {
                    return Err(Error::InvalidMetadata);
                }
            }
        } else if tokenizer.is_some()
            && matches!(
                &key[..length],
                b"tokenizer.ggml.tokens" | b"tokenizer.ggml.scores" | b"tokenizer.ggml.token_type"
            )
        {
            let index = match &key[..length] {
                b"tokenizer.ggml.tokens" => 0,
                b"tokenizer.ggml.scores" => 1,
                _ => 2,
            };
            if tokenizer_counts[index].is_some() || kind != 9 {
                return Err(Error::InvalidMetadata);
            }
            let item_kind = reader.u32()?;
            if item_kind != [8, 6, 5][index] {
                return Err(Error::InvalidMetadata);
            }
            let count = reader.u64()?;
            reader.values = reader
                .values
                .checked_add(1)
                .and_then(|n| n.checked_add(count))
                .filter(|n| *n <= MAX_ENTRIES)
                .ok_or(Error::LimitExceeded)?;
            if count == 0 {
                return Err(Error::InvalidMetadata);
            }
            tokenizer_counts[index] = Some(count);
            let visit = tokenizer.as_mut().unwrap();
            for id in 0..count as u32 {
                match index {
                    0 => {
                        let mut token = [0; 1024];
                        let len = reader.string_into(&mut token)?;
                        let text = core::str::from_utf8(&token[..len])
                            .map_err(|_| Error::InvalidMetadata)?;
                        visit(TokenizerEntry::Token(id, text));
                    }
                    1 => visit(TokenizerEntry::Score(id, f32::from_bits(reader.u32()?))),
                    _ => visit(TokenizerEntry::TokenType(id, reader.u32()? as i32)),
                }
            }
        } else {
            reader.value(kind, 0)?;
        }
    }
    if tokenizer.is_some()
        && (tokenizer_counts[0].is_none()
            || tokenizer_counts[0] != tokenizer_counts[1]
            || tokenizer_counts[0] != tokenizer_counts[2])
    {
        return Err(Error::InvalidMetadata);
    }
    result.metadata_end = reader.bytes;
    Ok(result)
}

/// One tensor descriptor, with an offset relative to the tensor-data section.
#[derive(Debug, PartialEq, Eq)]
pub struct Tensor<'a> {
    /// UTF-8 tensor name.
    pub name: &'a str,
    /// Dimension lengths in GGUF order.
    pub dimensions: &'a [u64],
    /// Raw GGML type code; this reader does not establish support for it.
    pub kind: u32,
    /// Byte offset relative to the tensor-data section.
    pub offset: u64,
}

/// Read the directory immediately after a successful [`inspect`] call.
///
/// The same source must still be positioned immediately after the metadata.
/// Up to one million tensor descriptors and 64 MiB total header/directory are
/// accepted. Names must be nonempty UTF-8 of at most 64 bytes, dimensions must
/// be nonzero and at most four, and offsets must be aligned. Returns the file
/// offset of tensor data after consuming its padding. The callback sees entries
/// as they are read, so its earlier calls are not rolled back on failure. This
/// does not check tensor types, byte sizes, overlap, data presence or integrity.
pub fn inspect_tensors<S: Source, F: FnMut(&Tensor<'_>)>(
    source: &mut S,
    metadata: &Metadata,
    mut visit: F,
) -> Result<u64, Error<S::Error>> {
    if metadata.tensor_count > MAX_ENTRIES {
        return Err(Error::LimitExceeded);
    }
    let mut reader = Reader {
        source,
        bytes: metadata.metadata_end,
        values: 0,
    };
    for _ in 0..metadata.tensor_count {
        let mut name = [0; 64];
        let len = reader.string_into(&mut name)?;
        if len == 0 {
            return Err(Error::InvalidMetadata);
        }
        let count = reader.u32()? as usize;
        if count == 0 || count > 4 {
            return Err(Error::InvalidMetadata);
        }
        let mut dimensions = [0u64; 4];
        let mut elements = 1u64;
        for dimension in &mut dimensions[..count] {
            *dimension = reader.u64()?;
            if *dimension == 0 {
                return Err(Error::InvalidMetadata);
            }
            elements = elements
                .checked_mul(*dimension)
                .ok_or(Error::LimitExceeded)?;
        }
        let kind = reader.u32()?;
        let offset = reader.u64()?;
        if offset % metadata.alignment as u64 != 0 {
            return Err(Error::InvalidMetadata);
        }
        let name = core::str::from_utf8(&name[..len]).map_err(|_| Error::InvalidMetadata)?;
        visit(&Tensor {
            name,
            dimensions: &dimensions[..count],
            kind,
            offset,
        });
    }
    let alignment = metadata.alignment as u64;
    let padding = (alignment - reader.bytes % alignment) % alignment;
    reader.skip(padding)?;
    Ok(reader.bytes)
}

/// Validate the core tensor inventory for the supported Llama profile.
///
/// Call immediately after [`inspect_llama`] on the same sequential source.
/// The layer bitmap must hold one `u16` per block and is cleared before use.
/// Requires token embeddings, output normalization, and nine tensors per block;
/// the final output projection is optional for tied embeddings. Norm vectors
/// must be F32/F16 and matrices must be Q4_0/Q8_0 or Q6_K with exact GGUF
/// dimensions. Unknown tensors, duplicates, missing tensors, and unsupported
/// layouts fail.
/// The returned offset is the beginning of tensor data. This validates the
/// inventory only, not tensor extents, overlap, checksums, or weight contents.
pub fn inspect_llama_tensors<S: Source>(
    source: &mut S,
    metadata: &Metadata,
    config: &LlamaConfig,
    seen_layers: &mut [u16],
) -> Result<u64, Error<S::Error>> {
    if metadata.architecture() != Some("llama")
        || config.embedding_length == 0
        || config.block_count == 0
        || config.feed_forward_length == 0
        || config.head_count == 0
        || config.head_count_kv == 0
        || config.vocabulary_size == 0
        || config.embedding_length % config.head_count != 0
        || (config.embedding_length / config.head_count) % 2 != 0
        || config.head_count % config.head_count_kv != 0
    {
        return Err(Error::InvalidMetadata);
    }
    let layer_count = config.block_count as usize;
    if seen_layers.len() < layer_count {
        return Err(Error::LimitExceeded);
    }
    seen_layers[..layer_count].fill(0);
    let embedding = config.embedding_length as u64;
    let feed_forward = config.feed_forward_length as u64;
    let kv_width = (config.embedding_length / config.head_count)
        .checked_mul(config.head_count_kv)
        .ok_or(Error::LimitExceeded)? as u64;
    let mut token_embedding = false;
    let mut output_norm = false;
    let mut output_projection = false;
    let mut invalid = false;
    let result = inspect_tensors(source, metadata, |tensor| {
        let is_norm = |dims: &[u64]| tensor.dimensions == dims && matches!(tensor.kind, 0 | 1);
        let is_matrix = |dims: &[u64]| {
            tensor.dimensions == dims
                && match tensor.kind {
                    2 | 8 => dims[0] % 32 == 0,
                    14 => dims[0] % 256 == 0,
                    _ => false,
                }
        };
        match tensor.name {
            "token_embd.weight" => {
                if token_embedding || !is_matrix(&[embedding, config.vocabulary_size as u64]) {
                    invalid = true;
                }
                token_embedding = true;
            }
            "output_norm.weight" => {
                if output_norm || !is_norm(&[embedding]) {
                    invalid = true;
                }
                output_norm = true;
            }
            "output.weight" => {
                if output_projection || !is_matrix(&[embedding, config.vocabulary_size as u64]) {
                    invalid = true;
                }
                output_projection = true;
            }
            name => {
                let Some(layer) = name.strip_prefix("blk.") else {
                    invalid = true;
                    return;
                };
                let Some((index, suffix)) = layer.split_once('.') else {
                    invalid = true;
                    return;
                };
                let Ok(index) = index.parse::<usize>() else {
                    invalid = true;
                    return;
                };
                if index >= layer_count {
                    invalid = true;
                    return;
                }
                let (bit, valid) = match suffix {
                    "attn_norm.weight" => (1 << 0, is_norm(&[embedding])),
                    "attn_q.weight" => (1 << 1, is_matrix(&[embedding, embedding])),
                    "attn_k.weight" | "attn_v.weight" => (
                        if suffix == "attn_k.weight" {
                            1 << 2
                        } else {
                            1 << 3
                        },
                        is_matrix(&[embedding, kv_width]),
                    ),
                    "attn_output.weight" => (1 << 4, is_matrix(&[embedding, embedding])),
                    "ffn_norm.weight" => (1 << 5, is_norm(&[embedding])),
                    "ffn_gate.weight" => (1 << 6, is_matrix(&[embedding, feed_forward])),
                    "ffn_up.weight" => (1 << 7, is_matrix(&[embedding, feed_forward])),
                    "ffn_down.weight" => (1 << 8, is_matrix(&[feed_forward, embedding])),
                    _ => {
                        invalid = true;
                        return;
                    }
                };
                if !valid || seen_layers[index] & bit != 0 {
                    invalid = true;
                }
                seen_layers[index] |= bit;
            }
        }
    });
    let data_offset = match result {
        Ok(offset) => offset,
        Err(error) => {
            seen_layers[..layer_count].fill(0);
            return Err(error);
        }
    };
    if invalid
        || !token_embedding
        || !output_norm
        || seen_layers[..layer_count]
            .iter()
            .any(|bits| *bits != 0x01ff)
    {
        seen_layers[..layer_count].fill(0);
        return Err(Error::InvalidMetadata);
    }
    Ok(data_offset)
}
