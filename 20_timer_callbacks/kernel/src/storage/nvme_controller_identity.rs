// SPDX-License-Identifier: MIT OR Apache-2.0

//! Parse the device-reported serial in an NVMe Identify Controller response.
//!
//! A serial is not authenticated, is not guaranteed globally unique, and must
//! not be used by itself to establish exclusive ownership of a device.

/// Errors that prevent using a controller serial for operator review.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IdentityError {
    InvalidLength,
    InvalidSerial,
}

/// Decode the 20-byte, space-padded NVMe serial as zero-padded printable ASCII.
/// Leading spaces, embedded non-printable bytes and an empty serial are rejected.
pub(crate) fn controller_serial(data: &[u8]) -> Result<[u8; 20], IdentityError> {
    if data.len() != 4096 {
        return Err(IdentityError::InvalidLength);
    }
    let source = &data[4..24];
    let end = source
        .iter()
        .rposition(|&byte| byte != b' ')
        .map_or(0, |index| index + 1);
    if end == 0
        || source[0] == b' '
        || !source[..end]
            .iter()
            .all(|byte| (b' '..=b'~').contains(byte))
    {
        return Err(IdentityError::InvalidSerial);
    }
    let mut serial = [0; 20];
    serial[..end].copy_from_slice(&source[..end]);
    Ok(serial)
}
