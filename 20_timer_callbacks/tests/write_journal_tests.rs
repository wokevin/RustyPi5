// SPDX-License-Identifier: MIT OR Apache-2.0

//! Fault-injection tests for journal ordering, replay, retry after interrupted
//! recovery, malformed records, protected targets, and durable file-backed writes.

#[path = "../tools/write_journal.rs"]
mod write_journal;

use write_journal::{Change, Disk, Journal};

const N: usize = 32;
const SIZE: usize = 512;
const START: u64 = 4;
const END: u64 = 28;
const LOG: u64 = 5;

struct MemoryDisk {
    durable: [[u8; SIZE]; N],
    cached: [[u8; SIZE]; N],
    fail_at: Option<usize>,
    operations: usize,
    write_through: bool,
    flush_on_failure: bool,
}

impl MemoryDisk {
    fn new() -> Self {
        let mut disk = Self {
            durable: [[0; SIZE]; N], cached: [[0; SIZE]; N],
            fail_at: None, operations: 0, write_through: false, flush_on_failure: false,
        };
        disk.durable[15] = [1; SIZE];
        disk.durable[16] = [2; SIZE];
        disk.cached = disk.durable;
        disk
    }

    fn fail(&mut self) -> bool {
        self.operations += 1;
        self.fail_at == Some(self.operations)
    }

    fn crash(&mut self) {
        self.cached = self.durable;
        self.fail_at = None;
        self.operations = 0;
    }
}

impl Disk for MemoryDisk {
    fn sectors(&self) -> u64 { N as u64 }
    fn read(&mut self, sector: u64, out: &mut [u8; SIZE]) -> Result<(), &'static str> {
        *out = self.cached.get(sector as usize).ok_or("Out of bounds")?.clone();
        Ok(())
    }
    fn write(&mut self, sector: u64, bytes: &[u8; SIZE]) -> Result<(), &'static str> {
        let failed = self.fail();
        *self.cached.get_mut(sector as usize).ok_or("Out of bounds")? = *bytes;
        if self.write_through { self.durable[sector as usize] = *bytes; }
        if failed { Err("Injected write failure") } else { Ok(()) }
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        let failed = self.fail();
        if !failed || self.flush_on_failure { self.durable = self.cached; }
        if failed { Err("Injected flush failure") } else { Ok(()) }
    }
}

fn changes() -> [Change; 2] {
    [Change { sector: 15, data: [3; SIZE] }, Change { sector: 16, data: [4; SIZE] }]
}

fn open(disk: &mut MemoryDisk) -> Journal {
    let mut journal = Journal::new(disk, START, END, LOG).unwrap();
    journal.recover(disk).unwrap();
    disk.operations = 0;
    journal
}

#[test]
fn commit_persists_all_changes_and_clears_the_journal() {
    let mut disk = MemoryDisk::new();
    let mut journal = open(&mut disk);
    journal.commit(&mut disk, &changes()).unwrap();
    disk.crash();
    let mut journal = Journal::new(&disk, START, END, LOG).unwrap();
    journal.recover(&mut disk).unwrap();
    assert_eq!(disk.durable[15], [3; SIZE]);
    assert_eq!(disk.durable[16], [4; SIZE]);
    assert_eq!(disk.durable[LOG as usize], [0; SIZE]);
}

#[test]
fn interruption_at_every_write_and_flush_recovers_old_or_new_state() {
    for write_through in [false, true] {
        for flush_on_failure in [false, true] {
            for cut in 1..=10 {
                let mut disk = MemoryDisk::new();
                let mut journal = open(&mut disk);
                disk.write_through = write_through;
                disk.flush_on_failure = flush_on_failure;
                disk.fail_at = Some(cut);
                assert!(journal.commit(&mut disk, &changes()).is_err(), "cut {cut}");
                assert_eq!(journal.commit(&mut disk, &changes()), Err("Journal recovery required"));
                disk.crash();
                let mut journal = Journal::new(&disk, START, END, LOG).unwrap();
                journal.recover(&mut disk).unwrap();
                let state = (disk.durable[15][0], disk.durable[16][0]);
                assert!(state == (1, 2) || state == (3, 4), "cut {cut}, state {state:?}");
                assert_eq!(disk.durable[15], [state.0; SIZE]);
                assert_eq!(disk.durable[16], [state.1; SIZE]);
                assert_eq!(disk.durable[LOG as usize], [0; SIZE]);
            }
        }
    }
}

#[test]
fn recovery_itself_can_be_interrupted_and_retried() {
    for cut in 1..=5 {
        let mut disk = MemoryDisk::new();
        let mut journal = open(&mut disk);
        disk.fail_at = Some(6);
        assert!(journal.commit(&mut disk, &changes()).is_err());
        disk.crash();
        let mut journal = Journal::new(&disk, START, END, LOG).unwrap();
        disk.fail_at = Some(cut);
        assert!(journal.recover(&mut disk).is_err());
        assert_eq!(journal.commit(&mut disk, &changes()), Err("Journal recovery required"));
        disk.crash();
        journal.recover(&mut disk).unwrap();
        assert_eq!(disk.durable[15], [3; SIZE]);
        assert_eq!(disk.durable[16], [4; SIZE]);
    }
}

#[test]
fn corrupt_or_out_of_range_requests_never_write_targets() {
    let mut disk = MemoryDisk::new();
    assert!(Journal::new(&disk, START, END, END - 4).is_err());
    let mut journal = open(&mut disk);
    for target in [START - 1, END, LOG, LOG + 4] {
        let bad = [Change { sector: target, data: [9; SIZE] }];
        assert_eq!(journal.commit(&mut disk, &bad), Err("Invalid or duplicate transaction target"));
    }
    let duplicate = [Change { sector: 15, data: [9; SIZE] }, Change { sector: 15, data: [8; SIZE] }];
    assert_eq!(journal.commit(&mut disk, &duplicate), Err("Invalid or duplicate transaction target"));
    assert_eq!(journal.commit(&mut disk, &[]), Err("Invalid transaction size"));
    assert_eq!(disk.durable[15], [1; SIZE]);
    disk.cached[LOG as usize][0] = 1;
    assert_eq!(journal.recover(&mut disk), Err("Invalid journal header"));
    assert_eq!(journal.commit(&mut disk, &changes()), Err("Journal recovery required"));
}

#[test]
fn corrupt_log_data_never_partially_replays() {
    let mut disk = MemoryDisk::new();
    let mut journal = open(&mut disk);
    disk.fail_at = Some(6);
    assert!(journal.commit(&mut disk, &changes()).is_err());
    disk.crash();
    disk.cached[(LOG + 2) as usize][0] ^= 1;
    assert_eq!(journal.recover(&mut disk), Err("Invalid journal data checksum"));
    assert_eq!(disk.cached[15], [1; SIZE]);
    assert_eq!(disk.cached[16], [2; SIZE]);
}

#[test]
fn checksummed_journal_cannot_replay_into_protected_sectors() {
    let mut disk = MemoryDisk::new();
    let mut journal = open(&mut disk);
    disk.fail_at = Some(6);
    assert!(journal.commit(&mut disk, &changes()).is_err());
    disk.crash();
    let header = &mut disk.cached[LOG as usize];
    header[16..24].copy_from_slice(&0u64.to_le_bytes());
    header[12..16].fill(0);
    let mut state = !0u32;
    for &byte in header.iter() {
        state ^= byte as u32;
        for _ in 0..8 {
            state = (state >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(state & 1));
        }
    }
    header[12..16].copy_from_slice(&(!state).to_le_bytes());
    assert_eq!(journal.recover(&mut disk), Err("Invalid journal target"));
    assert_eq!(disk.cached[0], [0; SIZE]);
    assert_eq!(disk.cached[15], [1; SIZE]);
}

#[test]
fn committed_data_survives_closing_a_disposable_disk_file() {
    use std::fs::OpenOptions;
    use std::io::{Read, Seek, SeekFrom, Write};
    struct FileDisk(std::fs::File);
    impl Disk for FileDisk {
        fn sectors(&self) -> u64 { N as u64 }
        fn read(&mut self, sector: u64, out: &mut [u8; SIZE]) -> Result<(), &'static str> {
            if sector >= self.sectors() { return Err("Out of bounds"); }
            self.0.seek(SeekFrom::Start(sector * SIZE as u64)).map_err(|_| "Seek failed")?;
            self.0.read_exact(out).map_err(|_| "Read failed")
        }
        fn write(&mut self, sector: u64, data: &[u8; SIZE]) -> Result<(), &'static str> {
            if sector >= self.sectors() { return Err("Out of bounds"); }
            self.0.seek(SeekFrom::Start(sector * SIZE as u64)).map_err(|_| "Seek failed")?;
            self.0.write_all(data).map_err(|_| "Write failed")
        }
        fn flush(&mut self) -> Result<(), &'static str> { self.0.sync_all().map_err(|_| "Flush failed") }
    }
    let path = std::env::temp_dir().join(format!("rustypi5-journal-{}-{}.img", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
    file.set_len((N * SIZE) as u64).unwrap();
    let mut disk = FileDisk(file);
    let mut journal = Journal::new(&disk, START, END, LOG).unwrap();
    journal.recover(&mut disk).unwrap();
    journal.commit(&mut disk, &changes()).unwrap();
    drop(disk);
    let file = OpenOptions::new().read(true).write(true).open(&path).unwrap();
    let mut disk = FileDisk(file);
    let mut journal = Journal::new(&disk, START, END, LOG).unwrap();
    journal.recover(&mut disk).unwrap();
    let mut bytes = [0; SIZE];
    disk.read(15, &mut bytes).unwrap();
    assert_eq!(bytes, [3; SIZE]);
    disk.read(16, &mut bytes).unwrap();
    assert_eq!(bytes, [4; SIZE]);
    disk.read(0, &mut bytes).unwrap();
    assert_eq!(bytes, [0; SIZE]);
    drop(disk);
    std::fs::remove_file(path).unwrap();
}
