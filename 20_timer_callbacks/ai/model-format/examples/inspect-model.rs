// SPDX-License-Identifier: MIT OR Apache-2.0

//! Inspect GGUF metadata on a host; this does not load or run the model.

use std::io::{self, Read};

struct FileSource(std::fs::File);

impl model_format::Source for FileSource {
    type Error = io::Error;

    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        self.0.read_exact(out)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os();
    let program = args.next().unwrap_or_default();
    let path = match (args.next(), args.next()) {
        (Some(path), None) => path,
        _ => return Err(format!("Usage: {} <model.gguf>", program.to_string_lossy()).into()),
    };
    let mut source = FileSource(std::fs::File::open(path)?);
    let metadata = model_format::inspect(&mut source)
        .map_err(|error| format!("GGUF metadata inspection failed: {error:?}"))?;
    println!("GGUF v3 inspection (tensor data and compatibility not validated)");
    println!("Name: {}", metadata.name().unwrap_or("<absent or empty>"));
    println!(
        "Architecture: {}",
        metadata.architecture().unwrap_or("<absent or empty>")
    );
    println!("Metadata entries: {}", metadata.metadata_count);
    println!("Declared tensors: {}", metadata.tensor_count);
    let data_offset = model_format::inspect_tensors(&mut source, &metadata, |tensor| {
        println!(
            "{}: {:?}, type {}, offset {}",
            tensor.name, tensor.dimensions, tensor.kind, tensor.offset
        );
    })
    .map_err(|error| format!("GGUF tensor directory inspection failed: {error:?}"))?;
    println!("Tensor data begins at byte {data_offset}");
    Ok(())
}
