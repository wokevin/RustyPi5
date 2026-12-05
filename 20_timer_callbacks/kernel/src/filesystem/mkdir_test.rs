// SPDX-License-Identifier: MIT OR Apache-2.0

//! Prepare metadata sectors for directory and empty-file creation transactions.

use super::{crc_update, Filesystem, Identity, SectorRead, UNAVAILABLE};

/// A replacement sector at an absolute disk LBA for a journal transaction.
pub(crate) struct Change {
    pub sector: u64,
    pub data: [u8; 512],
}

/// Prepare a private directory creation; the caller must journal the result.
pub(crate) fn prepare(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    path: &[u8],
    user: Identity,
) -> Result<[Change; 3], &'static str> {
    prepare_entry(fs, disk, cwd, path, user, true)
}

/// Prepare creation of a private empty file without overwriting an existing entry.
pub(crate) fn prepare_file(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    path: &[u8],
    user: Identity,
) -> Result<[Change; 3], &'static str> {
    if path.last() == Some(&b'/') {
        return Err("Invalid file name");
    }
    prepare_entry(fs, disk, cwd, path, user, false)
}

fn prepare_entry(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    path: &[u8],
    user: Identity,
    directory: bool,
) -> Result<[Change; 3], &'static str> {
    if path.is_empty() || path.len() > 127 || !path.iter().all(|b| (b' '..=b'~').contains(b)) {
        return Err(if directory {
            "Invalid directory path"
        } else {
            "Invalid file path"
        });
    }
    let end = path
        .iter()
        .rposition(|b| *b != b'/')
        .ok_or("Invalid directory name")?
        + 1;
    let path = &path[..end];
    let start = path.iter().rposition(|b| *b == b'/').map_or(0, |i| i + 1);
    let name = &path[start..];
    if name.is_empty() || name.len() > 63 || name == b"." || name == b".." {
        return Err("Invalid directory name");
    }
    let parent_path = if start == 0 {
        &b"."[..]
    } else {
        &path[..start]
    };
    let parent = fs.lookup(disk, cwd, parent_path, user)?;
    let node = fs.authorized_node(disk, parent, user)?;
    let shift = if node.uid == user.uid {
        6
    } else if node.gid == user.gid {
        3
    } else {
        0
    };
    if !node.directory || (node.mode >> shift) & 7 != 7 {
        return Err(UNAVAILABLE);
    }
    for index in 1..fs.count {
        let existing = fs.node(disk, index)?;
        if existing.kind > 0
            && existing.kind < 3
            && existing.parent == parent
            && existing.name() == name
        {
            return Err("Directory entry already exists");
        }
    }
    if fs.count >= 256 {
        return Err("No free inode slots");
    }
    let mut bitmap = Change {
        sector: fs.start + 8,
        data: [0; 512],
    };
    let mut inode = Change {
        sector: fs.start + 24 + fs.count as u64 / 4,
        data: [0; 512],
    };
    let mut superblock = Change {
        sector: fs.start,
        data: [0; 512],
    };
    disk.read_sector(bitmap.sector, &mut bitmap.data)?;
    disk.read_sector(inode.sector, &mut inode.data)?;
    disk.read_sector(superblock.sector, &mut superblock.data)?;
    let bit = fs.count as usize;
    if bitmap.data[bit / 8] & (1 << (bit % 8)) != 0 {
        return Err("Next inode slot is allocated");
    }
    bitmap.data[bit / 8] |= 1 << (bit % 8);
    let offset = bit % 4 * 128;
    let record = &mut inode.data[offset..offset + 128];
    record.fill(0);
    let kind: u32 = if directory { 1 } else { 2 };
    let mode: u32 = if directory { 0o700 } else { 0o600 };
    record[0..4].copy_from_slice(&kind.to_le_bytes());
    record[4..8].copy_from_slice(&user.uid.to_le_bytes());
    record[8..12].copy_from_slice(&user.gid.to_le_bytes());
    record[12..16].copy_from_slice(&mode.to_le_bytes());
    record[16..20].copy_from_slice(&parent.to_le_bytes());
    record[20..24].copy_from_slice(&(name.len() as u32).to_le_bytes());
    record[40..40 + name.len()].copy_from_slice(name);
    let checksum = !crc_update(!0, &record[..124]);
    record[124..128].copy_from_slice(&checksum.to_le_bytes());
    superblock.data[24..28].copy_from_slice(&(fs.count + 1).to_le_bytes());
    let checksum = !crc_update(!0, &superblock.data[..40]);
    superblock.data[40..44].copy_from_slice(&checksum.to_le_bytes());
    Ok([bitmap, inode, superblock])
}
