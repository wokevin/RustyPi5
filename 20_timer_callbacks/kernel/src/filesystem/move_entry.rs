// SPDX-License-Identifier: MIT OR Apache-2.0

//! Prepare a journaled move without overwriting an existing directory entry.

use super::{crc_update, mkdir_test::Change, Filesystem, Identity, SectorRead, UNAVAILABLE};

/// Prepare one inode-sector update; callers must serialize and journal it.
pub(crate) fn prepare(
    fs: &Filesystem,
    disk: &mut impl SectorRead,
    cwd: u32,
    source: &[u8],
    destination: &[u8],
    user: Identity,
) -> Result<Change, &'static str> {
    if source.is_empty()
        || source.len() > 127
        || destination.is_empty()
        || destination.len() > 127
        || !destination.iter().all(|byte| (b' '..=b'~').contains(byte))
        || destination.last() == Some(&b'/')
    {
        return Err("Invalid move path");
    }
    let source_component = source
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
        .last();
    if source_component == Some(&b"."[..]) || source_component == Some(&b".."[..]) {
        return Err("Cannot move . or ..");
    }
    let inode = fs.lookup(disk, cwd, source, user)?;
    if inode == 0 {
        return Err("Cannot move root directory");
    }
    let node = fs.authorized_node(disk, inode, user)?;
    let source_parent = fs.authorized_node(disk, node.parent, user)?;
    let permission = |parent: &super::Node| {
        let shift = if parent.uid == user.uid {
            6
        } else if parent.gid == user.gid {
            3
        } else {
            0
        };
        parent.directory && (parent.mode >> shift) & 7 == 7
    };
    if !permission(&source_parent)
        || (source_parent.mode & 0o1000 != 0
            && user.uid != source_parent.uid
            && user.uid != node.uid)
    {
        return Err(UNAVAILABLE);
    }
    let start = destination
        .iter()
        .rposition(|byte| *byte == b'/')
        .map_or(0, |index| index + 1);
    let name = &destination[start..];
    if name.is_empty() || name.len() > 63 || name == b"." || name == b".." {
        return Err("Invalid destination name");
    }
    let parent_path = if start == 0 {
        &b"."[..]
    } else {
        &destination[..start]
    };
    let parent = fs.lookup(disk, cwd, parent_path, user)?;
    if !permission(&fs.authorized_node(disk, parent, user)?) {
        return Err(UNAVAILABLE);
    }
    let mut ancestor = parent;
    let mut remaining = fs.count;
    while ancestor != 0 {
        if ancestor == inode {
            return Err("Cannot move a directory into itself");
        }
        if remaining == 0 {
            return Err("Directory parent cycle");
        }
        ancestor = fs.node(disk, ancestor)?.parent;
        remaining -= 1;
    }
    for index in 1..fs.count {
        let existing = fs.node(disk, index)?;
        if existing.kind > 0
            && existing.kind < 3
            && existing.parent == parent
            && existing.name() == name
        {
            return Err("Destination already exists");
        }
    }
    let mut change = Change {
        sector: fs.start + 24 + inode as u64 / 4,
        data: [0; 512],
    };
    disk.read_sector(change.sector, &mut change.data)?;
    let offset = inode as usize % 4 * 128;
    let record = &mut change.data[offset..offset + 128];
    record[16..20].copy_from_slice(&parent.to_le_bytes());
    record[20..24].copy_from_slice(&(name.len() as u32).to_le_bytes());
    record[40..104].fill(0);
    record[40..40 + name.len()].copy_from_slice(name);
    let checksum = !crc_update(!0, &record[..124]);
    record[124..128].copy_from_slice(&checksum.to_le_bytes());
    Ok(change)
}
