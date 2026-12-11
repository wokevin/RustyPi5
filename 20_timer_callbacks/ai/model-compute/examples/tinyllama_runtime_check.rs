// SPDX-License-Identifier: MIT OR Apache-2.0

//! Exercise the reusable bounded TinyLlama response runtime with a local model.

use model_compute::{tinyllama_runtime, ModelSource};

struct ModelBytes {
    bytes: Vec<u8>,
    position: usize,
}

impl model_format::Source for ModelBytes {
    type Error = &'static str;

    fn read_exact(&mut self, output: &mut [u8]) -> Result<(), Self::Error> {
        let end = self
            .position
            .checked_add(output.len())
            .ok_or("offset overflow")?;
        output.copy_from_slice(
            self.bytes
                .get(self.position..end)
                .ok_or("truncated model")?,
        );
        self.position = end;
        Ok(())
    }
}

impl ModelSource for ModelBytes {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, output: &mut [u8]) -> Result<(), Self::Error> {
        let start = usize::try_from(offset).map_err(|_| "offset overflow")?;
        let end = start.checked_add(output.len()).ok_or("offset overflow")?;
        output.copy_from_slice(self.bytes.get(start..end).ok_or("truncated model")?);
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (model, merges, prompt, count, coding) = match (
        args.next(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) {
        (Some(model), Some(merges), Some(prompt), Some(count), mode, None)
            if mode.is_none() || mode.as_deref() == Some(std::ffi::OsStr::new("--coding")) => {
            (model, merges, prompt, count, mode.is_some())
        }
        _ => return Err(
            "Usage: tinyllama_runtime_check <model.gguf> <merges.bin> <prompt> <max-new-tokens> [--coding]"
                .into(),
        ),
    };
    let mut source = ModelBytes {
        bytes: std::fs::read(model)?,
        position: 0,
    };
    let merges = std::fs::read(merges)?;
    let prompt = prompt.into_string().map_err(|_| "prompt is not UTF-8")?;
    let count = count
        .into_string()
        .map_err(|_| "count is not UTF-8")?
        .parse()?;
    let mut output = [0; 65536];
    let used = if coding {
        let reply = tinyllama_runtime::answer_coding_observed(
            &mut source,
            &merges,
            &prompt,
            count,
            &mut output,
            |_, _, _| true,
        )
        .map_err(|error| format!("inference failed: {error:?}"))?;
        if reply.token_limit_reached {
            eprintln!("Reply reached token limit; may be incomplete");
        }
        reply.bytes
    } else {
        tinyllama_runtime::answer(&mut source, &merges, &prompt, count, &mut output)
            .map_err(|error| format!("inference failed: {error:?}"))?
    };
    println!("{}", String::from_utf8_lossy(&output[..used]));
    Ok(())
}
