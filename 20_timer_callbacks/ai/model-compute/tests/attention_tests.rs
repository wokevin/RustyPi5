// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{scaled_dot_product_attention, Error};

fn assert_close(actual: f32, expected: f32, tolerance: f32) {
    let difference = if actual > expected {
        actual - expected
    } else {
        expected - actual
    };
    assert!(difference <= tolerance, "{actual} != {expected}");
}

#[test]
fn scaled_attention_combines_softmax_scores_with_value_rows() {
    let query = [1.0, 0.0];
    let keys = [1.0, 0.0, 0.0, 1.0];
    let values = [10.0, 0.0, 0.0, 20.0];
    let mut output = [0.0; 2];
    let mut scratch = [0.0; 4];

    scaled_dot_product_attention(&query, &keys, &values, &mut output, &mut scratch).unwrap();
    let first_probability = 1.0 / (1.0 + (-1.0 / 2.0f32.sqrt()).exp());
    assert_close(output[0], 10.0 * first_probability, 2e-5);
    assert_close(output[1], 20.0 * (1.0 - first_probability), 2e-5);
}

#[test]
fn scaled_attention_rejects_invalid_shapes_and_non_finite_inputs_without_output_changes() {
    let mut output = [77.0, 88.0];
    let mut scratch = [0.0; 4];
    assert_eq!(
        scaled_dot_product_attention(&[], &[], &[], &mut [], &mut []),
        Err(Error::InvalidDimensions),
    );
    assert_eq!(
        scaled_dot_product_attention(&[1.0, 0.0], &[1.0], &[1.0], &mut output, &mut scratch),
        Err(Error::InvalidDimensions),
    );
    assert_eq!(
        scaled_dot_product_attention(
            &[1.0, 0.0],
            &[1.0, 0.0],
            &[1.0, 0.0],
            &mut output,
            &mut [0.0]
        ),
        Err(Error::InvalidDimensions),
    );
    assert_eq!(
        scaled_dot_product_attention(
            &[1.0, 0.0],
            &[1.0, 0.0],
            &[f32::NAN, 0.0],
            &mut output,
            &mut scratch
        ),
        Err(Error::NonFiniteInput),
    );
    assert_eq!(output, [77.0, 88.0]);
}

#[test]
fn scaled_attention_reports_score_overflow_before_writing_output() {
    let mut output = [77.0];
    let mut scratch = [0.0; 2];
    assert_eq!(
        scaled_dot_product_attention(&[f32::MAX], &[f32::MAX], &[1.0], &mut output, &mut scratch,),
        Err(Error::NonFiniteResult),
    );
    assert_eq!(output, [77.0]);
}
