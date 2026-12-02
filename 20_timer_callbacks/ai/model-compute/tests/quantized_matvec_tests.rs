// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{matvec, Error, WeightFormat};

fn q4(scale: u16, packed: [u8; 16]) -> Vec<u8> {
    let mut block = scale.to_le_bytes().to_vec();
    block.extend(packed);
    block
}

fn q8(scale: u16, values: [i8; 32]) -> Vec<u8> {
    let mut block = scale.to_le_bytes().to_vec();
    block.extend(values.iter().map(|value| *value as u8));
    block
}

#[test]
fn q4_nibbles_are_split_into_two_halves() {
    let mut packed = [0x88; 16];
    packed[0] = 0xf0;
    packed[15] = 0x19;
    let mut input = [0.0; 32];
    input[0] = 1.0;
    input[15] = 2.0;
    input[16] = 3.0;
    input[31] = 4.0;
    let mut output = [0.0];
    matvec(WeightFormat::Q4_0, &q4(0x3800, packed), &input, &mut output).unwrap();
    assert_eq!(output, [-6.5]);
}

#[test]
fn q4_all_packed_values_match_individual_element_expectations() {
    for packed in 0u8..=255 {
        let weights = q4(0x3c00, [packed; 16]);
        for position in 0..32 {
            let mut input = [0.0; 32];
            input[position] = 1.0;
            let mut output = [0.0];
            matvec(WeightFormat::Q4_0, &weights, &input, &mut output).unwrap();
            let nibble = if position < 16 {
                packed & 15
            } else {
                packed >> 4
            };
            assert_eq!(output[0], (nibble as i32 - 8) as f32);
        }
    }
}

#[test]
fn q8_signed_values_multiple_rows_and_blocks() {
    let mut first = [0i8; 32];
    first[0] = -128;
    first[31] = 127;
    let mut second = [0i8; 32];
    second[0] = 3;
    let mut weights = q8(0x3c00, first);
    weights.extend(q8(0x4000, second));
    weights.extend(q8(0xbc00, first));
    weights.extend(q8(0x3800, second));
    let mut input = [0.0; 64];
    input[0] = 1.0;
    input[31] = 2.0;
    input[32] = 4.0;
    let mut output = [0.0; 2];
    matvec(WeightFormat::Q8_0, &weights, &input, &mut output).unwrap();
    assert_eq!(output, [150.0, -120.0]);
}

#[test]
fn binary16_scales_include_subnormal_and_negative_zero() {
    let mut values = [0i8; 32];
    values[0] = 1;
    let mut input = [0.0; 32];
    input[0] = 1.0;
    for (bits, expected) in [
        (0x0001, f32::from_bits(0x33800000)),
        (0x03ff, f32::from_bits(0x387fc000)),
        (0x0400, f32::from_bits(0x38800000)),
        (0x7bff, 65504.0),
        (0x8000, 0.0),
        (0xbc00, -1.0),
    ] {
        let mut output = [42.0];
        matvec(WeightFormat::Q8_0, &q8(bits, values), &input, &mut output).unwrap();
        assert_eq!(output[0], expected, "scale {bits:04x}");
    }
}

#[test]
fn invalid_inputs_leave_all_output_untouched() {
    let input = [1.0; 32];
    let valid = q4(0x3c00, [0x88; 16]);
    for weights in [&valid[..17], &valid[..]] {
        let mut output = [77.0, 88.0];
        assert_eq!(
            matvec(WeightFormat::Q4_0, weights, &input, &mut output),
            Err(Error::InvalidWeightsLength)
        );
        assert_eq!(output, [77.0, 88.0]);
    }
    let mut output = [77.0];
    assert_eq!(
        matvec(WeightFormat::Q4_0, &valid, &input[..31], &mut output),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        matvec(WeightFormat::Q4_0, &[], &[], &mut output),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        matvec(WeightFormat::Q4_0, &[], &input, &mut []),
        Err(Error::InvalidDimensions)
    );
    let mut bad_input = input;
    bad_input[31] = f32::NAN;
    assert_eq!(
        matvec(WeightFormat::Q4_0, &valid, &bad_input, &mut output),
        Err(Error::NonFiniteInput)
    );
    for bits in [0x7c00, 0xfc00, 0x7e00] {
        assert_eq!(
            matvec(
                WeightFormat::Q4_0,
                &q4(bits, [0x88; 16]),
                &input,
                &mut output
            ),
            Err(Error::NonFiniteInput)
        );
    }
    assert_eq!(output, [77.0]);
    let mut weights = valid.clone();
    weights.extend(q4(0x7c00, [0x88; 16]));
    let mut outputs = [77.0, 88.0];
    assert_eq!(
        matvec(WeightFormat::Q4_0, &weights, &input, &mut outputs),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(outputs, [77.0, 88.0]);
}
