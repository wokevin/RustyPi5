// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../kernel/src/storage/nvme_controller_identity.rs"]
mod nvme_controller_identity;

use nvme_controller_identity::{controller_serial, IdentityError};

fn response(serial: &[u8; 20]) -> [u8; 4096] {
    let mut response = [0; 4096];
    response[4..24].copy_from_slice(serial);
    response
}

#[test]
fn extracts_serial_and_normalizes_trailing_space_padding() {
    assert_eq!(
        controller_serial(&response(b"SERIAL 123          ")).unwrap(),
        *b"SERIAL 123\0\0\0\0\0\0\0\0\0\0"
    );
    assert_eq!(
        controller_serial(&response(b"ABCDEFGHIJKLMNOPQRST")).unwrap(),
        *b"ABCDEFGHIJKLMNOPQRST"
    );
}

#[test]
fn rejects_invalid_length_and_unusable_serials() {
    assert_eq!(
        controller_serial(&[0; 4095]),
        Err(IdentityError::InvalidLength)
    );
    assert_eq!(
        controller_serial(&[0; 4097]),
        Err(IdentityError::InvalidLength)
    );
    for serial in [
        b"                    ",
        b" LEADING            ",
        b"BAD\0SERIAL          ",
        b"BAD\x1bSERIAL          ",
        b"BAD\xffSERIAL          ",
    ] {
        assert_eq!(
            controller_serial(&response(serial)),
            Err(IdentityError::InvalidSerial)
        );
    }
}
