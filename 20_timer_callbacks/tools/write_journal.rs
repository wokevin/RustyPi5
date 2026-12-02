// SPDX-License-Identifier: MIT OR Apache-2.0

//! Redo journal for sector transactions, used by QEMU directory creation.
//! Durability depends on atomic sectors and correctly ordered device flushes.

const SECTOR_SIZE: usize = 512;
const MAX_ENTRIES: usize = 4;
const MAGIC: &[u8; 8] = b"RPJTEST1";

/// Sector device whose successful flush orders and persists preceding writes.
///
/// Implementations must reject out-of-range sectors. The journal's recovery
/// guarantees rely on atomic sector writes and on `flush` making all earlier
/// writes durable before it returns successfully.
pub trait Disk {
    /// Return the number of addressable sectors, indexed from zero.
    fn sectors(&self) -> u64;

    /// Read one complete sector; return an error if the device cannot satisfy it.
    fn read(&mut self, sector: u64, data: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str>;

    /// Replace one complete sector; return an error if the write fails.
    fn write(&mut self, sector: u64, data: &[u8; SECTOR_SIZE]) -> Result<(), &'static str>;

    /// Persist and order all preceding successful writes.
    fn flush(&mut self) -> Result<(), &'static str>;
}

/// Complete replacement data for one target sector in a journal transaction.
pub struct Change {
    /// Absolute sector number in the `Disk` address space.
    pub sector: u64,
    /// The full replacement sector contents.
    pub data: [u8; SECTOR_SIZE],
}

/// Bounded redo journal; successful recovery is required before the first commit.
///
/// A failed commit or recovery leaves the instance unready; retry recovery
/// before issuing another commit. The journal reserves its header and four data
/// sectors inside the supplied partition bounds.
pub struct Journal {
    start: u64,
    end: u64,
    journal: u64,
    ready: bool,
}

/// Compute the reflected CRC-32 used for journal headers and payload sectors.
fn crc(bytes: &[u8]) -> u32 {
    let mut state = !0u32;
    for &byte in bytes {
        state ^= byte as u32;
        for _ in 0..8 {
            state = (state >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(state & 1));
        }
    }
    !state
}

/// Decode a little-endian word from a range that the caller has validated.
fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

/// Decode a little-endian double word from a validated range.
fn u64_at(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

impl Journal {
    /// Validate partition and journal bounds without reading or writing the disk.
    ///
    /// `start..end` is the allowed partition range, and `journal` identifies the
    /// header sector followed by four reserved data sectors. Call [`recover`](Self::recover)
    /// before the first [`commit`](Self::commit).
    pub fn new(disk: &impl Disk, start: u64, end: u64, journal: u64) -> Result<Self, &'static str> {
        let journal_end = journal
            .checked_add(1 + MAX_ENTRIES as u64)
            .ok_or("Journal bounds overflow")?;
        if start >= end || end > disk.sectors() || journal < start || journal_end > end {
            return Err("Invalid journal or partition bounds");
        }
        Ok(Self {
            start,
            end,
            journal,
            ready: false,
        })
    }

    /// Exclude out-of-partition sectors and the complete journal reservation.
    fn target_valid(&self, sector: u64) -> bool {
        sector >= self.start
            && sector < self.end
            && (sector < self.journal || sector >= self.journal + 1 + MAX_ENTRIES as u64)
    }

    fn header(&self, disk: &mut impl Disk) -> Result<[u8; SECTOR_SIZE], &'static str> {
        let mut header = [0; SECTOR_SIZE];
        disk.read(self.journal, &mut header)?;
        Ok(header)
    }

    /// Commit one to four distinct sector replacements using ordered flushes.
    ///
    /// Returns an error for an unready journal, empty/oversized transactions,
    /// duplicate or reserved targets, and device failures. An error after commit
    /// begins requires recovery and may still result in the replacements
    /// appearing after replay. No atomicity beyond the device's sector-write and
    /// flush guarantees is implied.
    pub fn commit(&mut self, disk: &mut impl Disk, changes: &[Change]) -> Result<(), &'static str> {
        if !self.ready {
            return Err("Journal recovery required");
        }
        if changes.is_empty() || changes.len() > MAX_ENTRIES {
            return Err("Invalid transaction size");
        }
        for (index, change) in changes.iter().enumerate() {
            if !self.target_valid(change.sector)
                || changes[..index]
                    .iter()
                    .any(|other| other.sector == change.sector)
            {
                return Err("Invalid or duplicate transaction target");
            }
        }
        self.ready = false;
        if self.header(disk)? != [0; SECTOR_SIZE] {
            return Err("Journal recovery required");
        }
        let mut header = [0u8; SECTOR_SIZE];
        header[..8].copy_from_slice(MAGIC);
        header[8..12].copy_from_slice(&(changes.len() as u32).to_le_bytes());
        for (index, change) in changes.iter().enumerate() {
            let entry = 16 + index * 16;
            header[entry..entry + 8].copy_from_slice(&change.sector.to_le_bytes());
            header[entry + 8..entry + 12].copy_from_slice(&crc(&change.data).to_le_bytes());
            disk.write(self.journal + 1 + index as u64, &change.data)?;
        }
        disk.flush()?;
        let checksum = crc(&header);
        header[12..16].copy_from_slice(&checksum.to_le_bytes());
        disk.write(self.journal, &header)?;
        disk.flush()?;
        for change in changes {
            disk.write(change.sector, &change.data)?;
        }
        disk.flush()?;
        disk.write(self.journal, &[0; SECTOR_SIZE])?;
        disk.flush()?;
        self.ready = true;
        Ok(())
    }

    /// Validate and replay a pending committed record, then clear the journal.
    ///
    /// An empty journal is a successful no-op. Returns errors for malformed or
    /// corrupt records and device failures; callers must not proceed with writes
    /// until recovery succeeds.
    pub fn recover(&mut self, disk: &mut impl Disk) -> Result<(), &'static str> {
        self.ready = false;
        let mut header = self.header(disk)?;
        if header == [0; SECTOR_SIZE] {
            disk.flush()?;
            self.ready = true;
            return Ok(());
        }
        let checksum = u32_at(&header, 12);
        header[12..16].fill(0);
        let count = u32_at(&header, 8) as usize;
        if &header[..8] != MAGIC || count == 0 || count > MAX_ENTRIES || crc(&header) != checksum {
            return Err("Invalid journal header");
        }
        let mut changes = [
            Change {
                sector: 0,
                data: [0; SECTOR_SIZE],
            },
            Change {
                sector: 0,
                data: [0; SECTOR_SIZE],
            },
            Change {
                sector: 0,
                data: [0; SECTOR_SIZE],
            },
            Change {
                sector: 0,
                data: [0; SECTOR_SIZE],
            },
        ];
        for index in 0..count {
            let entry = 16 + index * 16;
            let sector = u64_at(&header, entry);
            if !self.target_valid(sector)
                || changes[..index].iter().any(|other| other.sector == sector)
            {
                return Err("Invalid journal target");
            }
            changes[index].sector = sector;
            disk.read(self.journal + 1 + index as u64, &mut changes[index].data)?;
            if crc(&changes[index].data) != u32_at(&header, entry + 8) {
                return Err("Invalid journal data checksum");
            }
        }
        for change in &changes[..count] {
            disk.write(change.sector, &change.data)?;
        }
        disk.flush()?;
        disk.write(self.journal, &[0; SECTOR_SIZE])?;
        disk.flush()?;
        self.ready = true;
        Ok(())
    }
}
