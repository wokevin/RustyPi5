// SPDX-License-Identifier: MIT OR Apache-2.0

//! Exercise filesystem directory transactions on a disposable disk fixture,
//! including reopen/replay behavior and preservation of the boot partition.

#[path = "../../kernel/src/filesystem.rs"]
mod filesystem;
#[path = "../../tools/write_journal.rs"]
mod write_journal;

use filesystem::{Filesystem, Identity, SectorRead};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use write_journal::{Change, Journal};

const ROOT: u64 = 133120;
const END: u64 = ROOT + 262144;
const USER: Identity = Identity { uid: 1000, gid: 1000 };

struct TempImage(PathBuf);

impl Drop for TempImage {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0) {
            eprintln!("Could not remove disposable image: {}", error);
        }
    }
}

struct DisposableDisk {
    file: File,
    path: TempImage,
    sectors: u64,
    fail_at: Option<u64>,
}

impl DisposableDisk {
    fn new() -> Self {
        let source = std::env::var_os("RUSTYPI5_TEST_IMAGE").expect("Set RUSTYPI5_TEST_IMAGE to a disposable fixture");
        let path = std::env::temp_dir().join(format!("rustypi5-mkdir-{}-{}.img", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut file = OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        let mut input = File::open(source).unwrap();
        std::io::copy(&mut input, &mut file).unwrap();
        file.sync_all().unwrap();
        let sectors = file.metadata().unwrap().len() / 512;
        Self { file, path: TempImage(path), sectors, fail_at: None }
    }

    fn reopen(&mut self) {
        self.file.sync_all().unwrap();
        self.file = OpenOptions::new().read(true).write(true).open(&self.path.0).unwrap();
        self.fail_at = None;
    }
}

impl SectorRead for DisposableDisk {
    fn sectors(&self) -> u64 { self.sectors }
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if sector >= self.sectors { return Err("Out of bounds"); }
        self.file.seek(SeekFrom::Start(sector * 512)).map_err(|_| "Seek failed")?;
        self.file.read_exact(output).map_err(|_| "Read failed")
    }
}

impl write_journal::Disk for DisposableDisk {
    fn sectors(&self) -> u64 { self.sectors }
    fn read(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        self.read_sector(sector, output)
    }
    fn write(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if sector < ROOT || sector >= END || sector >= self.sectors { return Err("Out of bounds"); }
        if self.fail_at == Some(sector) { return Err("Injected write failure"); }
        self.file.seek(SeekFrom::Start(sector * 512)).map_err(|_| "Seek failed")?;
        self.file.write_all(data).map_err(|_| "Write failed")
    }
    fn flush(&mut self) -> Result<(), &'static str> { self.file.sync_all().map_err(|_| "Flush failed") }
}

fn boot_snapshot(disk: &mut DisposableDisk) -> Vec<u8> {
    let mut bytes = vec![0; ROOT as usize * 512];
    disk.file.seek(SeekFrom::Start(0)).unwrap();
    disk.file.read_exact(&mut bytes).unwrap();
    bytes
}

fn transaction(disk: &mut DisposableDisk) -> Vec<Change> {
    let fs = Filesystem::mount(disk).unwrap();
    filesystem::mkdir_test::prepare(&fs, disk, 0, b"/home/usera/projects", USER).unwrap()
        .into_iter().map(|c| Change { sector: c.sector, data: c.data }).collect()
}

#[test]
fn directory_survives_reopen_without_changing_boot_partition() {
    let mut disk = DisposableDisk::new();
    let boot = boot_snapshot(&mut disk);
    let changes = transaction(&mut disk);
    let mut journal = Journal::new(&disk, ROOT, END, END - 5).unwrap();
    journal.recover(&mut disk).unwrap();
    journal.commit(&mut disk, &changes).unwrap();
    disk.reopen();
    let mut journal = Journal::new(&disk, ROOT, END, END - 5).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    let inode = fs.lookup(&mut disk, 0, b"/home/usera/projects", USER).unwrap();
    assert!(fs.node(&mut disk, inode).unwrap().directory);
    assert_eq!(boot_snapshot(&mut disk), boot);
}

#[test]
fn committed_directory_recovers_after_metadata_write_failure_and_reopen() {
    let mut disk = DisposableDisk::new();
    let boot = boot_snapshot(&mut disk);
    let changes = transaction(&mut disk);
    let mut journal = Journal::new(&disk, ROOT, END, END - 5).unwrap();
    journal.recover(&mut disk).unwrap();
    disk.fail_at = Some(changes[1].sector);
    assert_eq!(journal.commit(&mut disk, &changes), Err("Injected write failure"));
    disk.reopen();
    let mut journal = Journal::new(&disk, ROOT, END, END - 5).unwrap();
    journal.recover(&mut disk).unwrap();
    let fs = Filesystem::mount(&mut disk).unwrap();
    assert!(fs.lookup(&mut disk, 0, b"/home/usera/projects", USER).is_ok());
    assert_eq!(boot_snapshot(&mut disk), boot);
}
