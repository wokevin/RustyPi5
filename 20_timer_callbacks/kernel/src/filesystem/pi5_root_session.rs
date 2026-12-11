// SPDX-License-Identifier: MIT OR Apache-2.0

//! Exclusively borrowed, journaled filesystem session for the Pi serial console.
//!
//! The device must remain unchanged outside this session. Durability requires
//! atomic sector writes and a device that honors flush ordering.

use super::{
    delete, journal_marker, mkdir_test, move_entry, recycle_bin, write_file, write_journal,
    Filesystem, Identity, SectorRead,
};

/// Exclusive 512-byte-sector device access for the lifetime of a root session.
pub trait RootDevice {
    fn sectors(&self) -> u64;
    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str>;
    fn write_sector(&mut self, lba: u64, data: &[u8; 512]) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
}

#[cfg(feature = "pi5_nvme_root")]
impl RootDevice for crate::bsp::driver::NvmeDeviceSession<'_> {
    fn sectors(&self) -> u64 {
        self.sectors()
    }
    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        self.read_sector(lba, output)
    }
    fn write_sector(&mut self, lba: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        self.write_sector(lba, data)
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        self.flush()
    }
}

struct Disk<'a, D: RootDevice> {
    device: &'a mut D,
    failed: bool,
}

impl<D: RootDevice> Disk<'_, D> {
    fn read(&mut self, lba: u64, data: &mut [u8; 512]) -> Result<(), &'static str> {
        if self.failed {
            return Err("Filesystem device requires reboot and recovery");
        }
        let result = self.device.read_sector(lba, data);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn write(&mut self, lba: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if self.failed {
            return Err("Filesystem device requires reboot and recovery");
        }
        let result = self.device.write_sector(lba, data);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        if self.failed {
            return Err("Filesystem device requires reboot and recovery");
        }
        let result = self.device.flush();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn journal(
        &mut self,
        start: u64,
        end: u64,
        changes: Option<&[mkdir_test::Change]>,
    ) -> Result<(), &'static str> {
        let mut marker = [0; 512];
        self.read(start + 1, &mut marker)?;
        if marker != journal_marker() {
            return Err("Filesystem journal is not enabled");
        }
        let mut disk = JournalDisk {
            disk: self,
            start,
            end,
        };
        let mut journal = write_journal::Journal::new(&disk, start, end, start + 2)?;
        if let Err(error) = journal.recover(&mut disk) {
            disk.disk.failed = true;
            return Err(error);
        }
        if let Some(changes) = changes {
            if changes.is_empty() || changes.len() > 4 {
                return Err("Invalid transaction size");
            }
            let mut entries = [
                write_journal::Change {
                    sector: 0,
                    data: [0; 512],
                },
                write_journal::Change {
                    sector: 0,
                    data: [0; 512],
                },
                write_journal::Change {
                    sector: 0,
                    data: [0; 512],
                },
                write_journal::Change {
                    sector: 0,
                    data: [0; 512],
                },
            ];
            for (entry, change) in entries.iter_mut().zip(changes) {
                entry.sector = change.sector;
                entry.data = change.data;
            }
            if let Err(error) = journal.commit(&mut disk, &entries[..changes.len()]) {
                disk.disk.failed = true;
                return Err(error);
            }
        }
        Ok(())
    }
}

impl<D: RootDevice> SectorRead for Disk<'_, D> {
    fn sectors(&self) -> u64 {
        self.device.sectors()
    }
    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        self.read(lba, output)
    }
    fn write_data_sector(
        &mut self,
        start: u64,
        end: u64,
        lba: u64,
        data: &[u8; 512],
    ) -> Result<(), &'static str> {
        let data_start = start.checked_add(88).ok_or("Filesystem bounds overflow")?;
        if start >= end || end > self.device.sectors() || lba < data_start || lba >= end {
            return Err("Write outside filesystem data region");
        }
        self.write(lba, data)
    }
    fn flush_data(&mut self) -> Result<(), &'static str> {
        self.flush()
    }
    fn prepare_mount(&mut self, start: u64, end: u64) -> Result<(), &'static str> {
        self.journal(start, end, None)
    }
}

struct JournalDisk<'a, 'b, D: RootDevice> {
    disk: &'a mut Disk<'b, D>,
    start: u64,
    end: u64,
}

impl<D: RootDevice> write_journal::Disk for JournalDisk<'_, '_, D> {
    fn sectors(&self) -> u64 {
        self.disk.device.sectors()
    }
    fn read(&mut self, sector: u64, data: &mut [u8; 512]) -> Result<(), &'static str> {
        self.disk.read(sector, data)
    }
    fn write(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        let relative = sector
            .checked_sub(self.start)
            .ok_or("Write outside filesystem")?;
        if sector >= self.end
            || (relative < 88
                && relative != 0
                && relative != 8
                && !(2..=6).contains(&relative)
                && !(16..24).contains(&relative)
                && !(24..88).contains(&relative))
        {
            return Err("Write outside filesystem data or metadata");
        }
        self.disk.write(sector, data)
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        self.disk.flush()
    }
}

const USER: Identity = Identity {
    uid: 1000,
    gid: 1000,
};

/// Match the exact operator confirmation for namespace 1 and the displayed serial.
pub fn confirms_root_target(serial: &[u8], namespace: u32, response: &[u8]) -> bool {
    namespace == 1
        && !serial.is_empty()
        && serial.len() <= 20
        && serial.iter().all(|byte| (b' '..=b'~').contains(byte))
        && response.len() == 6 + serial.len() + 2
        && response.starts_with(b"MOUNT ")
        && &response[6..6 + serial.len()] == serial
        && &response[6 + serial.len()..] == b" 1"
}

/// A single serialized filesystem session with the demo user's identity.
pub struct RootSession<'a, D: RootDevice> {
    disk: Disk<'a, D>,
    fs: Filesystem,
    cwd: u32,
}

impl<'a, D: RootDevice> RootSession<'a, D> {
    /// Recover and validate the installed root, then enter the demo home directory.
    /// Recovery can write to the device; authorization must precede this call.
    pub fn mount(device: &'a mut D) -> Result<Self, &'static str> {
        let mut disk = Disk {
            device,
            failed: false,
        };
        let fs = Filesystem::mount(&mut disk)?;
        let cwd = fs.lookup(&mut disk, 0, b"/home/usera", USER)?;
        Ok(Self { disk, fs, cwd })
    }

    /// Return whether a device or journal failure requires the session to stop.
    pub fn failed(&self) -> bool {
        self.disk.failed
    }

    /// Flush completed writes before the root device is released for shutdown.
    pub fn flush_for_shutdown(&mut self) -> Result<(), &'static str> {
        self.disk.flush()
    }

    /// Run one filesystem command; emitted bytes must be sanitized by the caller.
    pub fn execute(
        &mut self,
        command: &[u8],
        args: &[u8],
        mut emit: impl FnMut(&[u8]),
    ) -> Result<(), &'static str> {
        if self.disk.failed {
            return Err("Filesystem device requires reboot and recovery");
        }
        let disk = &mut self.disk;
        let fs = &mut self.fs;
        let cwd = &mut self.cwd;
        match command {
            b"pwd" => {
                if !args.is_empty() {
                    return Err("pwd takes no path");
                }
                fs.pwd(disk, *cwd, USER, &mut emit)
            }
            b"ls" => {
                let inode = fs.lookup(disk, *cwd, args, USER)?;
                if fs.node(disk, inode)?.directory {
                    fs.list(disk, inode, USER, &mut emit)
                } else {
                    emit(fs.node(disk, inode)?.name());
                    emit(b"\n");
                    Ok(())
                }
            }
            b"cd" => {
                let path = if args.is_empty() {
                    &b"/home/usera"[..]
                } else {
                    args
                };
                let inode = fs.lookup(disk, *cwd, path, USER)?;
                if !fs.node(disk, inode)?.directory {
                    return Err("Not a directory");
                }
                *cwd = inode;
                Ok(())
            }
            b"cat" => {
                if args.is_empty() {
                    return Err("Usage: cat <path>");
                }
                let inode = fs.lookup(disk, *cwd, args, USER)?;
                fs.cat(disk, inode, USER, &mut emit)
            }
            b"mkdir" | b"mkfile" => {
                if args.contains(&b' ') {
                    return Err("Shell paths cannot contain spaces");
                }
                let changes = if command == b"mkdir" {
                    mkdir_test::prepare(fs, disk, *cwd, args, USER)?
                } else {
                    mkdir_test::prepare_file(fs, disk, *cwd, args, USER)?
                };
                disk.journal(fs.start, fs.start + fs.blocks * 8, Some(&changes))?;
                fs.count += 1;
                Ok(())
            }
            b"unlink" | b"removedir" => {
                let transaction =
                    delete::prepare(fs, disk, *cwd, args, USER, command == b"removedir")?;
                disk.journal(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    Some(&transaction.changes[..transaction.count]),
                )
            }
            b"bin" => {
                if !args.is_empty() {
                    return Err("Usage: bin");
                }
                recycle_bin::list(fs, disk, USER, &mut emit)
            }
            b"rm" | b"rmdir" | b"recycle" | b"recycle-dir" | b"restore" => {
                let change = if command == b"restore" {
                    recycle_bin::restore(fs, disk, recycle_bin::parse_id(args)?, USER)?
                } else {
                    recycle_bin::recycle(
                        fs,
                        disk,
                        *cwd,
                        args,
                        USER,
                        command == b"recycle-dir" || command == b"rmdir",
                    )?
                };
                disk.journal(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    Some(core::slice::from_ref(&change)),
                )
            }
            b"purge" => {
                let transaction = recycle_bin::purge(fs, disk, recycle_bin::parse_id(args)?, USER)?;
                disk.journal(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    Some(&transaction.changes[..transaction.count]),
                )
            }
            b"mv" => {
                let separator = args
                    .iter()
                    .position(|byte| *byte == b' ')
                    .ok_or("Usage: mv <source> <destination>")?;
                let source = &args[..separator];
                let destination = &args[separator + 1..];
                if source.is_empty() || destination.is_empty() || destination.contains(&b' ') {
                    return Err("Usage: mv <source> <destination>");
                }
                let change = move_entry::prepare(fs, disk, *cwd, source, destination, USER)?;
                disk.journal(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    Some(core::slice::from_ref(&change)),
                )
            }
            b"truncate" => {
                if args.is_empty() {
                    return Err("Usage: truncate <path>");
                }
                let transaction = write_file::prepare(fs, disk, *cwd, args, &[], USER)?;
                disk.journal(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    Some(&transaction.changes[..transaction.count]),
                )
            }
            b"writefile" | b"append" => {
                let separator = args
                    .iter()
                    .position(|byte| *byte == b' ')
                    .ok_or("Usage: writefile|append <path> <text>")?;
                let name = &args[..separator];
                let text = &args[separator + 1..];
                if name.is_empty() || text.is_empty() {
                    return Err("Usage: writefile|append <path> <text>");
                }
                let mut appended = [0; write_file::MAX_FILE_SIZE];
                let content = if command == b"append" {
                    let inode = fs.lookup(disk, *cwd, name, USER)?;
                    let size = fs.read_file(disk, inode, USER, &mut appended)?;
                    let end = size
                        .checked_add(text.len())
                        .ok_or("File content too large")?;
                    if end > appended.len() {
                        return Err("File content exceeds 6 KiB limit");
                    }
                    appended[size..end].copy_from_slice(text);
                    &appended[..end]
                } else {
                    text
                };
                let transaction = write_file::prepare(fs, disk, *cwd, name, content, USER)?;
                disk.journal(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    Some(&transaction.changes[..transaction.count]),
                )
            }
            _ => Err("Unknown filesystem command"),
        }
    }
}
