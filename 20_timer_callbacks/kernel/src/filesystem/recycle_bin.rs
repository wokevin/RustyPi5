// SPDX-License-Identifier: MIT OR Apache-2.0

//! Journaled recycling of owned files and empty directories in their original inode slots.

use super::{
    crc_update, delete, mkdir_test::Change, Filesystem, Identity, SectorRead, UNAVAILABLE,
};

fn owned_entry(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    inode: u32,
    user: Identity,
) -> Result<super::Node, &'static str> {
    let node = fs.node(disk, inode)?;
    if !(node.kind == 3 || node.kind == 4) || node.uid != user.uid {
        return Err(UNAVAILABLE);
    }
    let parent = fs.authorized_node(disk, node.parent, user)?;
    let shift = if parent.uid == user.uid {
        6
    } else if parent.gid == user.gid {
        3
    } else {
        0
    };
    if !parent.directory
        || (parent.mode >> shift) & 7 != 7
        || (parent.mode & 0o1000 != 0 && user.uid != parent.uid && user.uid != node.uid)
    {
        return Err(UNAVAILABLE);
    }
    Ok(node)
}

fn change_kind(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    inode: u32,
    kind: u32,
) -> Result<Change, &'static str> {
    let mut change = Change {
        sector: fs.start + 24 + inode as u64 / 4,
        data: [0; 512],
    };
    disk.read_sector(change.sector, &mut change.data)?;
    let offset = inode as usize % 4 * 128;
    let record = &mut change.data[offset..offset + 128];
    record[..4].copy_from_slice(&kind.to_le_bytes());
    let checksum = !crc_update(!0, &record[..124]);
    record[124..128].copy_from_slice(&checksum.to_le_bytes());
    Ok(change)
}

/// Prepare an owned file or empty directory for recovery; no data blocks are freed.
pub(crate) fn recycle(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    path: &[u8],
    user: Identity,
    directory: bool,
) -> Result<Change, &'static str> {
    let inode = delete::validate_target(fs, disk, cwd, path, user, directory)?;
    let node = fs.node(disk, inode)?;
    if node.uid != user.uid {
        return Err("Only owned entries can be recycled");
    }
    change_kind(fs, disk, inode, if directory { 4 } else { 3 })
}

/// Prepare restoration to the original parent and name, refusing collisions.
pub(crate) fn restore(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    inode: u32,
    user: Identity,
) -> Result<Change, &'static str> {
    let node = owned_entry(fs, disk, inode, user)?;
    for index in 1..fs.count {
        let other = fs.node(disk, index)?;
        if other.kind > 0
            && other.kind < 3
            && other.parent == node.parent
            && other.name() == node.name()
        {
            return Err("Original destination already exists");
        }
    }
    change_kind(fs, disk, inode, if node.directory { 1 } else { 2 })
}

/// Prepare permanent deletion of one owned recycled entry.
pub(crate) fn purge(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    inode: u32,
    user: Identity,
) -> Result<delete::Transaction, &'static str> {
    let node = owned_entry(fs, disk, inode, user)?;
    if node.directory {
        for index in 1..fs.count {
            if fs.node(disk, index)?.parent == inode {
                return Err("Directory is not empty");
            }
        }
    }
    delete::prepare_inode(fs, disk, inode, &node)
}

/// Emit owned recycled entries as inode ID, parent inode ID and name.
pub(crate) fn list(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    user: Identity,
    mut emit: impl FnMut(&[u8]),
) -> Result<(), &'static str> {
    fn number(value: u32, emit: &mut impl FnMut(&[u8])) {
        let mut digits = [0; 10];
        let mut position = digits.len();
        let mut value = value;
        loop {
            position -= 1;
            digits[position] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        emit(&digits[position..]);
    }
    for inode in 1..fs.count {
        let node = fs.node(disk, inode)?;
        if (node.kind == 3 || node.kind == 4) && node.uid == user.uid {
            number(inode, &mut emit);
            emit(b" parent=");
            number(node.parent, &mut emit);
            emit(b" ");
            emit(node.name());
            if node.directory {
                emit(b"/");
            }
            emit(b"\n");
        }
    }
    Ok(())
}

/// Parse a decimal inode ID without truncation or accepting trailing bytes.
pub(crate) fn parse_id(bytes: &[u8]) -> Result<u32, &'static str> {
    if bytes.is_empty() {
        return Err("Expected recycle entry ID");
    }
    let mut id = 0u32;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return Err("Expected recycle entry ID");
        }
        id = id
            .checked_mul(10)
            .and_then(|value| value.checked_add((byte - b'0') as u32))
            .ok_or("Recycle entry ID overflow")?;
    }
    Ok(id)
}
