// SPDX-License-Identifier: MIT OR Apache-2.0

//! Primary-master legacy IDE PIO, matching the QEMU PC launcher.

use super::{journal_marker, write_journal, SectorRead};
use core::arch::asm;

/// Polling LBA28 interface to the primary-master disk, used by the QEMU demo.
pub struct Ata {
    sectors: u64,
    flush_supported: bool,
}

/// Write an x86 I/O port.
///
/// # Safety
///
/// The caller must have I/O privileges and ensure the port and value are valid
/// for the current hardware state and do not race another device operation.
unsafe fn out(port: u16, value: u8) {
    asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
}

/// Read an x86 I/O port, which may have device-specific side effects.
///
/// # Safety
///
/// The caller must have I/O privileges and ensure the port is valid for the
/// current hardware state and does not race another device operation.
unsafe fn input(port: u16) -> u8 {
    let value;
    asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    value
}

fn delay() {
    for _ in 0..4 {
        unsafe {
            input(0x3f6);
        }
    }
}

fn wait(data: bool) -> Result<(), &'static str> {
    for _ in 0..1_000_000 {
        let status = unsafe { input(0x1f7) };
        if status == 0 || status == 0xff {
            return Err("IDE primary-master disk is absent");
        }
        if status & 0x80 == 0 {
            if status & 0x21 != 0 {
                return Err("IDE command failed");
            }
            if !data || status & 8 != 0 {
                return Ok(());
            }
        }
        core::hint::spin_loop();
    }
    Err("IDE command timed out")
}

fn words(output: &mut [u8; 512]) {
    for pair in output.chunks_exact_mut(2) {
        let word: u16;
        unsafe {
            asm!("in ax, dx", in("dx") 0x1f0u16, out("ax") word, options(nomem, nostack, preserves_flags));
        }
        pair.copy_from_slice(&word.to_le_bytes());
    }
    delay();
}

impl Ata {
    /// Identify the primary-master ATA disk and record LBA28 and flush support.
    ///
    /// Uses privileged port I/O; callers must serialize access to the controller.
    pub fn open() -> Result<Self, &'static str> {
        unsafe {
            out(0x3f6, 2); // Polling only: disable IDE interrupts.
            out(0x1f6, 0xa0);
        }
        delay();
        wait(false)?;
        unsafe {
            out(0x1f2, 0);
            out(0x1f3, 0);
            out(0x1f4, 0);
            out(0x1f5, 0);
            out(0x1f7, 0xec);
        }
        delay();
        wait(true)?;
        if unsafe { input(0x1f4) } != 0 || unsafe { input(0x1f5) } != 0 {
            return Err("IDE primary master is not an ATA disk");
        }
        let mut identify = [0; 512];
        words(&mut identify);
        if identify[99] & 2 == 0 {
            return Err("ATA disk does not support LBA");
        }
        let sectors =
            u32::from_le_bytes([identify[120], identify[121], identify[122], identify[123]]) as u64;
        if sectors == 0 || sectors > 0x1000_0000 {
            return Err("Unsupported ATA LBA28 capacity");
        }
        let command_sets = u16::from_le_bytes([identify[166], identify[167]]);
        let flush_supported = command_sets & 0xc000 == 0x4000 && command_sets & 0x1000 != 0;
        Ok(Self {
            sectors,
            flush_supported,
        })
    }
}

impl SectorRead for Ata {
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if lba >= self.sectors {
            return Err("IDE read outside disk");
        }
        wait(false)?;
        unsafe {
            out(0x1f6, 0xe0 | ((lba >> 24) as u8 & 15));
        }
        delay();
        wait(false)?;
        unsafe {
            out(0x1f2, 1);
            out(0x1f3, lba as u8);
            out(0x1f4, (lba >> 8) as u8);
            out(0x1f5, (lba >> 16) as u8);
            out(0x1f7, 0x20);
        }
        delay();
        wait(true)?;
        words(output);
        wait(false)
    }

    fn write_data_sector(
        &mut self,
        start: u64,
        end: u64,
        lba: u64,
        data: &[u8; 512],
    ) -> Result<(), &'static str> {
        if start.checked_add(88).map_or(true, |first| lba < first) || lba >= end {
            return Err("IDE write outside filesystem data region");
        }
        self.write_sector(lba, data)
    }

    fn flush_data(&mut self) -> Result<(), &'static str> {
        self.flush()
    }

    fn prepare_mount(&mut self, start: u64, end: u64) -> Result<(), &'static str> {
        let mut marker = [0; 512];
        self.read_sector(start + 1, &mut marker)?;
        if marker == journal_marker() {
            let mut disk = JournalDisk { disk: self, start };
            let mut journal = write_journal::Journal::new(&disk, start, end, start + 2)?;
            journal.recover(&mut disk)?;
        } else if marker != [0; 512] {
            return Err("Invalid filesystem journal marker");
        }
        Ok(())
    }
}

impl Ata {
    fn write_sector(&mut self, lba: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if lba >= self.sectors {
            return Err("IDE write outside disk");
        }
        wait(false)?;
        unsafe {
            out(0x1f6, 0xe0 | ((lba >> 24) as u8 & 15));
        }
        delay();
        wait(false)?;
        unsafe {
            out(0x1f2, 1);
            out(0x1f3, lba as u8);
            out(0x1f4, (lba >> 8) as u8);
            out(0x1f5, (lba >> 16) as u8);
            out(0x1f7, 0x30);
        }
        delay();
        wait(true)?;
        for pair in data.chunks_exact(2) {
            let word = u16::from_le_bytes([pair[0], pair[1]]);
            unsafe {
                asm!("out dx, ax", in("dx") 0x1f0u16, in("ax") word, options(nomem, nostack, preserves_flags));
            }
        }
        delay();
        wait(false)
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        if !self.flush_supported {
            return Err("ATA disk does not support cache flush");
        }
        wait(false)?;
        unsafe {
            out(0x1f7, 0xe7);
        }
        delay();
        wait(false)
    }

    /// Require the journal marker and device cache-flush support before writes.
    pub(super) fn check_writable(&mut self, start: u64) -> Result<(), &'static str> {
        let mut marker = [0; 512];
        self.read_sector(start + 1, &mut marker)?;
        if marker != journal_marker() {
            return Err("Filesystem is read-only: journal not enabled");
        }
        if !self.flush_supported {
            return Err("ATA disk does not support cache flush");
        }
        Ok(())
    }

    /// Recover the journal and commit up to four filesystem sector replacements.
    ///
    /// An error can leave a committed record to be replayed on the next mount.
    pub(super) fn commit(
        &mut self,
        start: u64,
        end: u64,
        changes: &[super::mkdir_test::Change],
    ) -> Result<(), &'static str> {
        if changes.is_empty() || changes.len() > 4 {
            return Err("Invalid transaction size");
        }
        self.check_writable(start)?;
        let mut disk = JournalDisk { disk: self, start };
        let mut journal = write_journal::Journal::new(&disk, start, end, start + 2)?;
        journal.recover(&mut disk)?;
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
        journal.commit(&mut disk, &entries[..changes.len()])
    }
}

struct JournalDisk<'a> {
    disk: &'a mut Ata,
    start: u64,
}

impl write_journal::Disk for JournalDisk<'_> {
    fn sectors(&self) -> u64 {
        self.disk.sectors
    }
    fn read(&mut self, sector: u64, data: &mut [u8; 512]) -> Result<(), &'static str> {
        self.disk.read_sector(sector, data)
    }
    fn write(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        let relative = sector
            .checked_sub(self.start)
            .ok_or("Write outside filesystem metadata")?;
        if relative != 0
            && relative != 8
            && !(2..=6).contains(&relative)
            && !(16..24).contains(&relative)
            && !(24..88).contains(&relative)
            && relative < 88
        {
            return Err("Write outside filesystem data or metadata");
        }
        self.disk.write_sector(sector, data)
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        self.disk.flush()
    }
}
