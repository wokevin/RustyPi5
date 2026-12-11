// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{
    tinyllama_runtime::{answer, Error},
    ModelSource,
};

struct InvalidSource {
    reads: usize,
}

impl model_format::Source for InvalidSource {
    type Error = &'static str;
    fn read_exact(&mut self, _: &mut [u8]) -> Result<(), Self::Error> {
        self.reads += 1;
        Err("unavailable")
    }
}

impl ModelSource for InvalidSource {
    type Error = &'static str;
    fn len(&self) -> u64 {
        0
    }
    fn read_exact_at(&mut self, _: u64, _: &mut [u8]) -> Result<(), Self::Error> {
        self.reads += 1;
        Err("unavailable")
    }
}

#[test]
fn rejects_invalid_requests_before_accessing_model() {
    let mut source = InvalidSource { reads: 0 };
    let mut output = [0; 8];
    for (prompt, tokens) in [("", 1), ("hello", 0), ("hello", 257)] {
        assert_eq!(
            answer(&mut source, &[], prompt, tokens, &mut output),
            Err(Error::InvalidRequest)
        );
    }
    assert_eq!(
        answer(&mut source, &[], &"a".repeat(513), 1, &mut output),
        Err(Error::InvalidRequest)
    );
    assert_eq!(
        answer(&mut source, &[], "hello", 1, &mut []),
        Err(Error::InvalidRequest)
    );
    assert_eq!(source.reads, 0);
}

#[test]
fn coding_requests_validate_before_accessing_model() {
    let mut source = InvalidSource { reads: 0 };
    let mut output = [0; 8];
    for (prompt, tokens) in [("", 1), ("hello", 0), ("hello", 257)] {
        assert_eq!(
            model_compute::tinyllama_runtime::answer_coding_observed(
                &mut source,
                &[],
                prompt,
                tokens,
                &mut output,
                |_, _, _| true,
            ),
            Err(Error::InvalidRequest)
        );
    }
    assert_eq!(
        model_compute::tinyllama_runtime::answer_coding_observed(
            &mut source,
            &[],
            &"a".repeat(513),
            1,
            &mut output,
            |_, _, _| true,
        ),
        Err(Error::InvalidRequest)
    );
    assert_eq!(source.reads, 0);
}

#[test]
fn reports_missing_model_without_returning_an_answer() {
    let mut source = InvalidSource { reads: 0 };
    let mut output = [0; 8];
    assert_eq!(
        answer(&mut source, &[], "hello", 1, &mut output),
        Err(Error::ModelInventory)
    );
}
