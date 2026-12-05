// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../../kernel/src/filesystem.rs"]
mod filesystem;

use filesystem::{partition_model_source::PartitionModelSource, SectorRead};
use model_compute::ModelSource;
use model_format::Source;
use std::collections::BTreeMap;

const TYPE: [u8; 16] = [
    0xb5, 0xa9, 0xc8, 0x60, 0x89, 0xd6, 0xb5, 0x4b, 0xb9, 0x7a, 0x35, 0x6d, 0x59, 0x68, 0x2d, 0x13,
];
const FIRST: u64 = 2048;
const SIZE: u64 = 140 * 1024 * 1024 + 17;

struct Disk {
    sectors: u64,
    data: BTreeMap<u64, [u8; 512]>,
    fail: Option<u64>,
}

impl SectorRead for Disk {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read_sector(&mut self, lba: u64, out: &mut [u8; 512]) -> Result<(), &'static str> {
        if lba >= self.sectors || self.fail == Some(lba) {
            return Err("Injected read failure");
        }
        *out = self.data.get(&lba).copied().unwrap_or([0; 512]);
        Ok(())
    }
}

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put64(data: &mut [u8], at: usize, value: u64) {
    data[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn crc(data: &[u8]) -> u32 {
    let mut value = !0u32;
    for &byte in data {
        value ^= byte as u32;
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(value & 1));
        }
    }
    !value
}

fn fixture(duplicate: bool) -> Disk {
    let payload_sectors = (SIZE + 511) / 512;
    let last = FIRST + payload_sectors;
    let sectors = last + 100;
    let mut entries = [0u8; 16384];
    entries[..16].copy_from_slice(&TYPE);
    put64(&mut entries, 32, FIRST);
    put64(&mut entries, 40, last);
    if duplicate {
        entries[128..144].copy_from_slice(&TYPE);
        put64(&mut entries, 160, last + 1);
        put64(&mut entries, 168, last + 2);
    }
    let mut header = [0u8; 512];
    header[..8].copy_from_slice(b"EFI PART");
    put32(&mut header, 8, 0x10000);
    put32(&mut header, 12, 92);
    put64(&mut header, 24, 1);
    put64(&mut header, 32, sectors - 1);
    put64(&mut header, 40, 34);
    put64(&mut header, 48, sectors - 34);
    put64(&mut header, 72, 2);
    put32(&mut header, 80, 128);
    put32(&mut header, 84, 128);
    put32(&mut header, 88, crc(&entries));
    let checksum = crc(&header[..92]);
    put32(&mut header, 16, checksum);
    let mut data = BTreeMap::new();
    data.insert(1, header);
    for (index, chunk) in entries.chunks_exact(512).enumerate() {
        let mut sector = [0; 512];
        sector.copy_from_slice(chunk);
        data.insert(index as u64 + 2, sector);
    }
    let mut model_header = [0; 512];
    model_header[..8].copy_from_slice(b"RPI5MOD1");
    put64(&mut model_header, 8, SIZE);
    data.insert(FIRST, model_header);
    let mut first = [0; 512];
    first[..4].copy_from_slice(b"GGUF");
    put32(&mut first, 4, 3);
    first[510..].copy_from_slice(b"AB");
    data.insert(FIRST + 1, first);
    let mut second = [0; 512];
    second[..2].copy_from_slice(b"CD");
    data.insert(FIRST + 2, second);
    let mut end = [0; 512];
    end[16] = 0x5a;
    data.insert(FIRST + 1 + SIZE / 512, end);
    Disk {
        sectors,
        data,
        fail: None,
    }
}

#[test]
fn large_model_partition_supports_metadata_and_bounded_streaming() {
    let mut disk = fixture(false);
    let mut source = PartitionModelSource::open(&mut disk).unwrap();
    assert_eq!(source.len(), SIZE);
    let metadata = model_format::inspect(&mut source).unwrap();
    assert_eq!(metadata.tensor_count, 0);
    let mut crossing = [0; 4];
    source.read_exact_at(510, &mut crossing).unwrap();
    assert_eq!(&crossing, b"ABCD");
    let mut tail = [0];
    source.read_exact_at(SIZE - 1, &mut tail).unwrap();
    assert_eq!(tail, [0x5a]);
    assert!(source.read_exact_at(SIZE, &mut tail).is_err());
    assert!(source.read_exact_at(u64::MAX, &mut tail).is_err());
    let mut following = [1];
    source.read_exact(&mut following).unwrap();
    assert_eq!(following, [0]);
}

#[test]
fn tokenizer_arrays_stream_from_partition_across_sectors() {
    fn string(out: &mut Vec<u8>, value: &[u8]) {
        out.extend_from_slice(&(value.len() as u64).to_le_bytes());
        out.extend_from_slice(value);
    }
    fn array(out: &mut Vec<u8>, name: &[u8], kind: u32) {
        string(out, name);
        out.extend_from_slice(&9u32.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&1u64.to_le_bytes());
    }
    let mut model = b"GGUF".to_vec();
    model.extend_from_slice(&3u32.to_le_bytes());
    model.extend_from_slice(&0u64.to_le_bytes());
    model.extend_from_slice(&3u64.to_le_bytes());
    array(&mut model, b"tokenizer.ggml.tokens", 8);
    string(&mut model, &[b'x'; 600]);
    array(&mut model, b"tokenizer.ggml.scores", 6);
    model.extend_from_slice(&1.5f32.to_le_bytes());
    array(&mut model, b"tokenizer.ggml.token_type", 5);
    model.extend_from_slice(&1i32.to_le_bytes());
    let mut disk = fixture(false);
    for (index, chunk) in model.chunks(512).enumerate() {
        let mut sector = [0; 512];
        sector[..chunk.len()].copy_from_slice(chunk);
        disk.data.insert(FIRST + 1 + index as u64, sector);
    }
    let mut source = PartitionModelSource::open(&mut disk).unwrap();
    let mut found = Vec::new();
    let metadata = model_format::inspect_tokenizer(&mut source, |entry| match entry {
        model_format::TokenizerEntry::Token(id, text) => found.push((id, text.len(), 0)),
        model_format::TokenizerEntry::Score(id, score) => found.push((id, 0, score.to_bits())),
        model_format::TokenizerEntry::TokenType(id, kind) => found.push((id, 0, kind as u32)),
    }).unwrap();
    assert_eq!(found, [(0, 600, 0), (0, 0, 1.5f32.to_bits()), (0, 0, 1)]);
    assert_eq!(model_format::inspect_tensors(&mut source, &metadata, |_| {}).unwrap(),
               ((model.len() + 31) / 32 * 32) as u64);
}

#[test]
fn partition_validation_and_read_failures_are_reported() {
    let mut duplicate = fixture(true);
    assert!(PartitionModelSource::open(&mut duplicate).is_err());
    let mut bad = fixture(false);
    bad.data.get_mut(&FIRST).unwrap()[16] = 1;
    assert!(PartitionModelSource::open(&mut bad).is_err());
    let mut bad = fixture(false);
    put64(bad.data.get_mut(&FIRST).unwrap(), 8, u64::MAX);
    assert!(PartitionModelSource::open(&mut bad).is_err());
    let mut bad = fixture(false);
    bad.fail = Some(FIRST + 2);
    let mut source = PartitionModelSource::open(&mut bad).unwrap();
    assert_eq!(
        source.read_exact_at(512, &mut [0]),
        Err("Injected read failure")
    );
}

#[test]
fn created_model_image_is_readable_by_partition_adapter() {
    use std::{
        fs,
        io::{Read, Seek, SeekFrom},
        process::Command,
    };
    struct FileDisk(fs::File, u64);
    impl SectorRead for FileDisk {
        fn sectors(&self) -> u64 {
            self.1
        }
        fn read_sector(&mut self, lba: u64, out: &mut [u8; 512]) -> Result<(), &'static str> {
            if lba >= self.1 {
                return Err("Sector out of bounds");
            }
            self.0
                .seek(SeekFrom::Start(lba * 512))
                .map_err(|_| "Seek failed")?;
            self.0.read_exact(out).map_err(|_| "Read failed")
        }
    }
    struct TempDir(std::path::PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).expect("Remove model test directory");
        }
    }
    let path = std::env::temp_dir().join(format!("rustypi5-model-image-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let temporary = TempDir(path);
    let input = temporary.0.join("fixture.gguf");
    let image = temporary.0.join("fixture.img");
    let mut model = b"GGUF\x03\0\0\0".to_vec();
    model.extend_from_slice(&[0; 16]);
    model.extend((0..1024).map(|value| (value % 251) as u8));
    fs::write(&input, &model).unwrap();
    let python = std::env::var_os("RUSTYPI5_TEST_PYTHON").unwrap_or_else(|| "python".into());
    let script = std::path::Path::new("tools").join("create_model_partition_image.py");
    let status = Command::new(python)
        .arg("-B")
        .arg(script)
        .arg(&input)
        .arg(&image)
        .status()
        .unwrap();
    assert!(status.success(), "Model image builder failed");
    let file = fs::File::open(&image).unwrap();
    let sectors = file.metadata().unwrap().len() / 512;
    let mut disk = FileDisk(file, sectors);
    let mut source = PartitionModelSource::open(&mut disk).unwrap();
    assert_eq!(source.len(), model.len() as u64);
    assert_eq!(model_format::inspect(&mut source).unwrap().tensor_count, 0);
    let mut bytes = vec![0; model.len()];
    source.read_exact_at(0, &mut bytes).unwrap();
    assert_eq!(bytes, model);
}
