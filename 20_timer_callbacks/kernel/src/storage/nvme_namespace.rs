// SPDX-License-Identifier: MIT OR Apache-2.0

//! Validation of NVMe Identify Namespace data for a 512-byte block reader.
//!
//! This module only parses a supplied buffer. It does not discover a device,
//! issue commands, access DMA memory, or establish that a namespace is safe to
//! mount or write.

/// Errors in, or unsupported features of, an Identify Namespace response.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NamespaceError {
    InvalidLength,
    Inactive,
    InvalidCapacity,
    InvalidFormat,
    UnsupportedBlockSize,
    UnsupportedMetadata,
    UnsupportedProtection,
}

/// Validated geometry for an active, metadata-free 512-byte namespace.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Namespace {
    pub(crate) sectors: u64,
}

/// Device-reported NGUID and EUI-64, requiring at least one nonzero identifier.
/// These identifiers are not authenticated and cannot prove exclusive ownership.
#[cfg(any(test, feature = "pi5_nvme_device_access"))]
pub(crate) fn namespace_identifiers(data: &[u8]) -> Result<([u8; 16], [u8; 8]), &'static str> {
    if data.len() != 4096 {
        return Err("Invalid Identify Namespace response length");
    }
    let mut nguid = [0; 16];
    let mut eui64 = [0; 8];
    nguid.copy_from_slice(&data[104..120]);
    eui64.copy_from_slice(&data[120..128]);
    if nguid == [0; 16] && eui64 == [0; 8] {
        return Err("NVMe namespace has no NGUID or EUI-64");
    }
    Ok((nguid, eui64))
}

/// Parse the 4096-byte NVM Identify Namespace response.
///
/// This accepts only active namespaces with 512-byte logical blocks, no
/// per-block metadata and no protection information. It does not validate
/// command-set identity, media contents, accessibility, or atomicity; callers
/// must establish those separately before issuing I/O.
pub(crate) fn parse_namespace(data: &[u8]) -> Result<Namespace, NamespaceError> {
    if data.len() != 4096 {
        return Err(NamespaceError::InvalidLength);
    }
    let size = u64::from_le_bytes(data[0..8].try_into().unwrap());
    let capacity = u64::from_le_bytes(data[8..16].try_into().unwrap());
    let used = u64::from_le_bytes(data[16..24].try_into().unwrap());
    if size == 0 {
        return Err(NamespaceError::Inactive);
    }
    if capacity > size || used > capacity {
        return Err(NamespaceError::InvalidCapacity);
    }
    let formats = data[25];
    let selected = (data[26] & 0x0f) | ((data[26] & 0x60) >> 1);
    if formats > 63 || selected > formats {
        return Err(NamespaceError::InvalidFormat);
    }
    let format = 128 + usize::from(selected) * 4;
    let metadata_size = u16::from_le_bytes([data[format], data[format + 1]]);
    if metadata_size != 0 {
        return Err(NamespaceError::UnsupportedMetadata);
    }
    if data[29] & 0x07 != 0 {
        return Err(NamespaceError::UnsupportedProtection);
    }
    if data[format + 2] != 9 {
        return Err(NamespaceError::UnsupportedBlockSize);
    }
    Ok(Namespace { sectors: size })
}
