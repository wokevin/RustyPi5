// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read-only inspection of the limited GPT layout used by the filesystem.

use super::{crc_update, u32_at, u64_at, SectorRead};

/// One occupied GPT entry. Identifiers use GPT's on-disk byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    /// Original zero-based GPT entry index.
    pub index: u8,
    /// Partition type GUID in GPT byte order.
    pub type_guid: [u8; 16],
    /// Unique partition GUID in GPT byte order.
    pub unique_guid: [u8; 16],
    /// First sector, inclusive.
    pub first_lba: u64,
    /// Last sector, inclusive.
    pub last_lba: u64,
    /// Raw little-endian UTF-16 partition name units, including any padding.
    pub name: [u16; 36],
}

/// Select an occupied entry by its zero-based index or partition type GUID.
pub enum Selector {
    /// Index in the 128-entry table, including unused entries.
    Index(u8),
    /// Partition type GUID in GPT on-disk byte order.
    Type([u8; 16]),
}

/// Matching entries, returned only after the complete table passes validation.
pub struct Matches {
    /// Number of occupied entries matching the selector.
    pub count: usize,
    /// First matching entry in on-disk order, if any.
    pub first: Option<Partition>,
}

/// Inspect the primary GPT without writing to the device.
///
/// Supports 512-byte sectors and exactly 128 entries of 128 bytes each.
/// Each call scans and validates the whole table, even when selecting one
/// entry. Overlap detection retains at most 128 pairs of LBAs, rather than a
/// full decoded table. Repeated index queries do not form an atomic snapshot;
/// the caller must prevent disk changes throughout inspection and use.
///
/// Validates the primary header and entry checksums, bounds and overlap. It
/// does not check the protective MBR, backup GPT, unique GUIDs or partition
/// contents. A successful result is not authorization to modify a disk;
/// unsupported or corrupt metadata is an error, not empty.
pub fn inspect(disk: &mut impl SectorRead, selector: Selector) -> Result<Matches, &'static str> {
    if matches!(selector, Selector::Index(index) if index >= 128) {
        return Err("Invalid GPT entry index");
    }
    let mut sector = [0u8; 512];
    disk.read_sector(1, &mut sector)?;
    if &sector[..8] != b"EFI PART"
        || u32_at(&sector, 8) != 0x10000
        || u32_at(&sector, 12) != 92
        || u64_at(&sector, 24) != 1
        || u64_at(&sector, 32) != disk.sectors().checked_sub(1).ok_or("Disk too small")?
        || u32_at(&sector, 80) != 128
        || u32_at(&sector, 84) != 128
    {
        return Err("Unsupported GPT layout");
    }
    let expected = u32_at(&sector, 16);
    sector[16..20].fill(0);
    if !crc_update(!0, &sector[..92]) != expected {
        return Err("GPT header checksum mismatch");
    }
    let table = u64_at(&sector, 72);
    let first_usable = u64_at(&sector, 40);
    let last_usable = u64_at(&sector, 48);
    if table < 2
        || table.checked_add(32).map_or(true, |end| end > first_usable)
        || last_usable >= disk.sectors() - 1
        || first_usable > last_usable
    {
        return Err("Invalid GPT bounds");
    }
    let table_crc = u32_at(&sector, 88);
    let mut state = !0;
    let mut ranges = [(0u64, 0u64); 128];
    let mut range_count = 0;
    let mut result = Matches {
        count: 0,
        first: None,
    };
    for index in 0..32 {
        disk.read_sector(table + index, &mut sector)?;
        state = crc_update(state, &sector);
        for (slot, entry) in sector.chunks_exact(128).enumerate() {
            if entry[..16].iter().all(|byte| *byte == 0) {
                continue;
            }
            let start = u64_at(entry, 32);
            let end = u64_at(entry, 40);
            if start < first_usable || start > end || end > last_usable {
                return Err("Invalid GPT partition bounds");
            }
            if ranges[..range_count]
                .iter()
                .any(|&(first, last)| start <= last && first <= end)
            {
                return Err("Overlapping GPT partitions");
            }
            ranges[range_count] = (start, end);
            range_count += 1;
            let entry_index = (index as usize * 4 + slot) as u8;
            let selected = match selector {
                Selector::Index(wanted) => entry_index == wanted,
                Selector::Type(wanted) => entry[..16] == wanted,
            };
            if selected {
                result.count += 1;
                if result.first.is_none() {
                    let mut item = Partition {
                        index: entry_index,
                        type_guid: [0; 16],
                        unique_guid: [0; 16],
                        first_lba: start,
                        last_lba: end,
                        name: [0; 36],
                    };
                    item.type_guid.copy_from_slice(&entry[..16]);
                    item.unique_guid.copy_from_slice(&entry[16..32]);
                    for (position, units) in entry[56..128].chunks_exact(2).enumerate() {
                        item.name[position] = u16::from_le_bytes([units[0], units[1]]);
                    }
                    result.first = Some(item);
                }
            }
        }
    }
    if !state != table_crc {
        return Err("GPT partition checksum mismatch");
    }
    Ok(result)
}
