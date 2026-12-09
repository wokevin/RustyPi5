// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded Llama tensor inventory backed by a stable random-access GGUF source.

use crate::ModelSource;
use model_format::{LlamaConfig, Tensor};

const MAX_TENSORS: u64 = 2048;

/// One caller-owned slot in a validated model tensor inventory.
#[derive(Clone, Copy, Debug)]
pub struct TensorSlot {
    name: [u8; 64],
    name_len: usize,
    dimensions: [u64; 2],
    dimension_count: usize,
    kind: u32,
    offset: u64,
    end: u64,
}

impl Default for TensorSlot {
    fn default() -> Self {
        Self {
            name: [0; 64],
            name_len: 0,
            dimensions: [0; 2],
            dimension_count: 0,
            kind: 0,
            offset: 0,
            end: 0,
        }
    }
}

impl TensorSlot {
    /// A descriptor suitable for the matrix and normalization readers.
    pub fn tensor(&self) -> Tensor<'_> {
        Tensor {
            name: core::str::from_utf8(&self.name[..self.name_len]).expect("validated UTF-8"),
            dimensions: &self.dimensions[..self.dimension_count],
            kind: self.kind,
            offset: self.offset,
        }
    }
}

/// A catalog is returned only after the inventory and all extents are validated.
pub struct Catalog<'a> {
    /// Validated architecture dimensions.
    pub config: LlamaConfig,
    /// Absolute beginning of the GGUF tensor data section.
    pub data_offset: u64,
    slots: &'a [TensorSlot],
}

impl Catalog<'_> {
    /// Find a tensor by its exact GGUF name.
    pub fn find(&self, name: &str) -> Option<Tensor<'_>> {
        self.slots
            .iter()
            .find(|slot| slot.tensor().name == name)
            .map(TensorSlot::tensor)
    }

    /// Validated tensor slots in file-directory order.
    pub fn tensors(&self) -> &[TensorSlot] {
        self.slots
    }
}

/// An error from the bounded sequential view of the model source.
#[derive(Debug, PartialEq)]
pub enum ReadError<E> {
    /// A requested read is outside the source's advertised length.
    OutOfBounds,
    /// The underlying source failed.
    Source(E),
}

/// An error while inspecting the model or validating its tensor storage.
#[derive(Debug, PartialEq)]
pub enum Error<E> {
    /// GGUF metadata or tensor inventory failed validation.
    Format(model_format::Error<ReadError<E>>),
    /// Tensor or layer workspace is too small, or the inventory exceeds its limit.
    WorkspaceTooSmall,
    /// A tensor's byte extent overflows or lies outside the model source.
    InvalidTensorExtent,
    /// Two distinct tensor descriptors overlap in the source.
    OverlappingTensors,
}

struct Sequential<'a, S> {
    source: &'a mut S,
    position: u64,
}

impl<S: ModelSource> model_format::Source for Sequential<'_, S> {
    type Error = ReadError<S::Error>;

    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        let end = self
            .position
            .checked_add(out.len() as u64)
            .filter(|&end| end <= self.source.len())
            .ok_or(ReadError::OutOfBounds)?;
        self.source
            .read_exact_at(self.position, out)
            .map_err(ReadError::Source)?;
        self.position = end;
        Ok(())
    }
}

/// Inspect a Llama profile and capture its complete, nonoverlapping tensor inventory.
///
/// The caller supplies one slot per tensor and one bitmap per transformer layer.
/// The source length and bytes must remain unchanged during inspection and all
/// subsequent uses of the returned catalog. On error, workspace contents are not
/// valid. At most 2048 tensors are accepted. This does not validate weight values,
/// tokenizer behavior, chat templates, or whether the model can be executed.
pub fn inspect<'a, S: ModelSource>(
    source: &mut S,
    slots: &'a mut [TensorSlot],
    layers: &mut [u16],
) -> Result<Catalog<'a>, Error<S::Error>> {
    let source_len = source.len();
    let mut sequential = Sequential {
        source,
        position: 0,
    };
    let (metadata, config) =
        model_format::inspect_llama(&mut sequential, |_| {}).map_err(Error::Format)?;
    if metadata.tensor_count > MAX_TENSORS
        || metadata.tensor_count > slots.len() as u64
        || config.block_count as usize > layers.len()
    {
        return Err(Error::WorkspaceTooSmall);
    }
    let count = metadata.tensor_count as usize;
    let data_offset =
        model_format::inspect_llama_tensors(&mut sequential, &metadata, &config, layers)
            .map_err(Error::Format)?;
    if data_offset > source_len {
        return Err(Error::InvalidTensorExtent);
    }

    // Re-read the validated directory because the profile validator does not expose it.
    sequential.position = 0;
    let (metadata_again, config_again) =
        model_format::inspect_llama(&mut sequential, |_| {}).map_err(Error::Format)?;
    if metadata_again != metadata || config_again != config {
        return Err(Error::Format(model_format::Error::InvalidMetadata));
    }
    let mut used = 0usize;
    let mut invalid_extent = false;
    let repeated_offset =
        model_format::inspect_tensors(&mut sequential, &metadata_again, |tensor| {
            let element_bytes = match tensor.kind {
                0 => Some((1u64, 4u64)),
                1 => Some((1, 2)),
                2 => Some((32, 18)),
                8 => Some((32, 34)),
                14 => Some((256, 210)),
                _ => None,
            };
            let size = element_bytes.and_then(|(elements_per_block, block_bytes)| {
                let elements = tensor
                    .dimensions
                    .iter()
                    .try_fold(1u64, |n, &d| n.checked_mul(d))?;
                if elements % elements_per_block != 0 {
                    return None;
                }
                (elements / elements_per_block).checked_mul(block_bytes)
            });
            let end =
                size.and_then(|size| data_offset.checked_add(tensor.offset)?.checked_add(size));
            if tensor.dimensions.len() > 2 || end.map_or(true, |end| end > source_len) {
                invalid_extent = true;
                return;
            }
            let slot = &mut slots[used];
            *slot = TensorSlot::default();
            slot.name[..tensor.name.len()].copy_from_slice(tensor.name.as_bytes());
            slot.name_len = tensor.name.len();
            slot.dimensions[..tensor.dimensions.len()].copy_from_slice(tensor.dimensions);
            slot.dimension_count = tensor.dimensions.len();
            slot.kind = tensor.kind;
            slot.offset = tensor.offset;
            slot.end = end.unwrap();
            used += 1;
        })
        .map_err(Error::Format)?;
    if invalid_extent || used != count || repeated_offset != data_offset {
        return Err(Error::InvalidTensorExtent);
    }
    for (index, left) in slots[..count].iter().enumerate() {
        let left_start = data_offset + left.offset;
        for right in &slots[index + 1..count] {
            let right_start = data_offset + right.offset;
            if left_start < right.end && right_start < left.end {
                return Err(Error::OverlappingTensors);
            }
        }
    }
    Ok(Catalog {
        config,
        data_offset,
        slots: &slots[..count],
    })
}
