// SPDX-License-Identifier: MIT OR Apache-2.0

//! Validate bounded sector views: checked construction, relative indexing, nested
//! bounds, device-error propagation, and journal confinement to the assigned range.

#[path = "../../kernel/src/storage.rs"]
mod storage;
#[path = "../../tools/write_journal.rs"]
mod write_journal;

use storage::{BlockDevice, StorageRange};
use write_journal::{Change, Disk, Journal};

struct Mock {
    data: [[u8; 512]; 24],
    reads: usize,
    writes: usize,
    flushes: usize,
    fail: bool,
}

impl Mock {
    fn new() -> Self {
        Self { data: [[0; 512]; 24], reads: 0, writes: 0, flushes: 0, fail: false }
    }
}

impl BlockDevice for Mock {
    fn sectors(&self) -> u64 { self.data.len() as u64 }
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        self.reads += 1;
        if self.fail { return Err("Device failure"); }
        *output = *self.data.get(sector as usize).ok_or("Device bounds")?;
        Ok(())
    }
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        self.writes += 1;
        if self.fail { return Err("Device failure"); }
        *self.data.get_mut(sector as usize).ok_or("Device bounds")? = *data;
        Ok(())
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        self.flushes += 1;
        if self.fail { Err("Device failure") } else { Ok(()) }
    }
}

impl<D: BlockDevice> Disk for StorageRange<'_, D> {
    fn sectors(&self) -> u64 { BlockDevice::sectors(self) }
    fn read(&mut self, sector: u64, data: &mut [u8; 512]) -> Result<(), &'static str> {
        self.read_sector(sector, data)
    }
    fn write(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        self.write_sector(sector, data)
    }
    fn flush(&mut self) -> Result<(), &'static str> { BlockDevice::flush(self) }
}

#[test]
fn rejects_invalid_range_and_overflow() {
    let mut disk = Mock::new();
    assert!(StorageRange::new(&mut disk, 0, 0).is_err());
    assert!(StorageRange::new(&mut disk, 23, 2).is_err());
    assert!(StorageRange::new(&mut disk, 25, 1).is_err());
    assert!(StorageRange::new(&mut disk, u64::MAX, 2).is_err());
    assert!(StorageRange::new(&mut disk, 0, 24).is_ok());
}

#[test]
fn confines_reads_and_writes_to_assigned_relative_range() {
    let mut disk = Mock::new();
    disk.data[3] = [3; 512];
    disk.data[4] = [4; 512];
    disk.data[9] = [9; 512];
    disk.data[10] = [10; 512];
    {
        let mut range = StorageRange::new(&mut disk, 4, 6).unwrap();
        assert_eq!(BlockDevice::sectors(&range), 6);
        let mut bytes = [0; 512];
        range.read_sector(0, &mut bytes).unwrap();
        assert_eq!(bytes, [4; 512]);
        range.read_sector(5, &mut bytes).unwrap();
        assert_eq!(bytes, [9; 512]);
        range.write_sector(0, &[11; 512]).unwrap();
        range.write_sector(5, &[12; 512]).unwrap();
        for sector in [6, 10, u64::MAX] {
            assert_eq!(range.read_sector(sector, &mut bytes), Err("Sector outside storage range"));
            assert_eq!(range.write_sector(sector, &[99; 512]), Err("Sector outside storage range"));
        }
        BlockDevice::flush(&mut range).unwrap();
    }
    assert_eq!(disk.reads, 2);
    assert_eq!(disk.writes, 2);
    assert_eq!(disk.flushes, 1);
    assert_eq!(disk.data[3], [3; 512]);
    assert_eq!(disk.data[4], [11; 512]);
    assert_eq!(disk.data[9], [12; 512]);
    assert_eq!(disk.data[10], [10; 512]);
}

#[test]
fn nested_ranges_remain_inside_original_assignment() {
    let mut disk = Mock::new();
    {
        let mut outer = StorageRange::new(&mut disk, 4, 10).unwrap();
        assert!(StorageRange::new(&mut outer, 9, 2).is_err());
        let mut inner = StorageRange::new(&mut outer, 3, 2).unwrap();
        inner.write_sector(1, &[7; 512]).unwrap();
        assert_eq!(inner.write_sector(2, &[8; 512]), Err("Sector outside storage range"));
    }
    assert_eq!(disk.data[8], [7; 512]);
    assert_eq!(disk.data[9], [0; 512]);
}

#[test]
fn underlying_device_errors_are_propagated() {
    let mut disk = Mock::new();
    disk.fail = true;
    let mut range = StorageRange::new(&mut disk, 4, 6).unwrap();
    assert_eq!(range.read_sector(0, &mut [0; 512]), Err("Device failure"));
    assert_eq!(range.write_sector(0, &[0; 512]), Err("Device failure"));
    assert_eq!(BlockDevice::flush(&mut range), Err("Device failure"));
}

#[test]
fn journal_operates_only_on_its_bounded_storage_view() {
    let mut disk = Mock::new();
    disk.data[0] = [0xa5; 512];
    disk.data[23] = [0x5a; 512];
    {
        let mut range = StorageRange::new(&mut disk, 4, 16).unwrap();
        let mut journal = Journal::new(&range, 0, 16, 0).unwrap();
        journal.recover(&mut range).unwrap();
        journal.commit(&mut range, &[Change { sector: 15, data: [7; 512] }]).unwrap();
        assert_eq!(journal.commit(&mut range, &[Change { sector: 16, data: [8; 512] }]),
            Err("Invalid or duplicate transaction target"));
    }
    assert_eq!(disk.data[19], [7; 512]);
    assert_eq!(disk.data[0], [0xa5; 512]);
    assert_eq!(disk.data[23], [0x5a; 512]);
}
