// SPDX-License-Identifier: MIT OR Apache-2.0

//! Prepare a copy-on-write file replacement of up to 6 KiB.

use super::{crc_update, mkdir_test::Change, Filesystem, Identity, SectorRead, UNAVAILABLE};

/// Maximum final content size supported by shell replacement and append.
pub(crate) const MAX_FILE_SIZE: usize = 6 * 1024;

/// Metadata sector replacements; only the first `count` entries are valid.
pub(crate) struct Transaction {
    pub changes: [Change; 4],
    pub count: usize,
}

/// Stage and flush a new extent, then prepare its journaled metadata updates.
///
/// The caller must serialize this operation and commit the returned changes.
/// Both replacement and truncation reclaim the previously referenced extent.
/// Failure before commit leaves staged blocks unreferenced; a committed
/// transaction may be replayed after an error.
pub(crate) fn prepare(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    path: &[u8],
    content: &[u8],
    user: Identity,
) -> Result<Transaction, &'static str> {
    if content.len() > MAX_FILE_SIZE {
        return Err("File content exceeds 6 KiB limit");
    }
    let inode = fs.lookup(disk, cwd, path, user)?;
    let node = fs.authorized_node(disk, inode, user)?;
    let shift = if node.uid == user.uid {
        6
    } else if node.gid == user.gid {
        3
    } else {
        0
    };
    if node.directory || (node.mode >> shift) & 2 == 0 {
        return Err(UNAVAILABLE);
    }
    if node.size > MAX_FILE_SIZE as u64 {
        return Err("File exceeds 6 KiB write limit");
    }
    if content.is_empty() {
        let mut changes = [
            Change {
                sector: fs.start + 24 + inode as u64 / 4,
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
            Change {
                sector: 0,
                data: [0; 512],
            },
        ];
        disk.read_sector(changes[0].sector, &mut changes[0].data)?;
        let offset = inode as usize % 4 * 128;
        let record = &mut changes[0].data[offset..offset + 128];
        record[24..40].fill(0);
        let checksum = !crc_update(!0, &record[..124]);
        record[124..128].copy_from_slice(&checksum.to_le_bytes());
        let mut count = 1;
        if node.size != 0 {
            let blocks = (node.size + 4095) / 4096;
            for block in node.first..node.first + blocks {
                let sector = fs.start + 16 + block / 4096;
                let index = match changes[1..count]
                    .iter()
                    .position(|change| change.sector == sector)
                {
                    Some(index) => index + 1,
                    None => {
                        if count == changes.len() {
                            return Err("Too many block bitmap sectors");
                        }
                        changes[count].sector = sector;
                        disk.read_sector(sector, &mut changes[count].data)?;
                        count += 1;
                        count - 1
                    }
                };
                let bit = block % 4096;
                let byte = &mut changes[index].data[(bit / 8) as usize];
                let mask = 1 << (bit % 8);
                if *byte & mask == 0 {
                    return Err("Referenced block is not allocated");
                }
                *byte &= !mask;
            }
        }
        return Ok(Transaction { changes, count });
    }

    let needed = (content.len() as u64 + 4095) / 4096;
    let mut first = 11u64;
    let mut last = fs.blocks;
    for index in 1..fs.count {
        if index == inode {
            continue;
        }
        let other = fs.node(disk, index)?;
        if other.directory || other.size == 0 {
            continue;
        }
        let blocks = (other.size + 4095) / 4096;
        if index < inode {
            first = core::cmp::max(first, other.first + blocks);
        } else {
            last = core::cmp::min(last, other.first);
            break;
        }
    }
    let mut run = 0u64;
    let mut block = None;
    let mut bitmap_sector = u64::MAX;
    let mut bitmap = [0; 512];
    let mut bitmaps = [[0u8; 512]; 3];
    let mut bitmap_lbas = [0u64; 3];
    let mut bitmap_count = 0usize;
    let old_end = node.first + (node.size + 4095) / 4096;
    for candidate in first..last {
        let lba = fs.start + 16 + candidate / 4096;
        if lba != bitmap_sector {
            disk.read_sector(lba, &mut bitmap)?;
            bitmap_sector = lba;
        }
        let bit = candidate % 4096;
        if !(node.size != 0 && candidate >= node.first && candidate < old_end)
            && bitmap[(bit / 8) as usize] & (1 << (bit % 8)) == 0
        {
            if run == 0 {
                block = Some(candidate);
            }
            run += 1;
            if run == needed {
                break;
            }
        } else {
            run = 0;
            block = None;
        }
    }
    let block = block
        .filter(|_| run == needed)
        .ok_or("No contiguous free blocks in inode extent order")?;
    for allocated in block..block + needed {
        let lba = fs.start + 16 + allocated / 4096;
        let slot = match bitmap_lbas[..bitmap_count]
            .iter()
            .position(|&entry| entry == lba)
        {
            Some(slot) => slot,
            None => {
                if bitmap_count == bitmaps.len() {
                    return Err("Too many allocation bitmap sectors");
                }
                let slot = bitmap_count;
                bitmap_lbas[slot] = lba;
                disk.read_sector(lba, &mut bitmaps[slot])?;
                bitmap_count += 1;
                slot
            }
        };
        let bit = allocated % 4096;
        bitmaps[slot][(bit / 8) as usize] |= 1 << (bit % 8);
    }
    if node.size != 0 {
        let old_blocks = (node.size + 4095) / 4096;
        for old in node.first..node.first + old_blocks {
            let lba = fs.start + 16 + old / 4096;
            let slot = match bitmap_lbas[..bitmap_count]
                .iter()
                .position(|&entry| entry == lba)
            {
                Some(slot) => slot,
                None => {
                    if bitmap_count == bitmaps.len() {
                        return Err("Too many allocation bitmap sectors");
                    }
                    let slot = bitmap_count;
                    bitmap_lbas[slot] = lba;
                    disk.read_sector(lba, &mut bitmaps[slot])?;
                    bitmap_count += 1;
                    slot
                }
            };
            let bit = old % 4096;
            let byte = &mut bitmaps[slot][(bit / 8) as usize];
            let mask = 1 << (bit % 8);
            if *byte & mask == 0 {
                return Err("Referenced block is not allocated");
            }
            *byte &= !mask;
        }
    }

    let start_sector = fs.start + block * 8;
    for sector_index in 0..needed * 8 {
        let mut data = [0u8; 512];
        let offset = sector_index as usize * 512;
        if offset < content.len() {
            let end = core::cmp::min(offset + 512, content.len());
            data[..end - offset].copy_from_slice(&content[offset..end]);
        }
        disk.write_data_sector(
            fs.start,
            fs.start + fs.blocks * 8,
            start_sector + sector_index,
            &data,
        )?;
    }
    disk.flush_data()?;

    let mut changes = [
        Change {
            sector: fs.start + 24 + inode as u64 / 4,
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
        Change {
            sector: 0,
            data: [0; 512],
        },
    ];
    disk.read_sector(changes[0].sector, &mut changes[0].data)?;
    let offset = inode as usize % 4 * 128;
    let record = &mut changes[0].data[offset..offset + 128];
    record[24..32].copy_from_slice(&block.to_le_bytes());
    record[32..40].copy_from_slice(&(content.len() as u64).to_le_bytes());
    let checksum = !crc_update(!0, &record[..124]);
    record[124..128].copy_from_slice(&checksum.to_le_bytes());
    for index in 0..bitmap_count {
        changes[index + 1] = Change {
            sector: bitmap_lbas[index],
            data: bitmaps[index],
        };
    }
    Ok(Transaction {
        changes,
        count: bitmap_count + 1,
    })
}
