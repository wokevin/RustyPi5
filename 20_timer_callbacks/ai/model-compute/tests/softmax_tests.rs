// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{softmax, Error};

fn assert_close(actual: f32, expected: f32, tolerance: f32) {
    let difference = if actual > expected {
        actual - expected
    } else {
        expected - actual
    };
    assert!(difference <= tolerance, "{actual} != {expected}");
}

#[test]
fn softmax_matches_reference_distribution_and_normalizes() {
    let logits = [0.0, 0.6931472, 1.3862944];
    let mut probabilities = [0.0; 3];
    softmax(&logits, &mut probabilities).unwrap();
    assert_close(probabilities[0], 1.0 / 7.0, 1e-6);
    assert_close(probabilities[1], 2.0 / 7.0, 1e-6);
    assert_close(probabilities[2], 4.0 / 7.0, 1e-6);
    assert_close(probabilities.iter().sum(), 1.0, 1e-6);

    softmax(&[4.0, 4.0, 4.0], &mut probabilities).unwrap();
    for probability in probabilities {
        assert_close(probability, 1.0 / 3.0, 1e-6);
    }
}

#[test]
fn softmax_is_stable_for_extreme_logits() {
    let mut probabilities = [0.0; 3];
    softmax(&[100.0, 101.0, 102.0], &mut probabilities).unwrap();
    let mut shifted = [0.0; 3];
    softmax(&[0.0, 1.0, 2.0], &mut shifted).unwrap();
    for index in 0..3 {
        assert_close(probabilities[index], shifted[index], 1e-6);
    }

    softmax(&[f32::MAX, 0.0, -f32::MAX], &mut probabilities).unwrap();
    assert_eq!(probabilities, [1.0, 0.0, 0.0]);
}

#[test]
fn softmax_rejects_bad_dimensions_and_non_finite_logits() {
    let mut probabilities = [77.0, 88.0];
    assert_eq!(softmax(&[], &mut []), Err(Error::InvalidDimensions));
    assert_eq!(
        softmax(&[1.0], &mut probabilities),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        softmax(&[0.0, f32::NAN], &mut probabilities),
        Err(Error::NonFiniteInput),
    );
    assert_eq!(
        softmax(&[0.0, f32::INFINITY], &mut probabilities),
        Err(Error::NonFiniteInput),
    );
    assert_eq!(probabilities, [77.0, 88.0]);
}
