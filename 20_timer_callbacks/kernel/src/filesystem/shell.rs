// SPDX-License-Identifier: MIT OR Apache-2.0

//! Filesystem operations for the single demo shell; identity is kernel-owned, not syscall input.

use super::{ata::Ata, Filesystem, Identity};
use crate::{
    bsp,
    console::interface::Write,
    synchronization::{interface::Mutex, SpinLock},
};

pub const SYS_LS: u64 = 3;
pub const SYS_PWD: u64 = 4;
pub const SYS_CD: u64 = 5;
pub const SYS_CAT: u64 = 6;
pub const SYS_MKDIR: u64 = 11;
pub const SYS_MKFILE: u64 = 12;
pub const SYS_WRITEFILE: u64 = 13;
pub const SYS_APPEND: u64 = 14;
pub const SYS_RM: u64 = 15;
pub const SYS_RMDIR: u64 = 16;
const USER: Identity = Identity {
    uid: 1000,
    gid: 1000,
};

/// Serialized demo session; a failed metadata commit invalidates it until reboot.
struct Session {
    disk: Ata,
    fs: Filesystem,
    cwd: u32,
    valid: bool,
}

static SESSION: SpinLock<Option<Session>> = SpinLock::new(None);

/// Mount the QEMU disk and initialize the demo identity's working directory.
pub fn init() -> Result<(), &'static str> {
    let mut disk = Ata::open()?;
    let fs = Filesystem::mount(&mut disk)?;
    let cwd = fs.lookup(&mut disk, 0, b"/home/usera", USER)?;
    SESSION.lock(|session| *session = Some(Session { disk, fs, cwd, valid: true }));
    Ok(())
}

fn emit(bytes: &[u8]) {
    for &byte in bytes {
        if byte == b'\n' {
            bsp::console::UART.write_char('\r');
        }
        // Files cannot inject terminal control sequences into the shell.
        bsp::console::UART.write_char(match byte {
            b'\n' | b'\t' | b' '..=b'~' => byte as char,
            _ => '.',
        });
    }
}

/// Read an authorized whole file for the demo session, returning its byte count.
///
/// Discard `output` on error; disk failures may leave a partial prefix.
pub fn read_file(path: &[u8], output: &mut [u8]) -> Result<usize, &'static str> {
    SESSION.lock(|session| {
        let session = session.as_mut().ok_or("Filesystem not mounted")?;
        if !session.valid { return Err("Filesystem requires reboot and recovery"); }
        let Session { disk, fs, cwd, .. } = session;
        let inode = fs.lookup(disk, *cwd, path, USER)?;
        fs.read_file(disk, inode, USER, output)
    })
}

/// Execute a demo filesystem syscall using the kernel-owned session identity.
///
/// Emits output or an error to the console and returns zero or `usize::MAX`.
/// Write and append operations take `path` as `name`, a space, and content.
pub fn execute(operation: u64, path: &[u8]) -> usize {
    let result = SESSION.lock(|session| {
        let session = session.as_mut().ok_or("Filesystem not mounted")?;
        if !session.valid { return Err("Filesystem requires reboot and recovery"); }
        let Session { disk, fs, cwd, valid } = session;
        match operation {
            SYS_PWD => {
                if !path.is_empty() {
                    return Err("pwd takes no path");
                }
                fs.pwd(disk, *cwd, USER, emit)
            }
            SYS_LS => {
                let inode = fs.lookup(disk, *cwd, path, USER)?;
                if fs.node(disk, inode)?.directory {
                    fs.list(disk, inode, USER, emit)
                } else {
                    emit(fs.node(disk, inode)?.name());
                    emit(b"\n");
                    Ok(())
                }
            }
            SYS_CD => {
                let path = if path.is_empty() {
                    &b"/home/usera"[..]
                } else {
                    path
                };
                let inode = fs.lookup(disk, *cwd, path, USER)?;
                if !fs.node(disk, inode)?.directory {
                    return Err("Not a directory");
                }
                *cwd = inode;
                Ok(())
            }
            SYS_CAT => {
                if path.is_empty() {
                    return Err("Usage: cat <path>");
                }
                let inode = fs.lookup(disk, *cwd, path, USER)?;
                fs.cat(disk, inode, USER, emit)
            }
            SYS_MKDIR | SYS_MKFILE => {
                if path.is_empty() {
                    return Err(if operation == SYS_MKDIR { "Usage: mkdir <path>" } else { "Usage: mkfile <path>" });
                }
                disk.check_writable(fs.start)?;
                let changes = if operation == SYS_MKDIR {
                    super::mkdir_test::prepare(fs, disk, *cwd, path, USER)?
                } else {
                    super::mkdir_test::prepare_file(fs, disk, *cwd, path, USER)?
                };
                if let Err(error) = disk.commit(fs.start, fs.start + fs.blocks * 8, &changes) {
                    *valid = false;
                    return Err(error);
                }
                fs.count += 1;
                Ok(())
            }
            SYS_RM | SYS_RMDIR => {
                if path.is_empty() {
                    return Err(if operation == SYS_RM { "Usage: rm <path>" } else { "Usage: rmdir <path>" });
                }
                disk.check_writable(fs.start)?;
                let transaction = super::delete::prepare(fs, disk, *cwd, path, USER, operation == SYS_RMDIR)?;
                if let Err(error) = disk.commit(fs.start, fs.start + fs.blocks * 8, &transaction.changes[..transaction.count]) {
                    *valid = false;
                    return Err(error);
                }
                Ok(())
            }
            SYS_WRITEFILE | SYS_APPEND => {
                let separator = path.iter().position(|byte| *byte == b' ').ok_or("Usage: writefile|append <path> <text>")?;
                let name = &path[..separator];
                let text = &path[separator + 1..];
                if name.is_empty() || text.is_empty() { return Err("Usage: writefile|append <path> <text>"); }
                disk.check_writable(fs.start)?;
                let mut appended = [0; super::write_file::MAX_FILE_SIZE];
                let content = if operation == SYS_APPEND {
                    let inode = fs.lookup(disk, *cwd, name, USER)?;
                    let size = fs.read_file(disk, inode, USER, &mut appended)?;
                    let end = size.checked_add(text.len()).ok_or("File content too large")?;
                    if end > appended.len() { return Err("File content exceeds 6 KiB limit"); }
                    appended[size..end].copy_from_slice(text);
                    &appended[..end]
                } else { text };
                let transaction = super::write_file::prepare(fs, disk, *cwd, name, content, USER)?;
                if let Err(error) = disk.commit(fs.start, fs.start + fs.blocks * 8, &transaction.changes[..transaction.count]) {
                    *valid = false;
                    return Err(error);
                }
                Ok(())
            }
            _ => Err("Unknown filesystem operation"),
        }
    });
    match result {
        Ok(()) => 0,
        Err(message) => {
            emit(b"filesystem: ");
            emit(message.as_bytes());
            emit(b"\n");
            usize::MAX
        }
    }
}
