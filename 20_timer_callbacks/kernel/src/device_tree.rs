// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded, allocation-free reader for flattened device-tree blobs.
//!
//! The caller supplies an already accessible immutable byte slice. This module
//! does not map firmware memory, translate bus addresses, or configure devices.

const HEADER_SIZE: usize = 40;
const MAX_SIZE: usize = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

/// Errors in the flattened device-tree envelope or structure.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The buffer is too short, a range is invalid, or the blob is too large.
    InvalidBounds,
    /// The magic number is not a flattened device-tree magic number.
    InvalidMagic,
    /// The blob is not version 17-compatible.
    UnsupportedVersion,
    /// A block is misaligned, overlaps another, or has invalid reservation data.
    InvalidLayout,
    /// A structure token, node ordering, string, or extent is invalid.
    InvalidStructure,
    /// Node nesting exceeds the supported depth.
    DepthExceeded,
    /// A compatible or status property is malformed or duplicated.
    InvalidProperty,
    /// The requested compatible string is empty or contains a NUL byte.
    InvalidQuery,
}

/// One structural event. Names and values borrow from the original blob.
#[derive(Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// A node begins; the root node has an empty name.
    BeginNode(&'a [u8]),
    /// A node ends.
    EndNode,
    /// A property name and its uninterpreted binary value.
    Property { name: &'a [u8], value: &'a [u8] },
}

/// A structurally checked flattened device-tree blob.
pub struct DeviceTree<'a> {
    structure: &'a [u8],
    strings: &'a [u8],
}

/// A matching node in one immutable tree. The ordinal is in begin-node order.
#[derive(Debug, PartialEq, Eq)]
pub struct NodeMatch<'a> {
    /// Node name as stored in the blob, not a full path.
    pub name: &'a [u8],
    /// Zero-based begin-node ordinal, unique within this tree.
    pub ordinal: usize,
}

/// Result of a complete compatible-node scan.
#[derive(Debug, PartialEq, Eq)]
pub struct CompatibleMatches<'a> {
    /// Number of effectively enabled matching nodes.
    pub count: usize,
    /// Requested match in end-node order, if it exists.
    pub selected: Option<NodeMatch<'a>>,
}

#[derive(Clone, Copy)]
struct ScanNode<'a> {
    name: &'a [u8],
    ordinal: usize,
    enabled: bool,
    compatible_seen: bool,
    status_seen: bool,
    matched: bool,
}

fn compatible_contains(value: &[u8], wanted: &[u8]) -> Result<bool, Error> {
    if value.is_empty() || value.last() != Some(&0) { return Err(Error::InvalidProperty); }
    let mut matched = false;
    for item in value[..value.len() - 1].split(|byte| *byte == 0) {
        if item.is_empty() { return Err(Error::InvalidProperty); }
        matched |= item == wanted;
    }
    Ok(matched)
}

fn status_enabled(value: &[u8]) -> Result<bool, Error> {
    match value {
        b"okay\0" | b"ok\0" => Ok(true),
        b"disabled\0" | b"reserved\0" | b"fail\0" => Ok(false),
        _ if value.starts_with(b"fail-") && value.len() > 6
            && value.last() == Some(&0) && !value[..value.len() - 1].contains(&0) => Ok(false),
        _ => Err(Error::InvalidProperty),
    }
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, Error> {
    let bytes = data.get(at..at.checked_add(4).ok_or(Error::InvalidBounds)?)
        .ok_or(Error::InvalidBounds)?;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn range(start: usize, len: usize, limit: usize) -> Result<core::ops::Range<usize>, Error> {
    let end = start.checked_add(len).ok_or(Error::InvalidBounds)?;
    if end > limit { return Err(Error::InvalidBounds); }
    Ok(start..end)
}

impl<'a> DeviceTree<'a> {
    /// Check the header, reservation terminator, block layout and entire token stream.
    ///
    /// The declared total size is limited to 2 MiB; extra bytes in `data` are
    /// ignored. Reservation entries are bounds-checked but not applied to any
    /// allocator. Padding bytes are not required to be zero: QEMU-generated
    /// blobs can contain nonzero padding. Property semantics, duplicate names,
    /// phandles, address cells and bus translations are not validated here.
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        if data.len() < HEADER_SIZE { return Err(Error::InvalidBounds); }
        if u32_at(data, 0)? != 0xd00d_feed { return Err(Error::InvalidMagic); }
        let total = u32_at(data, 4)? as usize;
        if total < HEADER_SIZE || total > MAX_SIZE || total > data.len() { return Err(Error::InvalidBounds); }
        let struct_start = u32_at(data, 8)? as usize;
        let strings_start = u32_at(data, 12)? as usize;
        let reserve_start = u32_at(data, 16)? as usize;
        let version = u32_at(data, 20)?;
        let compatible = u32_at(data, 24)?;
        if version < 17 || compatible > 17 || compatible > version { return Err(Error::UnsupportedVersion); }
        let strings_len = u32_at(data, 32)? as usize;
        let struct_len = u32_at(data, 36)? as usize;
        let structure = range(struct_start, struct_len, total)?;
        let strings = range(strings_start, strings_len, total)?;
        if reserve_start < HEADER_SIZE || reserve_start % 8 != 0 || struct_start % 4 != 0
            || struct_len % 4 != 0 || struct_start < reserve_start || strings_start < structure.end {
            return Err(Error::InvalidLayout);
        }
        let mut position = reserve_start;
        loop {
            let entry = range(position, 16, struct_start).map_err(|_| Error::InvalidLayout)?;
            let bytes = &data[entry.clone()];
            position = entry.end;
            if bytes.iter().all(|b| *b == 0) { break; }
            let address = u64::from_be_bytes(bytes[..8].try_into().unwrap());
            let size = u64::from_be_bytes(bytes[8..].try_into().unwrap());
            if size == 0 || address.checked_add(size).is_none() { return Err(Error::InvalidLayout); }
        }
        let tree = Self { structure: &data[structure], strings: &data[strings] };
        let mut events = tree.events();
        while events.next()?.is_some() {}
        Ok(tree)
    }

    /// Traverse nodes and properties in their original order.
    pub fn events(&self) -> Events<'a> {
        Events { structure: self.structure, strings: self.strings, at: 0, depth: 0,
            children: 0, root_seen: false, root_closed: false, finished: false }
    }

    /// Find enabled nodes containing an exact compatible string.
    ///
    /// A missing status means enabled; a disabled ancestor disables its subtree.
    /// The whole tree is scanned before returning, and malformed or duplicate
    /// status/compatible properties anywhere cause an error. Matches are counted
    /// in end-node order, so `selection` can enumerate them without allocation.
    /// This does not resolve addresses, dependencies, overlays or device access.
    pub fn find_compatible(&self, wanted: &[u8], selection: usize) -> Result<CompatibleMatches<'a>, Error> {
        if wanted.is_empty() || wanted.contains(&0) { return Err(Error::InvalidQuery); }
        let empty = ScanNode { name: b"", ordinal: 0, enabled: true,
            compatible_seen: false, status_seen: false, matched: false };
        let mut stack = [empty; MAX_DEPTH];
        let mut depth = 0usize;
        let mut ordinal = 0usize;
        let mut result = CompatibleMatches { count: 0, selected: None };
        let mut events = self.events();
        while let Some(event) = events.next()? {
            match event {
                Event::BeginNode(name) => {
                    let enabled = depth == 0 || stack[depth - 1].enabled;
                    stack[depth] = ScanNode { name, ordinal, enabled, ..empty };
                    depth += 1;
                    ordinal += 1;
                }
                Event::Property { name, value } => {
                    let current = &mut stack[depth - 1];
                    if name == b"compatible" {
                        if current.compatible_seen { return Err(Error::InvalidProperty); }
                        current.compatible_seen = true;
                        current.matched = compatible_contains(value, wanted)?;
                    } else if name == b"status" {
                        if current.status_seen { return Err(Error::InvalidProperty); }
                        current.status_seen = true;
                        current.enabled &= status_enabled(value)?;
                    }
                }
                Event::EndNode => {
                    depth -= 1;
                    let node = stack[depth];
                    if node.enabled && node.matched {
                        if result.count == selection {
                            result.selected = Some(NodeMatch { name: node.name, ordinal: node.ordinal });
                        }
                        result.count += 1;
                    }
                }
            }
        }
        Ok(result)
    }
}

/// Streaming token traversal. Results are borrowed from the validated blob.
pub struct Events<'a> {
    structure: &'a [u8],
    strings: &'a [u8],
    at: usize,
    depth: usize,
    children: u64,
    root_seen: bool,
    root_closed: bool,
    finished: bool,
}

impl<'a> Events<'a> {
    fn word(&mut self) -> Result<u32, Error> {
        let value = u32_at(self.structure, self.at).map_err(|_| Error::InvalidStructure)?;
        self.at += 4;
        Ok(value)
    }

    fn take_padded(&mut self, length: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(length).ok_or(Error::InvalidStructure)?;
        let padded = end.checked_add(3).ok_or(Error::InvalidStructure)? & !3;
        let value = self.structure.get(self.at..end).ok_or(Error::InvalidStructure)?;
        self.structure.get(end..padded).ok_or(Error::InvalidStructure)?;
        self.at = padded;
        Ok(value)
    }

    /// Return the next node/property event, or `None` after the end token.
    pub fn next(&mut self) -> Result<Option<Event<'a>>, Error> {
        if self.finished { return Ok(None); }
        loop {
            match self.word()? {
                1 => {
                    if self.root_closed || (self.depth == 0 && self.root_seen) { return Err(Error::InvalidStructure); }
                    if self.depth == MAX_DEPTH { return Err(Error::DepthExceeded); }
                    let rest = self.structure.get(self.at..).ok_or(Error::InvalidStructure)?;
                    let length = rest.iter().position(|byte| *byte == 0).ok_or(Error::InvalidStructure)?;
                    let name = self.take_padded(length + 1)?;
                    let name = &name[..length];
                    if (self.depth == 0 && !name.is_empty()) || (self.depth != 0 && name.is_empty()) {
                        return Err(Error::InvalidStructure);
                    }
                    if self.depth > 0 { self.children |= 1u64 << (self.depth - 1); }
                    self.children &= !(1u64 << self.depth);
                    self.depth += 1;
                    self.root_seen = true;
                    return Ok(Some(Event::BeginNode(name)));
                }
                2 => {
                    if self.depth == 0 { return Err(Error::InvalidStructure); }
                    self.depth -= 1;
                    if self.depth == 0 { self.root_closed = true; }
                    return Ok(Some(Event::EndNode));
                }
                3 => {
                    if self.depth == 0 || self.children & (1u64 << (self.depth - 1)) != 0 {
                        return Err(Error::InvalidStructure);
                    }
                    let length = self.word()? as usize;
                    let offset = self.word()? as usize;
                    let rest = self.strings.get(offset..).ok_or(Error::InvalidStructure)?;
                    let end = rest.iter().position(|byte| *byte == 0).ok_or(Error::InvalidStructure)?;
                    if end == 0 { return Err(Error::InvalidStructure); }
                    let value = self.take_padded(length)?;
                    return Ok(Some(Event::Property { name: &rest[..end], value }));
                }
                4 => {},
                9 => {
                    if !self.root_closed || self.depth != 0 || self.at != self.structure.len() {
                        return Err(Error::InvalidStructure);
                    }
                    self.finished = true;
                    return Ok(None);
                }
                _ => return Err(Error::InvalidStructure),
            }
        }
    }
}
