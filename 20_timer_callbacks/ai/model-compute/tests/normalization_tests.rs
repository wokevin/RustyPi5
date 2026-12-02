// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{rms_norm, Error};

fn close(actual: f32, expected: f32) {
    let difference = if actual > expected {
        actual - expected
    } else {
        expected - actual
    };
    assert!(difference <= 1e-6, "{actual} != {expected}");
}

#[test]
fn rms_norm_matches_reference_values_and_handles_zero_vectors() {
    let mut output = [0.0; 2];
    assert_eq!(
        rms_norm(&[3.0, 4.0], &[2.0, 0.5], 0.0, &mut output),
        Err(Error::NonFiniteInput),
    );
    assert_eq!(output, [0.0; 2]);

    rms_norm(&[3.0, 4.0], &[2.0, 0.5], 1.0, &mut output).unwrap();
    close(output[0], 1.6329932);
    close(output[1], 0.5443311);

    rms_norm(&[0.0, 0.0], &[3.0, -2.0], 1e-5, &mut output).unwrap();
    assert_eq!(output, [0.0; 2]);
}

#[test]
fn rms_norm_is_stable_for_large_finite_values() {
    let mut output = [0.0; 2];
    rms_norm(&[f32::MAX, f32::MAX], &[1.0, 1.0], 1.0, &mut output).unwrap();
    close(output[0], 1.0);
    close(output[1], 1.0);

    let tiny_epsilon = f32::from_bits(1);
    rms_norm(
        &[f32::MIN_POSITIVE, -f32::MIN_POSITIVE],
        &[1.0, 1.0],
        tiny_epsilon,
        &mut output,
    )
    .unwrap();
    assert!(output[0].is_finite() && output[1].is_finite());
    assert!(output[0] > 0.0 && output[1] < 0.0);
}

#[test]
fn rms_norm_rejects_bad_dimensions_parameters_and_inputs() {
    let mut output = [77.0, 88.0];
    assert_eq!(
        rms_norm(&[], &[], 1.0, &mut []),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        rms_norm(&[1.0], &[], 1.0, &mut [0.0]),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        rms_norm(&[1.0], &[1.0], 1.0, &mut output),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        rms_norm(&[1.0], &[1.0], 0.0, &mut [0.0]),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(
        rms_norm(&[1.0], &[1.0], f32::INFINITY, &mut [0.0]),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(
        rms_norm(&[f32::NAN, 1.0], &[1.0, 1.0], 1.0, &mut output),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(
        rms_norm(&[1.0, 1.0], &[f32::INFINITY, 1.0], 1.0, &mut output),
        Err(Error::NonFiniteInput)
    );
    assert_eq!(output, [77.0, 88.0]);
}

#[test]
fn rms_norm_reports_non_finite_weighted_results() {
    let mut output = [77.0, 88.0];
    assert_eq!(
        rms_norm(
            &[0.5, 1.0],
            &[1.0, f32::MAX],
            f32::MIN_POSITIVE,
            &mut output
        ),
        Err(Error::NonFiniteResult),
    );
    assert_ne!(output[0], 77.0);
    assert_eq!(output[1], 88.0);
}
