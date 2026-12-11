// SPDX-License-Identifier: MIT OR Apache-2.0

//! Filesystem operations for the single demo shell; identity is kernel-owned, not syscall input.

use super::{ata::Ata, Filesystem, Identity};
use crate::{
    bsp,
    console::interface::Write,
    synchronization::{interface::Mutex, SpinLock},
};

pub use crate::user::{
    SYS_APPEND, SYS_BIN, SYS_CAT, SYS_CD, SYS_LS, SYS_MKDIR, SYS_MKFILE, SYS_MOVE, SYS_PURGE,
    SYS_PWD, SYS_RECYCLE, SYS_RECYCLE_DIR, SYS_REMOVE_DIR, SYS_RESTORE, SYS_RM, SYS_RMDIR,
    SYS_TRUNCATE, SYS_UNLINK, SYS_WRITEFILE,
};
pub(crate) const USER: Identity = Identity {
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
    SESSION.lock(|session| {
        *session = Some(Session {
            disk,
            fs,
            cwd,
            valid: true,
        })
    });
    Ok(())
}

/// Flush the mounted disk while holding the session lock before powering off.
pub(crate) fn flush_for_shutdown() -> Result<(), &'static str> {
    SESSION.lock(|session| {
        let session = session.as_mut().ok_or("Filesystem not mounted")?;
        if !session.valid {
            return Err("Filesystem requires reboot and recovery");
        }
        super::SectorRead::flush_data(&mut session.disk)
    })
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

/// List an authorized directory into a bounded newline-delimited buffer.
/// Discard the buffer on error; long listings are rejected rather than truncated.
pub fn list_directory(path: &[u8], output: &mut [u8]) -> Result<usize, &'static str> {
    SESSION.lock(|session| {
        let session = session.as_mut().ok_or("Filesystem not mounted")?;
        if !session.valid {
            return Err("Filesystem requires reboot and recovery");
        }
        let Session { disk, fs, cwd, .. } = session;
        let inode = fs.lookup(disk, *cwd, path, USER)?;
        let mut used = 0;
        let mut overflow = false;
        fs.list(disk, inode, USER, |bytes| {
            if bytes.len() <= output.len() - used {
                output[used..used + bytes.len()].copy_from_slice(bytes);
                used += bytes.len();
            } else {
                overflow = true;
            }
        })?;
        if overflow {
            return Err("Directory listing exceeds desktop capacity");
        }
        Ok(used)
    })
}

/// Read an authorized whole file for the demo session, returning its byte count.
///
/// Discard `output` on error; disk failures may leave a partial prefix.
pub fn read_file(path: &[u8], output: &mut [u8]) -> Result<usize, &'static str> {
    SESSION.lock(|session| {
        let session = session.as_mut().ok_or("Filesystem not mounted")?;
        if !session.valid {
            return Err("Filesystem requires reboot and recovery");
        }
        let Session { disk, fs, cwd, .. } = session;
        let inode = fs.lookup(disk, *cwd, path, USER)?;
        fs.read_file(disk, inode, USER, output)
    })
}

/// Save an explicitly approved user-workspace replacement only if its source is unchanged.
/// A failed commit invalidates the session until journal recovery on reboot.
pub(crate) fn approve_file_proposal(
    path: &[u8],
    original: &[u8],
    replacement: &[u8],
) -> Result<(), &'static str> {
    super::assistant_file_proposal::check_path(path)?;
    SESSION.lock(|session| {
        let session = session.as_mut().ok_or("Filesystem not mounted")?;
        if !session.valid {
            return Err("Filesystem requires reboot and recovery");
        }
        let Session {
            disk,
            fs,
            cwd,
            valid,
        } = session;
        let inode = fs.lookup(disk, *cwd, path, USER)?;
        let mut current = [0; super::write_file::MAX_FILE_SIZE];
        let length = fs.read_file(disk, inode, USER, &mut current)?;
        if &current[..length] != original {
            return Err("File changed since proposal; discard and reopen it");
        }
        disk.check_writable(fs.start)?;
        let transaction = super::write_file::prepare(fs, disk, *cwd, path, replacement, USER)?;
        if let Err(error) = disk.commit(
            fs.start,
            fs.start + fs.blocks * 8,
            &transaction.changes[..transaction.count],
        ) {
            *valid = false;
            return Err(error);
        }
        Ok(())
    })
}

/// Append a typed agent event to a UTC-dated demo activity file.
///
/// This is not a protected audit log: user code can submit events and modify the
/// file. A failure is displayed and returned; a failed commit requires recovery.
pub fn log_agent_event(event: usize) -> usize {
    let entry: &[u8] = match event {
        crate::user::AGENT_ADDED => b"request added\n",
        crate::user::AGENT_ADD_REJECTED => b"request rejected: capacity exceeded\n",
        crate::user::AGENT_REVIEWED => b"request reviewed\n",
        crate::user::AGENT_CLEARED => b"request cleared\n",
        crate::user::AGENT_ASK_UNAVAILABLE => b"question not answered: inference unavailable\n",
        _ => {
            emit(b"agent log: invalid event\n");
            return usize::MAX;
        }
    };
    let result = (|| {
        let timestamp = bsp::rtc::now()?.format_utc()?;
        let mut path = *b"/home/usera/agent-0000-00-00.log";
        path[18..28].copy_from_slice(&timestamp[..10]);
        SESSION.lock(|session| {
            let session = session.as_mut().ok_or("Filesystem not mounted")?;
            if !session.valid {
                return Err("Filesystem requires reboot and recovery");
            }
            let Session {
                disk,
                fs,
                cwd,
                valid,
            } = session;
            let path = &path[..];
            disk.check_writable(fs.start)?;
            let inode = match fs.lookup(disk, *cwd, path, USER) {
                Ok(inode) => inode,
                Err(super::UNAVAILABLE) => {
                    let changes = super::mkdir_test::prepare_file(fs, disk, *cwd, path, USER)?;
                    if let Err(error) = disk.commit(fs.start, fs.start + fs.blocks * 8, &changes) {
                        *valid = false;
                        return Err(error);
                    }
                    fs.count += 1;
                    fs.lookup(disk, *cwd, path, USER)?
                }
                Err(error) => return Err(error),
            };
            let mut contents = [0; super::write_file::MAX_FILE_SIZE];
            let size = fs.read_file(disk, inode, USER, &mut contents)?;
            let end = size
                .checked_add(timestamp.len() + 1 + entry.len())
                .ok_or("Activity log size overflow")?;
            if end > contents.len() {
                return Err("Activity log full (6 KiB)");
            }
            contents[size..size + timestamp.len()].copy_from_slice(&timestamp);
            contents[size + timestamp.len()] = b' ';
            contents[size + timestamp.len() + 1..end].copy_from_slice(entry);
            let transaction =
                super::write_file::prepare(fs, disk, *cwd, path, &contents[..end], USER)?;
            if let Err(error) = disk.commit(
                fs.start,
                fs.start + fs.blocks * 8,
                &transaction.changes[..transaction.count],
            ) {
                *valid = false;
                return Err(error);
            }
            Ok(())
        })
    })();
    match result {
        Ok(()) => 0,
        Err(error) => {
            emit(b"agent log: ");
            emit(error.as_bytes());
            emit(b"; event not confirmed recorded\n");
            usize::MAX
        }
    }
}

/// Execute a demo filesystem syscall using the kernel-owned session identity.
///
/// Emits output or an error to the console and returns zero or `usize::MAX`.
/// Write and append operations take `path` as `name`, a space, and content.
pub fn execute(operation: u64, path: &[u8]) -> usize {
    let result = SESSION.lock(|session| {
        let session = session.as_mut().ok_or("Filesystem not mounted")?;
        if !session.valid {
            return Err("Filesystem requires reboot and recovery");
        }
        let Session {
            disk,
            fs,
            cwd,
            valid,
        } = session;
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
                    return Err(if operation == SYS_MKDIR {
                        "Usage: mkdir <path>"
                    } else {
                        "Usage: mkfile <path>"
                    });
                }
                if path.contains(&b' ') {
                    return Err("Shell paths cannot contain spaces");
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
            SYS_UNLINK | SYS_REMOVE_DIR => {
                if path.is_empty() {
                    return Err("Usage: unlink|removedir <path>");
                }
                disk.check_writable(fs.start)?;
                let transaction = super::delete::prepare(
                    fs,
                    disk,
                    *cwd,
                    path,
                    USER,
                    operation == SYS_REMOVE_DIR,
                )?;
                if let Err(error) = disk.commit(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    &transaction.changes[..transaction.count],
                ) {
                    *valid = false;
                    return Err(error);
                }
                Ok(())
            }
            SYS_BIN => {
                if !path.is_empty() {
                    return Err("Usage: bin");
                }
                super::recycle_bin::list(fs, disk, USER, emit)
            }
            SYS_RM | SYS_RMDIR | SYS_RECYCLE | SYS_RECYCLE_DIR | SYS_RESTORE => {
                disk.check_writable(fs.start)?;
                let change = if operation == SYS_RESTORE {
                    super::recycle_bin::restore(
                        fs,
                        disk,
                        super::recycle_bin::parse_id(path)?,
                        USER,
                    )?
                } else {
                    super::recycle_bin::recycle(
                        fs,
                        disk,
                        *cwd,
                        path,
                        USER,
                        operation == SYS_RECYCLE_DIR || operation == SYS_RMDIR,
                    )?
                };
                if let Err(error) = disk.commit(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    core::slice::from_ref(&change),
                ) {
                    *valid = false;
                    return Err(error);
                }
                Ok(())
            }
            SYS_PURGE => {
                disk.check_writable(fs.start)?;
                let transaction =
                    super::recycle_bin::purge(fs, disk, super::recycle_bin::parse_id(path)?, USER)?;
                if let Err(error) = disk.commit(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    &transaction.changes[..transaction.count],
                ) {
                    *valid = false;
                    return Err(error);
                }
                Ok(())
            }
            SYS_MOVE => {
                let separator = path
                    .iter()
                    .position(|byte| *byte == b' ')
                    .ok_or("Usage: mv <source> <destination>")?;
                let source = &path[..separator];
                let destination = &path[separator + 1..];
                if source.is_empty() || destination.is_empty() || destination.contains(&b' ') {
                    return Err("Usage: mv <source> <destination>");
                }
                disk.check_writable(fs.start)?;
                let change = super::move_entry::prepare(fs, disk, *cwd, source, destination, USER)?;
                if let Err(error) = disk.commit(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    core::slice::from_ref(&change),
                ) {
                    *valid = false;
                    return Err(error);
                }
                Ok(())
            }
            SYS_TRUNCATE => {
                if path.is_empty() {
                    return Err("Usage: truncate <path>");
                }
                disk.check_writable(fs.start)?;
                let transaction = super::write_file::prepare(fs, disk, *cwd, path, &[], USER)?;
                if let Err(error) = disk.commit(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    &transaction.changes[..transaction.count],
                ) {
                    *valid = false;
                    return Err(error);
                }
                Ok(())
            }
            SYS_WRITEFILE | SYS_APPEND => {
                let separator = path
                    .iter()
                    .position(|byte| *byte == b' ')
                    .ok_or("Usage: writefile|append <path> <text>")?;
                let name = &path[..separator];
                let text = &path[separator + 1..];
                if name.is_empty() || text.is_empty() {
                    return Err("Usage: writefile|append <path> <text>");
                }
                disk.check_writable(fs.start)?;
                let mut appended = [0; super::write_file::MAX_FILE_SIZE];
                let content = if operation == SYS_APPEND {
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
                let transaction = super::write_file::prepare(fs, disk, *cwd, name, content, USER)?;
                if let Err(error) = disk.commit(
                    fs.start,
                    fs.start + fs.blocks * 8,
                    &transaction.changes[..transaction.count],
                ) {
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
