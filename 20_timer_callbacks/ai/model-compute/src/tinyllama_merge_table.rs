// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded loading of TinyLlama BPE sidecars generated from the matching tokenizer.

use crate::sentencepiece::{BpeMerge, VocabularyEntry};

/// A sidecar is malformed, does not match the model, or exceeds the supplied buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The sidecar header or record encoding is malformed or truncated.
    InvalidFormat,
    /// The sidecar vocabulary differs from the model vocabulary.
    VocabularyMismatch,
    /// Caller-provided merge or rank storage is too small.
    BufferTooSmall,
    /// Merge pairs or ranks are invalid, duplicated, or out of order.
    InvalidMerges,
}

fn take<'a>(input: &mut &'a [u8], len: usize) -> Result<&'a [u8], Error> {
    if len > input.len() {
        return Err(Error::InvalidFormat);
    }
    let (value, rest) = input.split_at(len);
    *input = rest;
    Ok(value)
}

fn read_u32(input: &mut &[u8]) -> Result<u32, Error> {
    let bytes = take(input, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Load a sidecar after comparing every token spelling to the model vocabulary.
///
/// `output` and `ranks` must both have room for every merge. The records must be
/// sorted by unique token pair and have unique contiguous ranks. On failure,
/// caller-owned buffers may contain partial results and must not be used.
pub fn load<'a>(
    mut input: &[u8],
    vocabulary: &[VocabularyEntry<'_>],
    output: &'a mut [BpeMerge],
    ranks: &mut [bool],
) -> Result<&'a [BpeMerge], Error> {
    if take(&mut input, 8)? != b"RPI5BPE1" {
        return Err(Error::InvalidFormat);
    }
    if read_u32(&mut input)? as usize != vocabulary.len() {
        return Err(Error::VocabularyMismatch);
    }
    for entry in vocabulary {
        let len = read_u32(&mut input)? as usize;
        if take(&mut input, len)? != entry.text.as_bytes() {
            return Err(Error::VocabularyMismatch);
        }
    }
    let count = read_u32(&mut input)? as usize;
    if count == 0 || count.checked_mul(12) != Some(input.len()) {
        return Err(Error::InvalidFormat);
    }
    if output.len() < count || ranks.len() < count {
        return Err(Error::BufferTooSmall);
    }
    ranks[..count].fill(false);
    let mut previous = None;
    for slot in &mut output[..count] {
        let entry = BpeMerge {
            left: read_u32(&mut input)?,
            right: read_u32(&mut input)?,
            rank: read_u32(&mut input)?,
        };
        let pair = (entry.left, entry.right);
        if entry.left as usize >= vocabulary.len()
            || entry.right as usize >= vocabulary.len()
            || previous.map_or(false, |prev| prev >= pair)
            || entry.rank as usize >= count
            || ranks[entry.rank as usize]
        {
            return Err(Error::InvalidMerges);
        }
        ranks[entry.rank as usize] = true;
        previous = Some(pair);
        *slot = entry;
    }
    Ok(&output[..count])
}
