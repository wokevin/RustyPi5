// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../kernel/src/storage/nvme_namespace.rs"]
mod nvme_namespace;

use nvme_namespace::{namespace_identifiers, parse_namespace, Namespace, NamespaceError};

fn namespace() -> [u8; 4096] {
    let mut data = [0; 4096];
    data[0..8].copy_from_slice(&1000u64.to_le_bytes());
    data[8..16].copy_from_slice(&900u64.to_le_bytes());
    data[16..24].copy_from_slice(&500u64.to_le_bytes());
    data[130] = 9;
    data
}

#[test]
fn accepts_512_byte_namespace_and_uses_full_addressable_size() {
    assert_eq!(parse_namespace(&namespace()), Ok(Namespace { sectors: 1000 }));
}

#[test]
fn identifies_namespace_only_with_nonzero_nguid_or_eui64() {
    let mut data = namespace();
    assert!(namespace_identifiers(&data).is_err());
    assert!(namespace_identifiers(&data[..4095]).is_err());
    data[104] = 1;
    assert_eq!(namespace_identifiers(&data).unwrap().0[0], 1);
    data[104] = 0;
    data[127] = 2;
    assert_eq!(namespace_identifiers(&data).unwrap().1[7], 2);
    data[104] = 3;
    let (nguid, eui64) = namespace_identifiers(&data).unwrap();
    assert_eq!((nguid[0], eui64[7]), (3, 2));
}

#[test]
fn rejects_truncated_and_oversized_data() {
    let data = namespace();
    for len in 0..4096 {
        assert_eq!(parse_namespace(&data[..len]), Err(NamespaceError::InvalidLength));
    }
    assert_eq!(parse_namespace(&[0; 4097]), Err(NamespaceError::InvalidLength));
}

#[test]
fn rejects_inactive_and_inconsistent_capacity() {
    let mut data = namespace();
    data[0..8].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(parse_namespace(&data), Err(NamespaceError::Inactive));
    let mut data = namespace();
    data[8..16].copy_from_slice(&1001u64.to_le_bytes());
    assert_eq!(parse_namespace(&data), Err(NamespaceError::InvalidCapacity));
    let mut data = namespace();
    data[16..24].copy_from_slice(&901u64.to_le_bytes());
    assert_eq!(parse_namespace(&data), Err(NamespaceError::InvalidCapacity));
}

#[test]
fn selects_extended_lba_format_and_checks_bounds() {
    let mut data = namespace();
    data[25] = 63;
    data[26] = 0x6f;
    data[128 + 63 * 4 + 2] = 9;
    assert_eq!(parse_namespace(&data), Ok(Namespace { sectors: 1000 }));
    data[25] = 62;
    assert_eq!(parse_namespace(&data), Err(NamespaceError::InvalidFormat));
    data[25] = 64;
    assert_eq!(parse_namespace(&data), Err(NamespaceError::InvalidFormat));
}

#[test]
fn rejects_unsupported_sector_metadata_and_protection() {
    let mut data = namespace();
    data[130] = 12;
    assert_eq!(parse_namespace(&data), Err(NamespaceError::UnsupportedBlockSize));
    data[130] = 9;
    data[128] = 8;
    assert_eq!(parse_namespace(&data), Err(NamespaceError::UnsupportedMetadata));
    data[128] = 0;
    data[29] = 1;
    assert_eq!(parse_namespace(&data), Err(NamespaceError::UnsupportedProtection));
}
