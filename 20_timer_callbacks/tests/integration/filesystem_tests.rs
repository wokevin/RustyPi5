// SPDX-License-Identifier: MIT OR Apache-2.0

//! Host integration tests for filesystem metadata, permissions, path operations,
//! bounded file updates, journal recovery, and malformed on-disk input. The test
//! disk uses an overlay so failed operations can be checked without modifying
//! the supplied disposable image.

#[path = "../../kernel/src/filesystem.rs"]
mod filesystem;
#[path = "../../tools/write_journal.rs"]
mod write_journal;

use filesystem::{Filesystem, Identity, SectorRead};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
};

const ROOT: u64 = 133120;
const USER: Identity = Identity {
    uid: 1000,
    gid: 1000,
};
const OTHER: Identity = Identity {
    uid: 1001,
    gid: 1001,
};

struct Disk {
    file: File,
    sectors: u64,
    overlay: BTreeMap<u64, [u8; 512]>,
    fail_at: Option<u64>,
    fail_data: bool,
}

impl Disk {
    fn open() -> Self {
        let file =
            File::open(std::env::var_os("RUSTYPI5_TEST_IMAGE").expect("Set RUSTYPI5_TEST_IMAGE"))
                .unwrap();
        let sectors = file.metadata().unwrap().len() / 512;
        Self {
            file,
            sectors,
            overlay: BTreeMap::new(),
            fail_at: None,
            fail_data: false,
        }
    }

    fn change(&mut self, lba: u64, change: impl FnOnce(&mut [u8; 512])) {
        let mut bytes = [0; 512];
        self.read_sector(lba, &mut bytes).unwrap();
        change(&mut bytes);
        self.overlay.insert(lba, bytes);
    }

    fn inode(&mut self, index: usize, change: impl FnOnce(&mut [u8])) {
        self.change(ROOT + 24 + index as u64 / 4, |sector| {
            let offset = index % 4 * 128;
            let record = &mut sector[offset..offset + 128];
            change(record);
            let crc = crc(&record[..124]);
            record[124..].copy_from_slice(&crc.to_le_bytes());
        });
    }

    fn partition(&mut self, index: usize, start: u64, end: u64, used: bool) {
        self.change(2 + index as u64 / 4, |sector| {
            let offset = index % 4 * 128;
            let entry = &mut sector[offset..offset + 128];
            entry.fill(0);
            if used { entry[0] = 1; }
            entry[32..40].copy_from_slice(&start.to_le_bytes());
            entry[40..48].copy_from_slice(&end.to_le_bytes());
        });
        let mut table = [0u8; 32 * 512];
        for (i, chunk) in table.chunks_exact_mut(512).enumerate() {
            let mut sector = [0; 512];
            self.read_sector(2 + i as u64, &mut sector).unwrap();
            chunk.copy_from_slice(&sector);
        }
        self.change(1, |header| {
            header[88..92].copy_from_slice(&crc(&table).to_le_bytes());
            header[16..20].fill(0);
            let checksum = crc(&header[..92]);
            header[16..20].copy_from_slice(&checksum.to_le_bytes());
        });
    }
}

impl SectorRead for Disk {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if lba >= self.sectors {
            return Err("Out of bounds");
        }
        if self.fail_at == Some(lba) {
            return Err("Injected disk failure");
        }
        if let Some(bytes) = self.overlay.get(&lba) {
            *output = *bytes;
            return Ok(());
        }
        self.file
            .seek(SeekFrom::Start(lba * 512))
            .map_err(|_| "Seek failed")?;
        self.file.read_exact(output).map_err(|_| "Read failed")
    }
    fn write_data_sector(&mut self, start: u64, end: u64, lba: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if lba < start + 88 || lba >= end || lba >= self.sectors { return Err("Data write outside partition"); }
        if self.fail_data { return Err("Injected data write failure"); }
        if self.fail_at == Some(lba) { return Err("Injected disk failure"); }
        self.overlay.insert(lba, *data);
        Ok(())
    }
    fn flush_data(&mut self) -> Result<(), &'static str> { Ok(()) }
}

fn crc(bytes: &[u8]) -> u32 {
    let mut state = !0u32;
    for &byte in bytes {
        state ^= byte as u32;
        for _ in 0..8 {
            state = (state >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(state & 1));
        }
    }
    !state
}

impl write_journal::Disk for Disk {
    fn sectors(&self) -> u64 { self.sectors }
    fn read(&mut self, sector: u64, data: &mut [u8; 512]) -> Result<(), &'static str> {
        self.read_sector(sector, data)
    }
    fn write(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if sector >= self.sectors { return Err("Out of bounds"); }
        if self.fail_at == Some(sector) { return Err("Injected disk failure"); }
        self.overlay.insert(sector, *data);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), &'static str> { Ok(()) }
}

#[test]
fn mkdir_transaction_creates_a_directory_visible_after_remount() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let changes = filesystem::mkdir_test::prepare(&fs, &mut disk, 0, b"/home/usera/projects", USER).unwrap();
    let end = ROOT + 262144;
    let mut journal = write_journal::Journal::new(&disk, ROOT, end, end - 5).unwrap();
    journal.recover(&mut disk).unwrap();
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let remounted = Filesystem::mount(&mut disk).unwrap();
    let directory = remounted.lookup(&mut disk, 0, b"/home/usera/projects", USER).unwrap();
    assert!(remounted.node(&mut disk, directory).unwrap().directory);
    assert_eq!(remounted.lookup(&mut disk, 0, b"/home/usera/projects", OTHER).err(), Some("Path unavailable"));
    let mut listing = Vec::new();
    let home = remounted.lookup(&mut disk, 0, b"/home/usera", USER).unwrap();
    remounted.list(&mut disk, home, USER, |b| listing.extend_from_slice(b)).unwrap();
    assert!(listing.windows(b"projects/\n".len()).any(|part| part == b"projects/\n"));
}

#[test]
fn mkfile_creates_private_empty_file_and_refuses_invalid_requests() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    for path in [b"/system/new".as_slice(), b"/new", b"/home/usera/welcome.txt", b"/home/usera/new/", b"/home/usera/bad\x01name"] {
        assert!(filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, path, USER).is_err());
    }
    assert!(disk.overlay.is_empty());
    let changes = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, b"/home/usera/note", USER).unwrap();
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    journal.commit(&mut disk, &updates).unwrap();
    let remounted = Filesystem::mount(&mut disk).unwrap();
    let inode = remounted.lookup(&mut disk, 0, b"/home/usera/note", USER).unwrap();
    assert!(!remounted.node(&mut disk, inode).unwrap().directory);
    assert_eq!(remounted.read_file(&mut disk, inode, USER, &mut []).unwrap(), 0);
    assert_eq!(remounted.lookup(&mut disk, 0, b"/home/usera/note", OTHER).err(), Some("Path unavailable"));
    assert!(filesystem::mkdir_test::prepare_file(&remounted, &mut disk, 0, b"/home/usera/note", USER).is_err());
}

#[test]
fn filesystem_paths_with_spaces_support_persistent_binary_files() {
    let mut disk = Disk::open();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let directory = b"/home/usera/project files";
    let changes = filesystem::mkdir_test::prepare(&fs, &mut disk, 0, directory, USER).unwrap();
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let path = b"/home/usera/project files/a file.bin";
    let changes = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, path, USER).unwrap();
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert!(filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, path, USER).is_err());
    assert_eq!(fs.lookup(&mut disk, 0, path, OTHER), Err("Path unavailable"));
    let content = [0, 1, b' ', 0xff, b'\n'];
    let transaction = filesystem::write_file::prepare(&fs, &mut disk, 0, path, &content, USER).unwrap();
    let updates: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, path, USER).unwrap();
    let mut output = [0; 5];
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut output).unwrap(), content.len());
    assert_eq!(output, content);
    let transaction = filesystem::delete::prepare(&fs, &mut disk, 0, path, USER, false).unwrap();
    let updates: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(fs.lookup(&mut disk, 0, path, USER), Err("Path unavailable"));
}

#[test]
fn journaled_move_supports_newer_parent_and_preserves_contents() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let changes = filesystem::mkdir_test::prepare(&fs, &mut disk, 0, b"/home/usera/new folder", USER).unwrap();
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let source = b"/home/usera/welcome.txt";
    let target = b"/home/usera/new folder/moved.txt";
    assert!(filesystem::move_entry::prepare(&fs, &mut disk, 0, b"/system", b"/home/usera/system", USER).is_err());
    assert!(filesystem::move_entry::prepare(&fs, &mut disk, 0, b"/README.txt", b"/home/usera/readme", USER).is_err());
    assert!(filesystem::move_entry::prepare(&fs, &mut disk, 0, source, b"/home/usera/programs", USER).is_err());
    assert_eq!(filesystem::move_entry::prepare(&fs, &mut disk, 0, b"/home/usera/new folder", b"/home/usera/new folder/cycle", USER).err(), Some("Cannot move a directory into itself"));
    let change = filesystem::move_entry::prepare(&fs, &mut disk, 0, source, target, USER).unwrap();
    let changes = [write_journal::Change { sector: change.sector, data: change.data }];
    disk.fail_at = Some(change.sector);
    assert_eq!(journal.commit(&mut disk, &changes), Err("Injected disk failure"));
    disk.fail_at = None;
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(fs.lookup(&mut disk, 0, source, USER), Err("Path unavailable"));
    let inode = fs.lookup(&mut disk, 0, target, USER).unwrap();
    assert_eq!(fs.lookup(&mut disk, 0, target, OTHER), Err("Path unavailable"));
    let mut output = [0; 128];
    let count = fs.read_file(&mut disk, inode, USER, &mut output).unwrap();
    assert_eq!(&output[..count], b"Welcome, User A. This is your private home directory.\n");
    let change = filesystem::move_entry::prepare(&fs, &mut disk, 0, target, source, USER).unwrap();
    journal.commit(&mut disk, &[write_journal::Change { sector: change.sector, data: change.data }]).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(fs.lookup(&mut disk, 0, source, USER).unwrap(), inode);
    let change = filesystem::move_entry::prepare(&fs, &mut disk, 0, source, target, USER).unwrap();
    journal.commit(&mut disk, &[write_journal::Change { sector: change.sector, data: change.data }]).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let change = filesystem::move_entry::prepare(&fs, &mut disk, 0, b"/home/usera/new folder", b"/home/usera/programs/folder", USER).unwrap();
    journal.commit(&mut disk, &[write_journal::Change { sector: change.sector, data: change.data }]).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(fs.lookup(&mut disk, 0, b"/home/usera/programs/folder/moved.txt", USER).unwrap(), inode);
    assert_eq!(fs.lookup(&mut disk, 0, b"/home/usera/new folder", USER), Err("Path unavailable"));
}

#[test]
fn recycle_bin_persists_restores_without_overwrite_and_purges() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let path = b"/home/usera/welcome.txt";
    let inode = fs.lookup(&mut disk, 0, path, USER).unwrap();
    assert!(filesystem::recycle_bin::recycle(&fs, &mut disk, 0, b"/system", USER, true).is_err());
    assert!(filesystem::recycle_bin::recycle(&fs, &mut disk, 0, b"/README.txt", USER, false).is_err());
    let change = filesystem::recycle_bin::recycle(&fs, &mut disk, 0, path, USER, false).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    disk.fail_at = Some(change.sector);
    assert_eq!(journal.commit(&mut disk, &[write_journal::Change { sector: change.sector, data: change.data }]), Err("Injected disk failure"));
    disk.fail_at = None;
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(fs.lookup(&mut disk, 0, path, USER), Err("Path unavailable"));
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut [0; 128]), Err("Path unavailable"));
    assert!(filesystem::recycle_bin::restore(&fs, &mut disk, inode, OTHER).is_err());
    assert!(filesystem::recycle_bin::purge(&fs, &mut disk, inode, OTHER).is_err());
    let mut listing = Vec::new();
    filesystem::recycle_bin::list(&fs, &mut disk, USER, |part| listing.extend_from_slice(part)).unwrap();
    assert!(listing.ends_with(b"welcome.txt\n"));
    let mut other_listing = Vec::new();
    filesystem::recycle_bin::list(&fs, &mut disk, OTHER, |part| other_listing.extend_from_slice(part)).unwrap();
    assert!(other_listing.is_empty());
    let create = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, path, USER).unwrap();
    let updates: Vec<_> = create.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(filesystem::recycle_bin::restore(&fs, &mut disk, inode, USER).err(), Some("Original destination already exists"));
    let deletion = filesystem::delete::prepare(&fs, &mut disk, 0, path, USER, false).unwrap();
    let changes: Vec<_> = deletion.changes[..deletion.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let restore = filesystem::recycle_bin::restore(&fs, &mut disk, inode, USER).unwrap();
    journal.commit(&mut disk, &[write_journal::Change { sector: restore.sector, data: restore.data }]).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut bytes = [0; 128];
    let count = fs.read_file(&mut disk, inode, USER, &mut bytes).unwrap();
    assert_eq!(&bytes[..count], b"Welcome, User A. This is your private home directory.\n");
    let change = filesystem::recycle_bin::recycle(&fs, &mut disk, 0, path, USER, false).unwrap();
    journal.commit(&mut disk, &[write_journal::Change { sector: change.sector, data: change.data }]).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let purge = filesystem::recycle_bin::purge(&fs, &mut disk, inode, USER).unwrap();
    let changes: Vec<_> = purge.changes[..purge.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert!(filesystem::recycle_bin::restore(&fs, &mut disk, inode, USER).is_err());
    assert!(filesystem::recycle_bin::parse_id(b"12x").is_err());
    assert!(filesystem::recycle_bin::parse_id(b"4294967296").is_err());
}

#[test]
fn recycled_directory_remains_recoverable_and_pins_parent() {
    let mut disk = Disk::open();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let parent = b"/home/usera/recycle-parent";
    let child = b"/home/usera/recycle-parent/child";
    let changes = filesystem::mkdir_test::prepare(&fs, &mut disk, 0, parent, USER).unwrap();
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let changes = filesystem::mkdir_test::prepare(&fs, &mut disk, 0, child, USER).unwrap();
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &updates).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, child, USER).unwrap();
    assert_eq!(filesystem::recycle_bin::recycle(&fs, &mut disk, 0, parent, USER, true).err(), Some("Directory is not empty"));
    let change = filesystem::recycle_bin::recycle(&fs, &mut disk, 0, child, USER, true).unwrap();
    journal.commit(&mut disk, &[write_journal::Change { sector: change.sector, data: change.data }]).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(fs.lookup(&mut disk, 0, child, USER), Err("Path unavailable"));
    assert_eq!(filesystem::delete::prepare(&fs, &mut disk, 0, parent, USER, true).err(), Some("Directory is not empty"));
    let restore = filesystem::recycle_bin::restore(&fs, &mut disk, inode, USER).unwrap();
    journal.commit(&mut disk, &[write_journal::Change { sector: restore.sector, data: restore.data }]).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let restored = fs.lookup(&mut disk, 0, child, USER).unwrap();
    assert!(fs.node(&mut disk, restored).unwrap().directory);
}

#[test]
fn multi_inode_parent_cycles_are_rejected_after_mount_and_on_remount() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    disk.inode(4, |node| node[16..20].copy_from_slice(&5u32.to_le_bytes()));
    assert_eq!(fs.lookup(&mut disk, 4, b".", USER), Err("Directory parent cycle"));
    assert_eq!(Filesystem::mount(&mut disk).err(), Some("Directory parent cycle"));
}

#[test]
fn file_write_allocates_replaces_checks_permissions_and_recovers() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let create = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, b"/home/usera/note", USER).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let changes: Vec<_> = create.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    for (path, content) in [(b"/README.txt".as_slice(), b"denied".as_slice()), (b"/home/usera".as_slice(), b"denied".as_slice()), (b"/README.txt".as_slice(), b"".as_slice())] {
        assert!(filesystem::write_file::prepare(&fs, &mut disk, 0, path, content, USER).is_err());
    }
    disk.fail_data = true;
    assert_eq!(filesystem::write_file::prepare(&fs, &mut disk, 0, b"/home/usera/note", b"hello world", USER).err(), Some("Injected data write failure"));
    disk.fail_data = false;
    let transaction = filesystem::write_file::prepare(&fs, &mut disk, 0, b"/home/usera/note", b"hello world", USER).unwrap();
    assert_eq!(transaction.count, 2);
    let failed = transaction.changes[1].sector;
    let changes: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    disk.fail_at = Some(failed);
    assert_eq!(journal.commit(&mut disk, &changes), Err("Injected disk failure"));
    disk.fail_at = None;
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/home/usera/note", USER).unwrap();
    let mut output = [0; 1024];
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut output).unwrap(), 11);
    assert_eq!(&output[..11], b"hello world");
    let transaction = filesystem::write_file::prepare(&fs, &mut disk, 0, b"/home/usera/note", b"changed", USER).unwrap();
    assert_eq!(transaction.count, 2);
    let failed = transaction.changes[1].sector;
    let changes: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    disk.fail_at = Some(failed);
    assert_eq!(journal.commit(&mut disk, &changes), Err("Injected disk failure"));
    disk.fail_at = None;
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/home/usera/note", USER).unwrap();
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut output).unwrap(), 7);
    assert_eq!(&output[..7], b"changed");
    assert!(filesystem::write_file::prepare(&fs, &mut disk, 0, b"/home/usera/note", &[0; 6145], USER).is_err());
    let transaction = filesystem::write_file::prepare(&fs, &mut disk, 0, b"/home/usera/note", &[b'x'; 6144], USER).unwrap();
    let changes: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut output = [0; 6144];
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut output).unwrap(), 6144);
    assert_eq!(output, [b'x'; 6144]);
}

#[test]
fn repeated_replacements_reclaim_old_extent_and_recover() {
    let mut disk = Disk::open();
    let path = b"/home/usera/replaced";
    let fs = Filesystem::mount(&mut disk).unwrap();
    let create = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, path, USER).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let changes: Vec<_> = create.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let mut previous = None;
    for value in 1..=16u8 {
        let fs = Filesystem::mount(&mut disk).unwrap();
        let inode = fs.lookup(&mut disk, 0, path, USER).unwrap();
        let transaction = filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[value; 6144], USER).unwrap();
        if let Some(old) = previous {
            let mut bitmap = [0; 512];
            disk.read_sector(ROOT + 16 + old / 4096, &mut bitmap).unwrap();
            assert_ne!(bitmap[((old % 4096) / 8) as usize] & (1u8 << (old % 8)), 0, "staging must retain old allocation");
        }
        let changes: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
        if value == 8 {
            disk.fail_at = Some(changes[0].sector);
            assert_eq!(journal.commit(&mut disk, &changes), Err("Injected disk failure"));
            disk.fail_at = None;
            journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
            journal.recover(&mut disk).unwrap();
        } else {
            journal.commit(&mut disk, &changes).unwrap();
        }
        let fs = Filesystem::mount(&mut disk).unwrap();
        let mut inode_sector = [0; 512];
        disk.read_sector(ROOT + 24 + inode as u64 / 4, &mut inode_sector).unwrap();
        let offset = inode as usize % 4 * 128 + 24;
        let first = u64::from_le_bytes(inode_sector[offset..offset + 8].try_into().unwrap());
        let mut contents = [0; 6144];
        assert_eq!(fs.read_file(&mut disk, inode, USER, &mut contents).unwrap(), contents.len());
        assert_eq!(contents, [value; 6144]);
        if let Some(old) = previous {
            assert_ne!(old, first);
            let mut bitmap = [0; 512];
            disk.read_sector(ROOT + 16 + old / 4096, &mut bitmap).unwrap();
            assert_eq!(bitmap[((old % 4096) / 8) as usize] & (1u8 << (old % 8)), 0);
        }
        previous = Some(first);
    }
}

#[test]
fn replacement_handles_bitmap_boundaries_without_overwriting_old_data() {
    let mut disk = Disk::open();
    let path = b"/home/usera/boundary-replace";
    let fs = Filesystem::mount(&mut disk).unwrap();
    let create = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, path, USER).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let changes: Vec<_> = create.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    disk.change(ROOT + 16, |bitmap| {
        for block in 11..4095 { bitmap[block / 8] |= 1 << (block % 8); }
    });
    let write = filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[b'a'; 6144], USER).unwrap();
    let changes: Vec<_> = write.changes[..write.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, path, USER).unwrap();
    disk.change(ROOT + 16, |bitmap| bitmap[511] &= !0x80);
    let before = disk.overlay.clone();
    assert_eq!(filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[b'b'; 6144], USER).err(), Some("Referenced block is not allocated"));
    assert_eq!(disk.overlay, before);
    disk.change(ROOT + 16, |bitmap| bitmap[511] |= 0x80);
    disk.change(ROOT + 17, |bitmap| bitmap.fill(0xff));
    disk.change(ROOT + 18, |bitmap| {
        bitmap.fill(0xff);
        bitmap[511] &= !0x80;
    });
    let before = disk.overlay.clone();
    assert_eq!(filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[b'b'; 6144], USER).err(), Some("Too many allocation bitmap sectors"));
    assert_eq!(disk.overlay, before);
    let mut original = [0; 6144];
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut original).unwrap(), original.len());
    assert_eq!(original, [b'a'; 6144]);
    disk.change(ROOT + 17, |bitmap| bitmap[511] &= !0x80);
    disk.change(ROOT + 18, |bitmap| bitmap[0] &= !0x01);
    let write = filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[b'b'; 6144], USER).unwrap();
    assert_eq!(write.count, 4);
    let changes: Vec<_> = write.changes[..write.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut contents = [0; 6144];
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut contents).unwrap(), contents.len());
    assert_eq!(contents, [b'b'; 6144]);
}

#[test]
fn truncate_recovers_and_reclaims_both_bitmap_sectors() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let path = b"/home/usera/truncate";
    let create = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, path, USER).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let changes: Vec<_> = create.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    disk.change(ROOT + 16, |bitmap| {
        for block in 11..4095 { bitmap[block / 8] |= 1 << (block % 8); }
    });
    let write = filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[b'x'; 6144], USER).unwrap();
    let changes: Vec<_> = write.changes[..write.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[], OTHER).err(), Some("Path unavailable"));
    let truncate = filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[], USER).unwrap();
    assert_eq!(truncate.count, 3);
    assert_eq!(truncate.changes[1].sector, ROOT + 16);
    assert_eq!(truncate.changes[2].sector, ROOT + 17);
    assert_eq!(truncate.changes[1].data[511] & 0x80, 0);
    assert_eq!(truncate.changes[2].data[0] & 0x01, 0);
    let changes: Vec<_> = truncate.changes[..truncate.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    disk.fail_at = Some(changes[0].sector);
    assert_eq!(journal.commit(&mut disk, &changes), Err("Injected disk failure"));
    disk.fail_at = None;
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, path, USER).unwrap();
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut []).unwrap(), 0);
    let empty = filesystem::write_file::prepare(&fs, &mut disk, 0, path, &[], USER).unwrap();
    assert_eq!(empty.count, 1);
    let changes: Vec<_> = empty.changes[..empty.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let write = filesystem::write_file::prepare(&fs, &mut disk, 0, path, b"new", USER).unwrap();
    assert_ne!(write.changes[1].data[511] & 0x80, 0);
    let changes: Vec<_> = write.changes[..write.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut output = [0; 3];
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut output).unwrap(), 3);
    assert_eq!(&output, b"new");
}

#[test]
fn multi_block_allocation_updates_both_bitmap_sectors_at_boundary() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let create = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, b"/home/usera/boundary", USER).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let changes: Vec<_> = create.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    disk.change(ROOT + 16, |bitmap| {
        for block in 11..4095 {
            bitmap[(block / 8) as usize] |= 1 << (block % 8);
        }
    });
    let transaction = filesystem::write_file::prepare(&fs, &mut disk, 0, b"/home/usera/boundary", &[b'z'; 6144], USER).unwrap();
    assert_eq!(transaction.count, 3);
    assert_eq!(transaction.changes[1].sector, ROOT + 16);
    assert_eq!(transaction.changes[2].sector, ROOT + 17);
    assert_ne!(transaction.changes[1].data[511] & 0x80, 0);
    assert_ne!(transaction.changes[2].data[0] & 0x01, 0);
    let changes: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let deletion = filesystem::delete::prepare(&fs, &mut disk, 0, b"/home/usera/boundary", USER, false).unwrap();
    assert_eq!(deletion.count, 4);
    assert_eq!(deletion.changes[2].sector, ROOT + 16);
    assert_eq!(deletion.changes[3].sector, ROOT + 17);
    assert_eq!(deletion.changes[2].data[511] & 0x80, 0);
    assert_eq!(deletion.changes[3].data[0] & 0x01, 0);
    let changes: Vec<_> = deletion.changes[..deletion.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();
    let remounted = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(remounted.lookup(&mut disk, 0, b"/home/usera/boundary", USER), Err("Path unavailable"));
}

#[test]
fn mkdir_replays_committed_transaction_after_metadata_write_failure() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let changes = filesystem::mkdir_test::prepare(&fs, &mut disk, 0, b"/home/usera/projects", USER).unwrap();
    let failed_sector = changes[1].sector;
    let updates: Vec<_> = changes.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    let end = ROOT + 262144;
    let mut journal = write_journal::Journal::new(&disk, ROOT, end, end - 5).unwrap();
    journal.recover(&mut disk).unwrap();
    disk.fail_at = Some(failed_sector);
    assert_eq!(journal.commit(&mut disk, &updates), Err("Injected disk failure"));
    disk.fail_at = None;
    let mut reopened = write_journal::Journal::new(&disk, ROOT, end, end - 5).unwrap();
    reopened.recover(&mut disk).unwrap();
    let remounted = Filesystem::mount(&mut disk).unwrap();
    assert!(remounted.lookup(&mut disk, 0, b"/home/usera/projects", USER).is_ok());
}

#[test]
fn mkdir_rejects_denied_duplicate_and_invalid_requests_without_writes() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    for path in [b"/system/new".as_slice(), b"/new", b"/home/usera/programs", b"/home/usera/..", b"/", b"/home/usera/bad\x01name"] {
        assert!(filesystem::mkdir_test::prepare(&fs, &mut disk, 0, path, USER).is_err());
    }
    assert!(disk.overlay.is_empty());
}

#[test]
fn deletion_prepares_tombstone_and_reclaims_file_blocks() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let create = filesystem::mkdir_test::prepare_file(&fs, &mut disk, 0, b"/home/usera/delete-me", USER).unwrap();
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let changes: Vec<_> = create.into_iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &changes).unwrap();

    let fs = Filesystem::mount(&mut disk).unwrap();
    let write = filesystem::write_file::prepare(&fs, &mut disk, 0, b"/home/usera/delete-me", &[b'q'; 6144], USER).unwrap();
    let write_changes: Vec<_> = write.changes[..write.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    journal.commit(&mut disk, &write_changes).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/home/usera/delete-me", USER).unwrap();
    let mut inode_sector = [0; 512];
    disk.read_sector(ROOT + 24 + inode as u64 / 4, &mut inode_sector).unwrap();
    let offset = inode as usize % 4 * 128;
    let first = u64::from_le_bytes(inode_sector[offset + 24..offset + 32].try_into().unwrap());
    let transaction = filesystem::delete::prepare(&fs, &mut disk, 0, b"/home/usera/delete-me", USER, false).unwrap();
    let changes: Vec<_> = transaction.changes[..transaction.count].iter().map(|c| write_journal::Change { sector: c.sector, data: c.data }).collect();
    disk.fail_at = Some(changes[1].sector);
    assert_eq!(journal.commit(&mut disk, &changes), Err("Injected disk failure"));
    disk.fail_at = None;
    let mut journal = write_journal::Journal::new(&disk, ROOT, ROOT + 262144, ROOT + 2).unwrap();
    journal.recover(&mut disk).unwrap();
    let remounted = Filesystem::mount(&mut disk).unwrap();
    assert_eq!(remounted.lookup(&mut disk, 0, b"/home/usera/delete-me", USER), Err("Path unavailable"));
    let mut bitmap = [0; 512];
    for block in first..first + 2 {
        disk.read_sector(ROOT + 16 + block / 4096, &mut bitmap).unwrap();
        assert_eq!(bitmap[((block % 4096) / 8) as usize] & (1 << (block % 8)), 0);
    }
    disk.fail_at = Some(ROOT + 8);
    assert_eq!(Filesystem::mount(&mut disk).err(), Some("Injected disk failure"));
}

#[test]
fn deletion_checks_parent_permissions_sticky_bit_and_current_directory() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let home = fs.lookup(&mut disk, 0, b"/home/usera", USER).unwrap();
    let welcome = fs.lookup(&mut disk, 0, b"/home/usera/welcome.txt", USER).unwrap();
    assert_eq!(filesystem::delete::prepare(&fs, &mut disk, home, b".", USER, true).err(), Some("Cannot remove . or .."));
    assert_eq!(filesystem::delete::prepare(&fs, &mut disk, home, b"/home/usera", USER, true).err(), Some("Cannot remove current directory"));
    assert_eq!(filesystem::delete::prepare(&fs, &mut disk, 0, b"/home/usera", USER, true).err(), Some("Path unavailable"));
    disk.inode(home as usize, |record| record[12..16].copy_from_slice(&0o500u32.to_le_bytes()));
    assert_eq!(filesystem::delete::prepare(&fs, &mut disk, 0, b"/home/usera/welcome.txt", USER, false).err(), Some("Path unavailable"));
    disk.inode(home as usize, |record| record[12..16].copy_from_slice(&0o1777u32.to_le_bytes()));
    disk.inode(welcome as usize, |record| {
        record[4..8].copy_from_slice(&1001u32.to_le_bytes());
        record[12..16].copy_from_slice(&0o644u32.to_le_bytes());
    });
    disk.inode(home as usize, |record| record[4..8].copy_from_slice(&1002u32.to_le_bytes()));
    assert_eq!(filesystem::delete::prepare(&fs, &mut disk, 0, b"/home/usera/welcome.txt", USER, false).err(), Some("Path unavailable"));
}

#[test]
fn gpt_inspection_returns_partition_details_without_writes() {
    let mut disk = Disk::open();
    use filesystem::gpt::{inspect, Selector};
    let first = inspect(&mut disk, Selector::Index(0)).unwrap().first.unwrap();
    let root = inspect(&mut disk, Selector::Index(1)).unwrap().first.unwrap();
    assert_eq!((first.index, first.first_lba, first.last_lba), (0, 2048, ROOT - 1));
    assert_eq!((root.index, root.first_lba, root.last_lba), (1, ROOT, ROOT + 262143));
    let name = String::from_utf16(&root.name).unwrap();
    assert_eq!(name.trim_end_matches('\0'), "RustyPi5 root");
    assert_ne!(first.unique_guid, root.unique_guid);
    let selected = inspect(&mut disk, Selector::Type(root.type_guid)).unwrap();
    assert_eq!(selected.count, 1);
    assert_eq!(selected.first, Some(root));
    let unused = inspect(&mut disk, Selector::Index(127)).unwrap();
    assert_eq!(unused.count, 0);
    assert_eq!(unused.first, None);
    assert_eq!(inspect(&mut disk, Selector::Index(128)).err(), Some("Invalid GPT entry index"));
    assert!(disk.overlay.is_empty());
}

#[test]
fn gpt_inspection_propagates_io_and_checksum_errors() {
    use filesystem::gpt::{inspect, Selector};
    let mut disk = Disk::open();
    disk.fail_at = Some(33);
    assert_eq!(inspect(&mut disk, Selector::Index(0)).err(), Some("Injected disk failure"));
    disk.fail_at = None;
    disk.change(33, |bytes| bytes[16] ^= 1);
    assert_eq!(inspect(&mut disk, Selector::Index(0)).err(), Some("GPT partition checksum mismatch"));
}

#[test]
fn gpt_inspection_handles_a_full_table_and_counts_duplicate_types() {
    use filesystem::gpt::{inspect, Selector};
    let mut disk = Disk::open();
    for index in 0..128 {
        disk.partition(index, 2048 + index as u64, 2048 + index as u64, true);
    }
    let matches = inspect(&mut disk, Selector::Type([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])).unwrap();
    assert_eq!(matches.count, 128);
    assert_eq!(matches.first.unwrap().index, 0);
    let last = inspect(&mut disk, Selector::Index(127)).unwrap();
    assert_eq!(last.count, 1);
    assert_eq!(last.first.unwrap().first_lba, 2175);
}

#[test]
fn gpt_rejects_usable_range_including_backup_header() {
    let mut disk = Disk::open();
    let backup = disk.sectors - 1;
    disk.change(1, |header| {
        header[48..56].copy_from_slice(&backup.to_le_bytes());
        header[16..20].fill(0);
        let checksum = crc(&header[..92]);
        header[16..20].copy_from_slice(&checksum.to_le_bytes());
    });
    assert_eq!(filesystem::gpt::inspect(&mut disk, filesystem::gpt::Selector::Index(0)).err(), Some("Invalid GPT bounds"));
}

#[test]
fn mount_rejects_missing_duplicate_and_unaligned_roots() {
    let mut missing = Disk::open();
    missing.partition(1, 0, 0, false);
    assert_eq!(Filesystem::mount(&mut missing).err(), Some("RustyPi5 root partition not found"));

    let mut duplicate = Disk::open();
    duplicate.change(2, |sector| {
        sector.copy_within(128..256, 256);
        sector[288..296].copy_from_slice(&(ROOT + 262144).to_le_bytes());
        sector[296..304].copy_from_slice(&(ROOT + 262151).to_le_bytes());
    });
    duplicate.partition(3, 0, 0, false);
    assert_eq!(Filesystem::mount(&mut duplicate).err(), Some("Multiple RustyPi5 root partitions"));

    let mut unaligned = Disk::open();
    unaligned.change(2, |sector| sector[160..168].copy_from_slice(&(ROOT + 1).to_le_bytes()));
    unaligned.partition(3, 0, 0, false);
    assert_eq!(Filesystem::mount(&mut unaligned).err(), Some("Invalid root partition bounds"));
}

#[test]
fn gpt_rejects_overlapping_or_out_of_bounds_partitions() {
    for (index, start, end, error) in [
        (0, ROOT - 8, ROOT, "Overlapping GPT partitions"),
        (2, ROOT, ROOT + 1, "Overlapping GPT partitions"),
        (2, ROOT - 1, ROOT, "Overlapping GPT partitions"),
        (2, ROOT + 262143, ROOT + 262144, "Overlapping GPT partitions"),
        (2, 0, 100, "Invalid GPT partition bounds"),
        (2, 100, 99, "Invalid GPT partition bounds"),
        (2, u64::MAX - 1, u64::MAX, "Invalid GPT partition bounds"),
    ] {
        let mut disk = Disk::open();
        disk.partition(index, start, end, true);
        assert_eq!(Filesystem::mount(&mut disk).err(), Some(error), "entry {index}");
    }
}

#[test]
fn gpt_accepts_adjacent_partitions_and_ignores_unused_entries() {
    let mut disk = Disk::open();
    disk.partition(2, ROOT + 262144, ROOT + 262144, true);
    disk.partition(3, 0, u64::MAX, false);
    assert!(Filesystem::mount(&mut disk).is_ok());
}

#[test]
fn browsing_uses_real_metadata_and_contents() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut output = Vec::new();
    fs.list(&mut disk, 0, USER, |b| output.extend_from_slice(b))
        .unwrap();
    assert_eq!(output, b"etc/\nhome/\ntmp/\nREADME.txt\n");
    let home = fs.lookup(&mut disk, 0, b"/home/usera", USER).unwrap();
    output.clear();
    fs.pwd(&mut disk, home, USER, |b| output.extend_from_slice(b))
        .unwrap();
    assert_eq!(output, b"/home/usera\n");
    let welcome = fs
        .lookup(&mut disk, home, b"./programs/../welcome.txt", USER)
        .unwrap();
    output.clear();
    fs.cat(&mut disk, welcome, USER, |b| output.extend_from_slice(b))
        .unwrap();
    assert_eq!(
        output,
        b"Welcome, User A. This is your private home directory.\n"
    );
    assert_eq!(fs.lookup(&mut disk, home, b"../../..", USER).unwrap(), 0);
}

#[test]
fn hidden_paths_cannot_be_guessed_or_traversed() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    for path in [
        b"/system".as_slice(),
        b"/system/private.txt",
        b"/programs",
        b"/system/../etc",
        b"/missing",
    ] {
        assert_eq!(
            fs.lookup(&mut disk, 0, path, USER).err(),
            Some("Path unavailable")
        );
    }
    assert_eq!(
        fs.lookup(&mut disk, 0, b"/home/usera/welcome.txt", OTHER)
            .err(),
        Some("Path unavailable")
    );
    let home = fs.lookup(&mut disk, 0, b"/home", OTHER).unwrap();
    let mut output = Vec::new();
    fs.list(&mut disk, home, OTHER, |b| output.extend_from_slice(b))
        .unwrap();
    assert!(output.is_empty());
    assert!(fs.lookup(&mut disk, 0, b"/etc/os-release/", USER).is_err());
    assert!(fs.lookup(&mut disk, 0, &[b'a'; 128], USER).is_err());
    assert!(fs.lookup(&mut disk, 0, b"/etc/\0bad", USER).is_err());
}

#[test]
fn direct_inode_operations_cannot_bypass_inaccessible_ancestors() {
    let mut disk = Disk::open();
    disk.inode(5, |node| node[12..16].copy_from_slice(&0o755u32.to_le_bytes()));
    disk.inode(10, |node| node[12..16].copy_from_slice(&0o644u32.to_le_bytes()));
    let fs = Filesystem::mount(&mut disk).unwrap();
    let home = fs.lookup(&mut disk, 0, b"/home/usera", USER).unwrap();
    let directory = fs.lookup(&mut disk, home, b"programs", USER).unwrap();
    let file = fs.lookup(&mut disk, home, b"welcome.txt", USER).unwrap();
    let mut bytes = [0u8; 128];
    assert!(fs.read_file(&mut disk, file, USER, &mut bytes).is_ok());
    bytes.fill(0);
    assert_eq!(fs.read_file(&mut disk, file, OTHER, &mut bytes), Err("Path unavailable"));
    assert_eq!(bytes, [0u8; 128]);
    let mut emitted = Vec::new();
    assert_eq!(fs.cat(&mut disk, file, OTHER, |b| emitted.extend_from_slice(b)), Err("Path unavailable"));
    assert_eq!(fs.list(&mut disk, directory, OTHER, |b| emitted.extend_from_slice(b)), Err("Path unavailable"));
    assert_eq!(fs.pwd(&mut disk, directory, OTHER, |b| emitted.extend_from_slice(b)), Err("Path unavailable"));
    assert!(emitted.is_empty());
    for path in [b"".as_slice(), b".", b"..", b"../welcome.txt"] {
        assert_eq!(fs.lookup(&mut disk, directory, path, OTHER).err(), Some("Path unavailable"));
    }
    assert!(fs.lookup(&mut disk, directory, b"/etc/os-release", OTHER).is_ok());
}

#[test]
fn inode_operations_recheck_parent_permissions_and_report_io_failure() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let file = fs.lookup(&mut disk, 0, b"/home/usera/welcome.txt", USER).unwrap();
    let mut bytes = [0u8; 128];
    assert!(fs.read_file(&mut disk, file, USER, &mut bytes).is_ok());
    disk.inode(4, |node| node[12..16].copy_from_slice(&0u32.to_le_bytes()));
    bytes.fill(0);
    assert_eq!(fs.read_file(&mut disk, file, USER, &mut bytes), Err("Path unavailable"));
    assert_eq!(bytes, [0u8; 128]);
    disk.fail_at = Some(ROOT + 24 + 4 / 4);
    assert_eq!(fs.read_file(&mut disk, file, USER, &mut bytes), Err("Injected disk failure"));
}

#[test]
fn inaccessible_root_denies_direct_inode_operations() {
    let mut disk = Disk::open();
    disk.inode(0, |node| node[12..16].copy_from_slice(&0o700u32.to_le_bytes()));
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut output = Vec::new();
    assert_eq!(fs.pwd(&mut disk, 0, USER, |b| output.extend_from_slice(b)), Err("Path unavailable"));
    assert_eq!(fs.list(&mut disk, 2, USER, |b| output.extend_from_slice(b)), Err("Path unavailable"));
    assert_eq!(fs.cat(&mut disk, 8, USER, |b| output.extend_from_slice(b)), Err("Path unavailable"));
    assert!(output.is_empty());
}

#[test]
fn path_limits_are_exact_and_long_relative_cwd_is_reported() {
    for second_length in [62, 63] {
        let mut disk = Disk::open();
        disk.inode(3, |node| {
            node[20..24].copy_from_slice(&63u32.to_le_bytes());
            node[40..103].fill(b'a');
        });
        disk.inode(4, |node| {
            node[20..24].copy_from_slice(&(second_length as u32).to_le_bytes());
            node[40..40 + second_length].fill(b'b');
        });
        let fs = Filesystem::mount(&mut disk).unwrap();
        let home = fs.lookup(&mut disk, 0, &[b'a'; 63], USER).unwrap();
        let cwd = fs
            .lookup(&mut disk, home, &vec![b'b'; second_length], USER)
            .unwrap();
        let mut expected = vec![b'/'];
        expected.extend_from_slice(&[b'a'; 63]);
        expected.push(b'/');
        expected.extend_from_slice(&vec![b'b'; second_length]);
        let mut output = Vec::new();
        let result = fs.pwd(&mut disk, cwd, USER, |b| output.extend_from_slice(b));
        if second_length == 62 {
            assert_eq!(expected.len(), 127);
            assert_eq!(fs.lookup(&mut disk, 0, &expected, USER).unwrap(), cwd);
            result.unwrap();
            expected.push(b'\n');
            assert_eq!(output, expected);
        } else {
            assert_eq!(expected.len(), 128);
            assert_eq!(
                fs.lookup(&mut disk, 0, &expected, USER).err(),
                Some("Invalid path (maximum 127 ASCII bytes)")
            );
            assert_eq!(result.err(), Some("Path exceeds 127 bytes"));
            assert!(output.is_empty());
        }
    }
}

#[test]
fn cat_streams_multiple_sectors_and_stops_at_exact_file_size() {
    let mut disk = Disk::open();
    disk.inode(8, |node| {
        node[32..40].copy_from_slice(&1025u64.to_le_bytes())
    });
    for (offset, value) in [(0, b'a'), (1, b'b'), (2, b'c')] {
        disk.change(ROOT + 11 * 8 + offset, |sector| sector.fill(value));
    }
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/README.txt", USER).unwrap();
    let mut output = Vec::new();
    fs.cat(&mut disk, inode, USER, |b| output.extend_from_slice(b))
        .unwrap();
    let mut expected = vec![b'a'; 512];
    expected.extend_from_slice(&[b'b'; 512]);
    expected.push(b'c');
    assert_eq!(output, expected);
}

#[test]
fn raw_file_read_enforces_capacity_permissions_and_disk_errors() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/home/usera/welcome.txt", USER).unwrap();
    let mut output = [0u8; 128];
    let length = fs.read_file(&mut disk, inode, USER, &mut output).unwrap();
    assert_eq!(&output[..length], b"Welcome, User A. This is your private home directory.\n");
    assert_eq!(fs.read_file(&mut disk, inode, OTHER, &mut output), Err("Path unavailable"));
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut output[..length - 1]), Err("File exceeds buffer capacity"));
    let root = fs.lookup(&mut disk, 0, b"/", USER).unwrap();
    assert_eq!(fs.read_file(&mut disk, root, USER, &mut output), Err("Path unavailable"));
    disk.fail_at = Some(ROOT + 24 + inode as u64 / 4);
    assert_eq!(fs.read_file(&mut disk, inode, USER, &mut output), Err("Injected disk failure"));
}

#[test]
fn offset_reads_obey_sector_boundaries_and_end_of_file() {
    let mut disk = Disk::open();
    disk.inode(8, |node| node[32..40].copy_from_slice(&1025u64.to_le_bytes()));
    for (offset, value) in [(0, b'a'), (1, b'b'), (2, b'c')] {
        disk.change(ROOT + 11 * 8 + offset, |sector| sector.fill(value));
    }
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/README.txt", USER).unwrap();
    let mut bytes = [b'x'; 8];
    assert_eq!(fs.read_file_at(&mut disk, inode, USER, 510, &mut bytes), Ok(8));
    assert_eq!(&bytes, b"aabbbbbb");
    bytes.fill(b'x');
    assert_eq!(fs.read_file_at(&mut disk, inode, USER, 1022, &mut bytes), Ok(3));
    assert_eq!(&bytes, b"bbcxxxxx");
    for offset in [1025, 1026, u64::MAX] {
        assert_eq!(fs.read_file_at(&mut disk, inode, USER, offset, &mut bytes), Ok(0));
    }
    assert_eq!(fs.read_file_at(&mut disk, inode, USER, 0, &mut []), Ok(0));
}

#[test]
fn offset_reads_check_permissions_and_report_partial_io_failure() {
    let mut disk = Disk::open();
    disk.inode(8, |node| node[32..40].copy_from_slice(&1025u64.to_le_bytes()));
    for (offset, value) in [(0, b'a'), (1, b'b'), (2, b'c')] {
        disk.change(ROOT + 11 * 8 + offset, |sector| sector.fill(value));
    }
    let fs = Filesystem::mount(&mut disk).unwrap();
    let private = fs.lookup(&mut disk, 0, b"/home/usera/welcome.txt", USER).unwrap();
    let mut bytes = [b'x'; 8];
    assert_eq!(fs.read_file_at(&mut disk, private, OTHER, u64::MAX, &mut bytes), Err("Path unavailable"));
    assert_eq!(fs.read_file_at(&mut disk, 0, USER, 0, &mut bytes), Err("Path unavailable"));
    assert_eq!(bytes, [b'x'; 8]);
    let inode = fs.lookup(&mut disk, 0, b"/README.txt", USER).unwrap();
    disk.fail_at = Some(ROOT + 11 * 8 + 1);
    assert_eq!(fs.read_file_at(&mut disk, inode, USER, 510, &mut bytes), Err("Injected disk failure"));
    assert_eq!(&bytes, b"aaxxxxxx");
}

#[test]
fn changed_inode_extents_are_rejected_after_mount() {
    for (first, size, error) in [
        (10, 1, "Out-of-range file extent"),
        (32768, 1, "Out-of-range file extent"),
        (u64::MAX, 1, "File extent overflow"),
        (11, u64::MAX, "File size overflow"),
        (11, 0, "Invalid empty inode extent"),
    ] {
        let mut disk = Disk::open();
        let fs = Filesystem::mount(&mut disk).unwrap();
        let inode = fs.lookup(&mut disk, 0, b"/README.txt", USER).unwrap();
        disk.inode(inode as usize, |node| {
            node[24..32].copy_from_slice(&first.to_le_bytes());
            node[32..40].copy_from_slice(&size.to_le_bytes());
        });
        let mut bytes = [0u8; 128];
        assert_eq!(fs.read_file(&mut disk, inode, USER, &mut bytes), Err(error));
        assert_eq!(fs.read_file_at(&mut disk, inode, USER, u64::MAX, &mut bytes), Err(error));
        let mut emitted = Vec::new();
        assert_eq!(fs.cat(&mut disk, inode, USER, |b| emitted.extend_from_slice(b)), Err(error));
        assert!(emitted.is_empty());
    }
}

#[test]
fn changed_parent_cannot_create_a_cycle_after_mount() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let home = fs.lookup(&mut disk, 0, b"/home/usera", USER).unwrap();
    disk.inode(home as usize, |node| node[16..20].copy_from_slice(&home.to_le_bytes()));
    let mut output = Vec::new();
    assert_eq!(fs.pwd(&mut disk, home, USER, |b| output.extend_from_slice(b)), Err("Invalid inode parent or root"));
    assert!(output.is_empty());
    assert_eq!(fs.lookup(&mut disk, home, b"..", USER).err(), Some("Invalid inode parent or root"));
}

#[test]
fn owner_and_group_bits_do_not_fall_back_to_world_bits() {
    let mut disk = Disk::open();
    disk.inode(4, |node| {
        node[12..16].copy_from_slice(&0o007u32.to_le_bytes())
    });
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert!(fs.lookup(&mut disk, 0, b"/home/usera", USER).is_err());
    assert!(fs
        .lookup(
            &mut disk,
            0,
            b"/home/usera",
            Identity {
                uid: 1001,
                gid: 1000
            }
        )
        .is_err());
    assert!(fs.lookup(&mut disk, 0, b"/home/usera", OTHER).is_ok());
}

#[test]
fn corrupt_headers_bitmaps_and_inode_checksums_are_rejected() {
    for lba in [1, 2, ROOT, ROOT + 8, ROOT + 16, ROOT + 24] {
        let mut disk = Disk::open();
        disk.change(lba, |sector| sector[0] ^= 1);
        assert!(
            Filesystem::mount(&mut disk).is_err(),
            "sector {} accepted",
            lba
        );
    }
}

#[test]
fn checksummed_but_invalid_extents_names_and_parents_are_rejected() {
    let changes: [(usize, usize, u64); 6] = [
        (8, 24, 32768),
        (8, 32, u64::MAX),
        (4, 16, 4),
        (4, 20, 64),
        (8, 24, 10),
        (9, 24, 11),
    ];
    for (inode, offset, value) in changes {
        let mut disk = Disk::open();
        disk.inode(inode, |node| {
            let length = if offset == 24 || offset == 32 { 8 } else { 4 };
            node[offset..offset + length].copy_from_slice(&value.to_le_bytes()[..length]);
        });
        assert!(
            Filesystem::mount(&mut disk).is_err(),
            "inode {} offset {} accepted",
            inode,
            offset
        );
    }
}

#[test]
fn duplicate_names_and_unknown_inode_types_are_rejected() {
    let mut disk = Disk::open();
    disk.inode(2, |node| {
        node[20..24].copy_from_slice(&8u32.to_le_bytes());
        node[40..48].copy_from_slice(b"programs");
    });
    assert!(Filesystem::mount(&mut disk).is_err());
    let mut disk = Disk::open();
    disk.inode(8, |node| node[..4].copy_from_slice(&5u32.to_le_bytes()));
    assert!(Filesystem::mount(&mut disk).is_err());
}

#[test]
fn unsupported_superblock_version_and_oversized_count_are_rejected() {
    for (offset, value) in [(8, 2u32), (24, 257u32)] {
        let mut disk = Disk::open();
        disk.change(ROOT, |sector| {
            sector[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            let checksum = crc(&sector[..40]);
            sector[40..44].copy_from_slice(&checksum.to_le_bytes());
        });
        assert!(Filesystem::mount(&mut disk).is_err());
    }
}

#[test]
fn disk_failures_are_reported_not_treated_as_empty_files() {
    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/README.txt", USER).unwrap();
    disk.fail_at = Some(ROOT + 11 * 8);
    assert_eq!(
        fs.cat(&mut disk, inode, USER, |_| {}).err(),
        Some("Injected disk failure")
    );
    disk.fail_at = Some(1);
    assert_eq!(
        Filesystem::mount(&mut disk).err(),
        Some("Injected disk failure")
    );
}

#[cfg(feature = "pi5_nvme_model_probe")]
#[test]
fn filesystem_model_source_inspects_and_computes_from_disk() {
    use filesystem::model_source::FileModelSource;
    use model_compute::{matvec_tensor, read_token_embedding, ModelSource};
    use model_format::{inspect, inspect_tensors, Source, Tensor};

    let mut model = b"GGUF".to_vec();
    model.extend(3u32.to_le_bytes());
    model.extend(1u64.to_le_bytes());
    model.extend(0u64.to_le_bytes());
    model.extend(6u64.to_le_bytes());
    model.extend(b"weight");
    model.extend(2u32.to_le_bytes());
    model.extend(32u64.to_le_bytes());
    model.extend(2u64.to_le_bytes());
    model.extend(2u32.to_le_bytes());
    model.extend(0u64.to_le_bytes());
    let padded = (model.len() + 31) / 32 * 32;
    model.resize(padded, 0);
    for value in [0x99, 0x77] {
        model.extend(0x3c00u16.to_le_bytes());
        model.extend([value; 16]);
    }
    let mut disk = Disk::open();
    disk.inode(8, |node| node[32..40].copy_from_slice(&(model.len() as u64).to_le_bytes()));
    disk.change(ROOT + 11 * 8, |sector| {
        sector.fill(0);
        sector[..model.len()].copy_from_slice(&model);
    });
    let fs = Filesystem::mount(&mut disk).unwrap();
    let mut source = FileModelSource::open(&fs, &mut disk, 0, b"/README.txt", USER).unwrap();
    assert_eq!(source.len(), model.len() as u64);
    let metadata = inspect(&mut source).unwrap();
    let mut found = None;
    let data_offset = inspect_tensors(&mut source, &metadata, |t| {
        found = Some((t.dimensions.to_vec(), t.kind, t.offset));
    }).unwrap();
    let (dimensions, kind, offset) = found.unwrap();
    let tensor = Tensor { name: "weight", dimensions: &dimensions, kind, offset };
    let mut result = [0.0; 2];
    let mut scratch = [0u8; 18];
    matvec_tensor(&mut source, data_offset, &tensor, &[1.0; 32], &mut result, &mut scratch).unwrap();
    assert_eq!(result, [32.0, -32.0]);
    let mut embedding = [0.0; 32];
    read_token_embedding(&mut source, data_offset, &tensor, 1, &mut embedding, &mut scratch).unwrap();
    assert_eq!(embedding, [-1.0; 32]);
    assert_eq!(source.read_exact(&mut [0u8; 37]), Err("Model read past end of file"));
    let mut first = [0u8; 2];
    source.read_exact(&mut first).unwrap();
    assert_eq!(first, 0x3c00u16.to_le_bytes());
    assert_eq!(source.read_exact_at(u64::MAX, &mut [0]), Err("Model read offset overflow"));
}

#[cfg(feature = "pi5_nvme_model_probe")]
#[test]
fn filesystem_model_source_rejects_unauthorized_paths_and_reports_io() {
    use filesystem::model_source::FileModelSource;
    use model_format::Source;

    let mut disk = Disk::open();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert!(matches!(FileModelSource::open(&fs, &mut disk, 0, b"/home/usera/welcome.txt", OTHER), Err("Path unavailable")));
    assert!(matches!(FileModelSource::open(&fs, &mut disk, 0, b"/", USER), Err("Path unavailable")));
    disk.fail_at = Some(ROOT + 11 * 8);
    let mut source = FileModelSource::open(&fs, &mut disk, 0, b"/README.txt", USER).unwrap();
    assert_eq!(source.read_exact(&mut [0; 4]), Err("Injected disk failure"));
}
