// SPDX-License-Identifier: MIT OR Apache-2.0

//! Prepare file and directory deletion tombstones and block-bitmap updates.

use super::{crc_update, mkdir_test::Change, Filesystem, Identity, SectorRead, UNAVAILABLE};

/// Tombstone and allocation updates; only the first `count` entries are valid.
pub(crate) struct Transaction {
    pub changes: [Change; 4],
    pub count: usize,
}

/// Prepare deletion of an authorized file or empty directory without writing it.
///
/// The caller must serialize and journal the returned metadata. Referenced file
/// blocks are released, but their contents are not securely erased; extents
/// requiring more than two block-bitmap sectors cannot be deleted here.
pub(crate) fn prepare(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    path: &[u8],
    user: Identity,
    directory: bool,
) -> Result<Transaction, &'static str> {
    let inode = validate_target(fs, disk, cwd, path, user, directory)?;
    let node = fs.node(disk, inode)?;
    prepare_inode(fs, disk, inode, &node)
}

pub(super) fn validate_target(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    path: &[u8],
    user: Identity,
    directory: bool,
) -> Result<u32, &'static str> {
    if path.is_empty() || path.len() > 127 {
        return Err("Invalid path (maximum 127 ASCII bytes)");
    }
    let component = path
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
        .last();
    if component == Some(&b"."[..]) || component == Some(&b".."[..]) {
        return Err("Cannot remove . or ..");
    }
    let inode = fs.lookup(disk, cwd, path, user)?;
    if inode == 0 {
        return Err(UNAVAILABLE);
    }
    if inode == cwd {
        return Err("Cannot remove current directory");
    }
    let node = fs.authorized_node(disk, inode, user)?;
    if node.directory != directory {
        return Err(if directory {
            "Not a directory"
        } else {
            "Not a regular file"
        });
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

    if directory {
        for index in 1..fs.count {
            let child = fs.node(disk, index)?;
            if child.parent == inode {
                return Err("Directory is not empty");
            }
        }
    }

    Ok(inode)
}

pub(super) fn prepare_inode(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    inode: u32,
    node: &super::Node,
) -> Result<Transaction, &'static str> {
    let mut changes = [
        Change {
            sector: fs.start + 24 + inode as u64 / 4,
            data: [0; 512],
        },
        Change {
            sector: fs.start + 8,
            data: [0; 512],
        },
        Change {
            sector: 0,
            data: [0; 512],
        },
        Change {
            sector: 0,
            data: [0; 512],
        },
    ];
    disk.read_sector(changes[0].sector, &mut changes[0].data)?;
    disk.read_sector(changes[1].sector, &mut changes[1].data)?;

    let inode_offset = inode as usize % 4 * 128;
    let record = &mut changes[0].data[inode_offset..inode_offset + 128];
    record.fill(0);
    let checksum = !crc_update(!0, &record[..124]);
    record[124..128].copy_from_slice(&checksum.to_le_bytes());

    let inode_bit = inode as usize;
    if changes[1].data[inode_bit / 8] & (1 << (inode_bit % 8)) == 0 {
        return Err("Deleted inode is not allocated");
    }
    changes[1].data[inode_bit / 8] &= !(1 << (inode_bit % 8));

    let mut count = 2usize;
    let mut block_sectors = [0u64; 2];
    if !node.directory && node.size != 0 {
        let blocks = node.size.checked_add(4095).ok_or("File size overflow")? / 4096;
        let end = node
            .first
            .checked_add(blocks)
            .ok_or("File extent overflow")?;
        if end > fs.blocks {
            return Err("Out-of-range file extent");
        }
        for block in node.first..end {
            let sector = fs.start + 16 + block / 4096;
            let index = match block_sectors[..count - 2]
                .iter()
                .position(|&lba| lba == sector)
            {
                Some(index) => index,
                None => {
                    if count >= changes.len() {
                        return Err("Too many block bitmap sectors");
                    }
                    let index = count - 2;
                    block_sectors[index] = sector;
                    changes[count] = Change {
                        sector,
                        data: [0; 512],
                    };
                    disk.read_sector(sector, &mut changes[count].data)?;
                    count += 1;
                    index
                }
            };
            let bit = block % 4096;
            if changes[index + 2].data[(bit / 8) as usize] & (1 << (bit % 8)) == 0 {
                return Err("Referenced block is not allocated");
            }
            changes[index + 2].data[(bit / 8) as usize] &= !(1 << (bit % 8));
        }
    }

    Ok(Transaction { changes, count })
}
