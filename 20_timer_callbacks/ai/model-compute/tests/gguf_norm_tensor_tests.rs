// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{read_norm_tensor, ModelSource, TensorError};
use model_format::Tensor;

struct Bytes<'a> {
    data: &'a [u8],
    fail: bool,
    reads: usize,
}

impl ModelSource for Bytes<'_> {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, output: &mut [u8]) -> Result<(), Self::Error> {
        self.reads += 1;
        if self.fail {
            return Err("read failure");
        }
        let start = usize::try_from(offset).map_err(|_| "offset")?;
        let end = start.checked_add(output.len()).ok_or("offset")?;
        output.copy_from_slice(self.data.get(start..end).ok_or("truncated")?);
        Ok(())
    }
}

fn tensor(kind: u32, offset: u64) -> Tensor<'static> {
    Tensor {
        name: "output_norm.weight",
        dimensions: &[3],
        kind,
        offset,
    }
}

#[test]
fn reads_f32_and_f16_vectors_at_tensor_data_offset() {
    for (kind, data) in [
        (0, vec![0, 0, 128, 63, 0, 0, 0, 192, 0, 0, 0, 63]),
        (1, vec![0, 60, 0, 192, 0, 56]),
    ] {
        let mut bytes = vec![0; 7];
        bytes.extend(data);
        let mut source = Bytes {
            data: &bytes,
            fail: false,
            reads: 0,
        };
        let mut output = [0.0; 3];
        let mut scratch = [0; 12];
        read_norm_tensor(&mut source, 3, &tensor(kind, 4), &mut output, &mut scratch).unwrap();
        assert_eq!(output, [1.0, -2.0, 0.5]);
        assert_eq!(source.reads, 1);
    }
}

#[test]
fn rejects_invalid_layout_without_reading_or_changing_output() {
    let mut source = Bytes {
        data: &[0; 32],
        fail: false,
        reads: 0,
    };
    let mut output = [7.0; 3];
    let mut scratch = [0; 12];
    assert_eq!(
        read_norm_tensor(&mut source, 0, &tensor(2, 0), &mut output, &mut scratch),
        Err(TensorError::UnsupportedType(2))
    );
    assert_eq!(
        read_norm_tensor(
            &mut source,
            0,
            &tensor(0, 0),
            &mut output[..2],
            &mut scratch
        ),
        Err(TensorError::InvalidDimensions)
    );
    assert_eq!(
        read_norm_tensor(
            &mut source,
            u64::MAX,
            &tensor(0, 1),
            &mut output,
            &mut scratch
        ),
        Err(TensorError::SizeOverflow)
    );
    assert_eq!(
        read_norm_tensor(&mut source, 0, &tensor(0, 24), &mut output, &mut scratch),
        Err(TensorError::TensorOutOfBounds)
    );
    assert_eq!(
        read_norm_tensor(
            &mut source,
            0,
            &tensor(0, 0),
            &mut output,
            &mut scratch[..11]
        ),
        Err(TensorError::ScratchTooSmall)
    );
    assert_eq!(output, [7.0; 3]);
    assert_eq!(source.reads, 0);
}

#[test]
fn read_failure_or_nonfinite_value_does_not_change_output() {
    for data in [
        vec![0, 60, 0, 124, 0, 56],
        vec![0, 0, 128, 63, 0, 0, 192, 127, 0, 0, 0, 63],
    ] {
        let kind = if data.len() == 6 { 1 } else { 0 };
        let mut source = Bytes {
            data: &data,
            fail: false,
            reads: 0,
        };
        let mut output = [7.0; 3];
        assert_eq!(
            read_norm_tensor(&mut source, 0, &tensor(kind, 0), &mut output, &mut [0; 12]),
            Err(TensorError::NonFiniteInput)
        );
        assert_eq!(output, [7.0; 3]);
        source.fail = true;
        assert_eq!(
            read_norm_tensor(&mut source, 0, &tensor(kind, 0), &mut output, &mut [0; 12]),
            Err(TensorError::Source("read failure"))
        );
        assert_eq!(output, [7.0; 3]);
    }
}
