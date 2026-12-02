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

/// Inspect GGUF v3 metadata from a sequential source without loading tensors.
///
/// Limits: 64 MiB total header/metadata, one million values, four nested
/// arrays, 255-byte keys, and 256-byte selected name/architecture fields.
/// Unknown string values are skipped without UTF-8 validation. Duplicate
/// selected fields, wrong types, malformed booleans and truncated data fail.
pub fn inspect<S: Source>(source: &mut S) -> Result<Metadata, Error<S::Error>> {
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
        } else {
            reader.value(kind, 0)?;
        }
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
