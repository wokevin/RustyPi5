// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{
    llama_operations::{grouped_attention, rope_factors, rotate_heads, silu_product},
    Error,
};

fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.00002,
        "{actual} != {expected}"
    );
}

#[test]
fn rope_factors_match_standard_llama_schedule() {
    let mut cos = [0.0; 32];
    let mut sin = [0.0; 32];
    rope_factors(0, 64, 10_000.0, &mut cos, &mut sin).unwrap();
    assert_eq!(cos, [1.0; 32]);
    assert_eq!(sin, [0.0; 32]);

    let position = 17.0f64;
    rope_factors(17, 64, 10_000.0, &mut cos, &mut sin).unwrap();
    for index in 0..32 {
        let exponent = -((2 * index) as f64) / 64.0;
        let angle = position * 10_000.0f64.powf(exponent);
        assert!((cos[index] - angle.cos() as f32).abs() < 0.001);
        assert!((sin[index] - angle.sin() as f32).abs() < 0.001);
    }

    cos.fill(9.0);
    sin.fill(8.0);
    assert_eq!(
        rope_factors(17, 48, 10_000.0, &mut cos, &mut sin),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(cos, [9.0; 32]);
    assert_eq!(sin, [8.0; 32]);
}

#[test]
fn rope_rotates_adjacent_pairs_across_heads() {
    let mut values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
    rotate_heads(&mut values, 4, &[0.0, 1.0], &[1.0, 0.0]).unwrap();
    assert_eq!(values, [-2.0, 1.0, 3.0, 4.0, -6.0, 5.0, 7.0, 8.0]);
    let original = values;
    assert_eq!(
        rotate_heads(&mut values, 3, &[0.0], &[0.0]),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(values, original);
    assert_eq!(
        rotate_heads(&mut values, 4, &[f32::NAN, 1.0], &[1.0, 0.0]),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(values, original);
}

#[test]
fn silu_product_matches_reference_and_handles_extremes() {
    let mut output = [0.0; 5];
    silu_product(
        &[-1000.0, -2.0, 0.0, 2.0, 1000.0],
        &[2.0, 3.0, 4.0, 5.0, 0.5],
        &mut output,
    )
    .unwrap();
    close(output[0], 0.0);
    close(output[1], -0.7152175);
    close(output[2], 0.0);
    close(output[3], 8.807971);
    close(output[4], 500.0);
    let mut unchanged = [7.0; 2];
    assert_eq!(
        silu_product(&[0.0, f32::NAN], &[1.0, 1.0], &mut unchanged),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(unchanged, [7.0; 2]);
    assert_eq!(
        silu_product(&[1.0], &[1.0], &mut unchanged),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(unchanged, [7.0; 2]);
}

#[test]
fn grouped_attention_uses_correct_kv_head_and_current_token() {
    // Two positions, two KV heads, four query heads, one dimension per head.
    let query = [0.0, 1.0, 0.0, -1.0];
    let keys = [0.0, 2.0, 1.0, 0.0];
    let values = [10.0, 100.0, 20.0, 200.0];
    let mut scores = [0.0; 2];
    let mut probabilities = [0.0; 2];
    let mut output = [0.0; 4];
    grouped_attention(
        &query,
        &keys,
        &values,
        4,
        2,
        1,
        &mut scores,
        &mut probabilities,
        &mut output,
    )
    .unwrap();
    close(output[0], 15.0);
    close(output[1], 17.310587);
    close(output[2], 150.0);
    close(output[3], 188.07971);
}

#[test]
fn grouped_attention_checks_dimensions_and_nonfinite_before_output() {
    let mut output = [42.0; 4];
    let mut scores = [0.0; 2];
    let mut probabilities = [0.0; 2];
    assert_eq!(
        grouped_attention(
            &[0.0; 4],
            &[0.0; 4],
            &[0.0; 4],
            4,
            3,
            1,
            &mut scores,
            &mut probabilities,
            &mut output
        ),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        grouped_attention(
            &[0.0; 4],
            &[0.0; 4],
            &[0.0; 4],
            4,
            2,
            1,
            &mut scores[..1],
            &mut probabilities,
            &mut output
        ),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        grouped_attention(
            &[0.0, f32::NAN, 0.0, 0.0],
            &[0.0; 4],
            &[0.0; 4],
            4,
            2,
            1,
            &mut scores,
            &mut probabilities,
            &mut output
        ),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(output, [42.0; 4]);
}
