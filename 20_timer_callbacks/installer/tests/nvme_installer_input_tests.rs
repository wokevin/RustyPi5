// SPDX-License-Identifier: MIT OR Apache-2.0

use rustypi5_installer::nvme_installer_input::{parse_gpt_uuid, validate_pi5_kernel, InputLine};

#[test]
fn input_line_rejects_controls_non_ascii_and_overflow_without_truncating() {
    let mut buffer = [0; 4];
    let mut line = InputLine::new(&mut buffer);
    for c in "ABCD".chars() {
        assert!(line.push(c));
    }
    assert_eq!(line.finish(), Ok("ABCD"));
    for input in ["ABCDE", "AB\u{8}CD", "AB\u{1b}CD", "ABéCD"] {
        let mut line = InputLine::new(&mut buffer);
        for c in input.chars() {
            line.push(c);
        }
        assert_eq!(
            line.finish(),
            Err("Input contains invalid characters or is too long")
        );
    }
}

#[test]
fn kernel_header_validation_rejects_corruption_and_truncation() {
    let mut kernel = [0u8; 128];
    kernel[..4].copy_from_slice(&0x1400_0010u32.to_le_bytes());
    kernel[8..16].copy_from_slice(&0x80000u64.to_le_bytes());
    kernel[16..24].copy_from_slice(&0x10000u64.to_le_bytes());
    kernel[24..32].copy_from_slice(&6u64.to_le_bytes());
    kernel[56..60].copy_from_slice(&0x644d_5241u32.to_le_bytes());
    assert_eq!(validate_pi5_kernel(&kernel), Ok(()));
    for end in 0..64 {
        assert!(validate_pi5_kernel(&kernel[..end]).is_err());
    }
    for offset in [0, 4, 8, 24, 32, 40, 48, 56, 60] {
        let mut bad = kernel;
        bad[offset] ^= 1;
        assert!(
            validate_pi5_kernel(&bad).is_err(),
            "header offset {}",
            offset
        );
    }
    for size in [0u64, 127, 0x10001, 0x4000_0000] {
        let mut bad = kernel;
        bad[16..24].copy_from_slice(&size.to_le_bytes());
        assert!(validate_pi5_kernel(&bad).is_err(), "image size {}", size);
    }
}

#[test]
fn parses_uuid_to_gpt_byte_order() {
    assert_eq!(
        parse_gpt_uuid("00112233-4455-4677-8899-aabbccddeeff"),
        Ok([
            0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x46, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ])
    );
    assert_eq!(
        parse_gpt_uuid("00112233-4455-4677-8899-AABBCCDDEEFF"),
        parse_gpt_uuid("00112233-4455-4677-8899-aabbccddeeff")
    );
}

#[test]
fn rejects_malformed_wrong_version_and_variant() {
    for value in [
        "",
        "00112233-4455-4677-8899-aabbccddeef",
        "00112233_4455-4677-8899-aabbccddeeff",
        "00112233-4455-4677-8899-aabbccddeefg",
        "00112233-4455-1677-8899-aabbccddeeff",
        "00112233-4455-4677-4899-aabbccddeeff",
    ] {
        assert!(parse_gpt_uuid(value).is_err(), "accepted {:?}", value);
    }
}
