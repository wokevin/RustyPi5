// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded, read-only model bytes from a dedicated GPT partition.

use super::{gpt, SectorRead};

// GPT byte order for 60c8a9b5-d689-4bb5-b97a-356d59682d13.
const MODEL_TYPE: [u8; 16] = [
    0xb5, 0xa9, 0xc8, 0x60, 0x89, 0xd6, 0xb5, 0x4b, 0xb9, 0x7a, 0x35, 0x6d, 0x59, 0x68, 0x2d, 0x13,
];

/// The caller must exclusively own the disk and keep its contents stable.
pub(crate) struct PartitionModelSource<'a, D: SectorRead> {
    disk: &'a mut D,
    start: u64,
    length: u64,
    position: u64,
}

impl<'a, D: SectorRead> PartitionModelSource<'a, D> {
    pub(crate) fn open(disk: &'a mut D) -> Result<Self, &'static str> {
        let matches = gpt::inspect(disk, gpt::Selector::Type(MODEL_TYPE))?;
        if matches.count != 1 {
            return Err("Expected exactly one model partition");
        }
        let partition = matches.first.ok_or("Model partition missing")?;
        let sectors = partition.last_lba - partition.first_lba + 1;
        let capacity = sectors
            .checked_sub(1)
            .and_then(|n| n.checked_mul(512))
            .ok_or("Invalid model partition size")?;
        let mut header = [0; 512];
        disk.read_sector(partition.first_lba, &mut header)?;
        if &header[..8] != b"RPI5MOD1" || header[16..].iter().any(|byte| *byte != 0) {
            return Err("Invalid model partition header");
        }
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&header[8..16]);
        let length = u64::from_le_bytes(bytes);
        if length == 0 || length > capacity {
            return Err("Invalid model partition length");
        }
        Ok(Self {
            disk,
            start: partition.first_lba + 1,
            length,
            position: 0,
        })
    }

    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let end = offset
            .checked_add(out.len() as u64)
            .ok_or("Model read offset overflow")?;
        if end > self.length {
            return Err("Model read past end of partition payload");
        }
        let mut position = offset;
        let mut written = 0;
        let mut sector = [0; 512];
        while written < out.len() {
            self.disk
                .read_sector(self.start + position / 512, &mut sector)?;
            let within = (position % 512) as usize;
            let count = core::cmp::min(512 - within, out.len() - written);
            out[written..written + count].copy_from_slice(&sector[within..within + count]);
            position += count as u64;
            written += count;
        }
        Ok(())
    }
}

impl<D: SectorRead> model_format::Source for PartitionModelSource<'_, D> {
    type Error = &'static str;

    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        self.read_at(self.position, out)?;
        self.position += out.len() as u64;
        Ok(())
    }
}

impl<D: SectorRead> model_compute::ModelSource for PartitionModelSource<'_, D> {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.length
    }

    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        self.read_at(offset, out)
    }
}
