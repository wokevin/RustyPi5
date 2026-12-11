// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded RustyPi5FS v1 reader and journaled QEMU shell operations.
//!
//! Mount validates metadata before use. The backing disk must not be modified
//! externally while mounted; checksums detect corruption, not tampering.

#[path = "gpt_partitions.rs"]
pub mod gpt;

#[allow(dead_code)]
#[path = "filesystem/allocator.rs"]
mod allocator;
#[cfg(feature = "bsp_qemu_x86")]
#[path = "../../ai/kernel/assistant_file_proposal.rs"]
pub(crate) mod assistant_file_proposal;
#[cfg(feature = "bsp_qemu_x86")]
#[path = "filesystem/ata.rs"]
mod ata;
#[cfg(any(test, feature = "bsp_qemu_x86", feature = "pi5_nvme_root"))]
#[path = "filesystem/delete.rs"]
pub(crate) mod delete;
#[cfg(any(test, feature = "bsp_qemu_x86", feature = "pi5_nvme_root"))]
#[path = "filesystem/mkdir_test.rs"]
pub(crate) mod mkdir_test;
#[cfg(feature = "pi5_nvme_model_probe")]
#[path = "../../ai/kernel/filesystem_model_adapter.rs"]
pub(crate) mod model_source;
#[cfg(any(test, feature = "bsp_qemu_x86", feature = "pi5_nvme_root"))]
#[path = "filesystem/move_entry.rs"]
pub(crate) mod move_entry;
#[cfg(any(
    feature = "pi5_nvme_model_partition_probe",
    feature = "qemu_model_probe"
))]
#[path = "../../ai/kernel/partition_model_adapter.rs"]
pub(crate) mod partition_model_source;
#[cfg(any(test, feature = "pi5_nvme_root"))]
#[path = "filesystem/pi5_root_session.rs"]
pub mod pi5_root_session;
#[cfg(feature = "qemu_model_probe")]
#[path = "../../ai/kernel/qemu_model_disk.rs"]
pub(crate) mod qemu_model_disk;
#[cfg(any(test, feature = "bsp_qemu_x86", feature = "pi5_nvme_root"))]
#[path = "filesystem/recycle_bin.rs"]
pub(crate) mod recycle_bin;
#[cfg(feature = "bsp_qemu_x86")]
#[path = "filesystem/shell.rs"]
pub mod shell;
#[cfg(any(test, feature = "bsp_qemu_x86", feature = "pi5_nvme_root"))]
#[path = "filesystem/write_file.rs"]
pub(crate) mod write_file;
#[cfg(any(test, feature = "bsp_qemu_x86", feature = "pi5_nvme_root"))]
#[path = "../../tools/write_journal.rs"]
mod write_journal;

/// Sector access required by the filesystem; addresses are absolute disk LBAs.
///
/// The default write and flush implementations reject writes, and the default
/// mount hook rejects a pending journal rather than attempting recovery.
pub trait SectorRead {
    /// Return the number of 512-byte sectors on the backing disk.
    fn sectors(&self) -> u64;
    /// Read one complete sector, reporting I/O or bounds errors.
    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str>;
    /// Stage a sector in the data region of the filesystem at `[start, end)`.
    fn write_data_sector(
        &mut self,
        _start: u64,
        _end: u64,
        _lba: u64,
        _data: &[u8; 512],
    ) -> Result<(), &'static str> {
        Err("Filesystem data writes are unavailable")
    }
    /// Persist previously staged data before its metadata is committed.
    fn flush_data(&mut self) -> Result<(), &'static str> {
        Err("Filesystem data flush is unavailable")
    }

    /// Check or recover the journal before filesystem metadata is validated.
    fn prepare_mount(&mut self, start: u64, _end: u64) -> Result<(), &'static str> {
        let mut marker = [0; 512];
        let mut header = [0; 512];
        self.read_sector(start + 1, &mut marker)?;
        if marker == journal_marker() {
            self.read_sector(start + 2, &mut header)?;
            if header != [0; 512] {
                return Err("Filesystem journal recovery required");
            }
        } else if marker != [0; 512] {
            return Err("Invalid filesystem journal marker");
        }
        Ok(())
    }
}

fn journal_marker() -> [u8; 512] {
    let mut marker = [0; 512];
    marker[..8].copy_from_slice(b"RPI5JNL1");
    marker
}

const ROOT_TYPE: [u8; 16] = [
    0x18, 0x14, 0xa0, 0x57, 0x8e, 0x26, 0xb0, 0x4c, 0x9e, 0x97, 0x78, 0x3a, 0xcd, 0x85, 0x63, 0x05,
];
const UNAVAILABLE: &str = "Path unavailable";

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u32_at(bytes, offset) as u64 | ((u32_at(bytes, offset + 4) as u64) << 32)
}

fn crc_update(mut state: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        state ^= byte as u32;
        for _ in 0..8 {
            state = (state >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(state & 1)));
        }
    }
    state
}

/// UID and primary GID used for filesystem authorization.
#[derive(Clone, Copy)]
pub struct Identity {
    /// User ID used for owner permission checks.
    pub uid: u32,
    /// Primary group ID used when the user is not the owner.
    pub gid: u32,
}

/// Validated inode metadata; obtaining a node does not authorize access.
#[derive(Clone, Copy)]
pub struct Node {
    kind: u32,
    /// Whether this inode represents a directory.
    pub directory: bool,
    /// Parent inode number; the root is its own parent.
    pub parent: u32,
    name: [u8; 64],
    name_length: usize,
    uid: u32,
    gid: u32,
    mode: u32,
    first: u64,
    size: u64,
}

impl Node {
    /// Return the inode name as stored ASCII bytes, without a terminator.
    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_length]
    }

    fn accessible(&self, user: Identity) -> bool {
        if self.kind == 0 || self.kind >= 3 {
            return false;
        }
        let shift = if self.uid == user.uid {
            6
        } else if self.gid == user.gid {
            3
        } else {
            0
        };
        let required = if self.directory { 5 } else { 4 };
        ((self.mode >> shift) & required) == required
    }
}

/// Validated filesystem geometry and inode high-water mark.
///
/// Callers must serialize changes and keep this state in sync with committed
/// metadata; this type does not lock or own the backing device.
pub struct Filesystem {
    start: u64,
    blocks: u64,
    count: u32,
}

impl Filesystem {
    /// Recover as supported by the device, then validate GPT and filesystem metadata.
    ///
    /// Returns an error for invalid metadata, unavailable recovery, or I/O
    /// failure; it does not fabricate an empty filesystem.
    pub fn mount(disk: &mut impl SectorRead) -> Result<Self, &'static str> {
        let matches = gpt::inspect(disk, gpt::Selector::Type(ROOT_TYPE))?;
        if matches.count > 1 {
            return Err("Multiple RustyPi5 root partitions");
        }
        let partition = matches.first.ok_or("RustyPi5 root partition not found")?;
        let (start, end) = (partition.first_lba, partition.last_lba);
        if start % 8 != 0 {
            return Err("Invalid root partition bounds");
        }
        let mut sector = [0u8; 512];
        if end - start + 1 < 88 {
            return Err("Root partition too small");
        }
        disk.prepare_mount(start, end + 1)?;
        disk.read_sector(start, &mut sector)?;
        if &sector[..8] != b"RPI5FS01"
            || u32_at(&sector, 8) != 1
            || u32_at(&sector, 12) != 4096
            || u32_at(&sector, 28) != 3
            || u32_at(&sector, 32) != 11
            || u32_at(&sector, 36) != 0
            || !crc_update(!0, &sector[..40]) != u32_at(&sector, 40)
        {
            return Err("Unsupported or corrupt RustyPi5FS superblock");
        }
        let fs = Self {
            start,
            blocks: u64_at(&sector, 16),
            count: u32_at(&sector, 24),
        };
        if fs.blocks < 11
            || fs.blocks > 32768
            || fs.blocks * 8 > end - start + 1
            || fs.count == 0
            || fs.count > 256
        {
            return Err("Invalid filesystem bounds");
        }
        for block in 0..11 {
            fs.allocated(disk, 2, block)?;
        }
        let mut previous_end = 11;
        for index in 0..fs.count {
            let node = fs.node(disk, index)?;
            if node.kind == 0 {
                if index == 0 {
                    return Err("Invalid root inode");
                }
                if fs.is_allocated(disk, 1, index as u64)? {
                    return Err("Deleted inode remains allocated");
                }
                continue;
            }
            fs.allocated(disk, 1, index as u64)?;
            if index == 0 {
                if !node.directory || node.parent != 0 || node.name_length != 0 {
                    return Err("Invalid root inode");
                }
            } else {
                if !fs.node(disk, node.parent)?.directory
                    || node.name_length == 0
                    || node.name() == b"."
                    || node.name() == b".."
                    || !node
                        .name()
                        .iter()
                        .all(|byte| (b' '..=b'~').contains(byte) && *byte != b'/')
                {
                    return Err("Invalid directory entry");
                }
                for prior in 1..index {
                    let other = fs.node(disk, prior)?;
                    if node.kind < 3
                        && other.kind > 0
                        && other.kind < 3
                        && node.parent == other.parent
                        && node.name() == other.name()
                    {
                        return Err("Duplicate directory entry");
                    }
                }
                let mut ancestor = node.parent;
                let mut remaining = fs.count;
                while ancestor != 0 {
                    if remaining == 0 {
                        return Err("Directory parent cycle");
                    }
                    let parent = fs.node(disk, ancestor)?;
                    if !parent.directory {
                        return Err("Invalid directory entry");
                    }
                    ancestor = parent.parent;
                    remaining -= 1;
                }
            }
            if node.directory || node.size == 0 {
                if node.first != 0 || node.size != 0 {
                    return Err("Invalid empty inode extent");
                }
            } else {
                let blocks = node.size.checked_add(4095).ok_or("File size overflow")? / 4096;
                let end = node
                    .first
                    .checked_add(blocks)
                    .ok_or("File extent overflow")?;
                if node.first < previous_end || end > fs.blocks {
                    return Err("Overlapping or out-of-range file extent");
                }
                for block in node.first..end {
                    fs.allocated(disk, 2, block)?;
                }
                previous_end = end;
            }
        }
        Ok(fs)
    }

    fn allocated(
        &self,
        disk: &mut impl SectorRead,
        bitmap: u64,
        bit: u64,
    ) -> Result<(), &'static str> {
        if !self.is_allocated(disk, bitmap, bit)? {
            return Err("Referenced inode or block is unallocated");
        }
        Ok(())
    }

    fn is_allocated(
        &self,
        disk: &mut impl SectorRead,
        bitmap: u64,
        bit: u64,
    ) -> Result<bool, &'static str> {
        let mut sector = [0u8; 512];
        disk.read_sector(self.start + bitmap * 8 + bit / 4096, &mut sector)?;
        Ok(sector[(bit % 4096 / 8) as usize] & (1 << (bit % 8)) != 0)
    }

    /// Read and validate an inode, including deleted tombstones, without authorization.
    pub fn node(&self, disk: &mut impl SectorRead, index: u32) -> Result<Node, &'static str> {
        if index >= self.count {
            return Err("Invalid inode number");
        }
        let mut sector = [0u8; 512];
        disk.read_sector(self.start + 24 + index as u64 / 4, &mut sector)?;
        let offset = index as usize % 4 * 128;
        let record = &sector[offset..offset + 128];
        let kind = u32_at(record, 0);
        let length = u32_at(record, 20) as usize;
        if !crc_update(!0, &record[..124]) != u32_at(record, 124)
            || kind > 4
            || length > 63
            || u32_at(record, 12) & !0o7777 != 0
        {
            return Err("Corrupt or unsupported inode");
        }
        let parent = u32_at(record, 16);
        let first = u64_at(record, 24);
        let size = u64_at(record, 32);
        if kind == 0 {
            if parent != 0
                || length != 0
                || first != 0
                || size != 0
                || u32_at(record, 4) != 0
                || u32_at(record, 8) != 0
                || u32_at(record, 12) != 0
                || record[40..124].iter().any(|byte| *byte != 0)
            {
                return Err("Invalid deleted inode");
            }
        } else if (index == 0 && (kind != 1 || parent != 0 || length != 0))
            || (index != 0 && (parent >= self.count || parent == index))
        {
            return Err("Invalid inode parent or root");
        }
        if kind == 1 || kind == 4 || size == 0 {
            if first != 0 || size != 0 {
                return Err("Invalid empty inode extent");
            }
        } else {
            let blocks = size.checked_add(4095).ok_or("File size overflow")? / 4096;
            let end = first.checked_add(blocks).ok_or("File extent overflow")?;
            if first < 11 || end > self.blocks {
                return Err("Out-of-range file extent");
            }
        }
        let mut name = [0; 64];
        name.copy_from_slice(&record[40..104]);
        Ok(Node {
            kind,
            directory: kind == 1 || kind == 4,
            uid: u32_at(record, 4),
            gid: u32_at(record, 8),
            mode: u32_at(record, 12),
            parent,
            name,
            name_length: length,
            first,
            size,
        })
    }

    fn authorized_node(
        &self,
        disk: &mut impl SectorRead,
        index: u32,
        user: Identity,
    ) -> Result<Node, &'static str> {
        let node = self.node(disk, index)?;
        if !node.accessible(user) {
            return Err(UNAVAILABLE);
        }
        let mut current = index;
        let mut parent = node.parent;
        let mut remaining = self.count;
        while current != 0 {
            if remaining == 0 {
                return Err("Directory parent cycle");
            }
            let directory = self.node(disk, parent)?;
            if !directory.directory || !directory.accessible(user) {
                return Err(UNAVAILABLE);
            }
            current = parent;
            parent = directory.parent;
            remaining -= 1;
        }
        Ok(node)
    }

    /// Resolve an absolute or cwd-relative path using the supplied identity.
    ///
    /// Missing and inaccessible entries both return `Path unavailable`.
    pub fn lookup(
        &self,
        disk: &mut impl SectorRead,
        cwd: u32,
        path: &[u8],
        user: Identity,
    ) -> Result<u32, &'static str> {
        if path.len() > 127 || !path.iter().all(|byte| (b' '..=b'~').contains(byte)) {
            return Err("Invalid path (maximum 127 ASCII bytes)");
        }
        let mut current = if path.first() == Some(&b'/') { 0 } else { cwd };
        if !self.authorized_node(disk, current, user)?.directory {
            return Err(UNAVAILABLE);
        }
        for component in path
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty())
        {
            let directory = self.node(disk, current)?;
            if !directory.directory || !directory.accessible(user) {
                return Err(UNAVAILABLE);
            }
            if component == b"." {
                continue;
            }
            if component == b".." {
                current = directory.parent;
                continue;
            }
            let mut found = None;
            for index in 1..self.count {
                let node = self.node(disk, index)?;
                if node.parent == current && node.name() == component && node.accessible(user) {
                    found = Some(index);
                    break;
                }
            }
            current = found.ok_or(UNAVAILABLE)?;
        }
        let node = self.node(disk, current)?;
        if !node.accessible(user) || (path.last() == Some(&b'/') && !node.directory) {
            return Err(UNAVAILABLE);
        }
        Ok(current)
    }

    /// Emit accessible children of a directory, with `/` for directories.
    ///
    /// An I/O error can occur after some entries have already been emitted.
    pub fn list(
        &self,
        disk: &mut impl SectorRead,
        directory: u32,
        user: Identity,
        mut emit: impl FnMut(&[u8]),
    ) -> Result<(), &'static str> {
        let parent = self.authorized_node(disk, directory, user)?;
        if !parent.directory {
            return Err(UNAVAILABLE);
        }
        for index in 1..self.count {
            let node = self.node(disk, index)?;
            if node.parent == directory && node.accessible(user) {
                emit(node.name());
                emit(if node.directory { b"/\n" } else { b"\n" });
            }
        }
        Ok(())
    }

    /// Read a whole authorized regular file; reject an undersized buffer.
    ///
    /// On I/O failure the buffer may contain a partial prefix and must be discarded.
    pub fn read_file(
        &self,
        disk: &mut impl SectorRead,
        inode: u32,
        user: Identity,
        output: &mut [u8],
    ) -> Result<usize, &'static str> {
        let node = self.authorized_node(disk, inode, user)?;
        if node.directory {
            return Err(UNAVAILABLE);
        }
        if node.size > output.len() as u64 {
            return Err("File exceeds buffer capacity");
        }
        self.read_node_at(disk, &node, 0, output)
    }

    /// Return the size of an authorized regular file.
    pub fn file_size(
        &self,
        disk: &mut impl SectorRead,
        inode: u32,
        user: Identity,
    ) -> Result<u64, &'static str> {
        let node = self.authorized_node(disk, inode, user)?;
        if node.directory {
            return Err(UNAVAILABLE);
        }
        Ok(node.size)
    }

    /// Read at most `output.len()` bytes from an authorized file at `offset`.
    ///
    /// EOF returns zero. On I/O failure, discard any partially written output.
    pub fn read_file_at(
        &self,
        disk: &mut impl SectorRead,
        inode: u32,
        user: Identity,
        offset: u64,
        output: &mut [u8],
    ) -> Result<usize, &'static str> {
        let node = self.authorized_node(disk, inode, user)?;
        if node.directory {
            return Err(UNAVAILABLE);
        }
        self.read_node_at(disk, &node, offset, output)
    }

    fn read_node_at(
        &self,
        disk: &mut impl SectorRead,
        node: &Node,
        offset: u64,
        output: &mut [u8],
    ) -> Result<usize, &'static str> {
        if offset >= node.size || output.is_empty() {
            return Ok(0);
        }
        let count = core::cmp::min(node.size - offset, output.len() as u64) as usize;
        let mut sector = [0u8; 512];
        let mut used = 0;
        while used < count {
            let position = offset + used as u64;
            disk.read_sector(self.start + node.first * 8 + position / 512, &mut sector)?;
            let within = (position % 512) as usize;
            let length = core::cmp::min(512 - within, count - used);
            output[used..used + length].copy_from_slice(&sector[within..within + length]);
            used += length;
        }
        Ok(used)
    }

    /// Stream an authorized file's raw bytes to `emit` in sector-sized chunks.
    ///
    /// I/O errors can follow partial output; terminal sanitization is the caller's job.
    pub fn cat(
        &self,
        disk: &mut impl SectorRead,
        inode: u32,
        user: Identity,
        mut emit: impl FnMut(&[u8]),
    ) -> Result<(), &'static str> {
        let node = self.authorized_node(disk, inode, user)?;
        if node.directory {
            return Err(UNAVAILABLE);
        }
        let mut sector = [0u8; 512];
        let mut remaining = node.size;
        let mut lba = self.start + node.first * 8;
        while remaining != 0 {
            disk.read_sector(lba, &mut sector)?;
            let length = core::cmp::min(remaining, 512) as usize;
            emit(&sector[..length]);
            remaining -= length as u64;
            lba += 1;
        }
        Ok(())
    }

    /// Emit the authorized current directory as an absolute path and newline.
    pub fn pwd(
        &self,
        disk: &mut impl SectorRead,
        cwd: u32,
        user: Identity,
        mut emit: impl FnMut(&[u8]),
    ) -> Result<(), &'static str> {
        if !self.authorized_node(disk, cwd, user)?.directory {
            return Err(UNAVAILABLE);
        }
        let mut path = [0u8; 128];
        let mut used = path.len();
        let mut current = cwd;
        while current != 0 {
            let node = self.node(disk, current)?;
            if !node.directory || !node.accessible(user) {
                return Err(UNAVAILABLE);
            }
            used = used
                .checked_sub(node.name_length + 1)
                .filter(|offset| *offset != 0)
                .ok_or("Path exceeds 127 bytes")?;
            path[used] = b'/';
            path[used + 1..used + 1 + node.name_length].copy_from_slice(node.name());
            current = node.parent;
        }
        if used == path.len() {
            used -= 1;
            path[used] = b'/';
        }
        emit(&path[used..]);
        emit(b"\n");
        Ok(())
    }
}
