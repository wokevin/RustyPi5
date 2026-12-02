// SPDX-License-Identifier: MIT OR Apache-2.0

//! In-memory bitmap operations for future filesystem allocation.

/// First-fit allocator over a borrowed bitmap; mutations are not persisted.
///
/// Blocks below `first_data` are reserved and must already be allocated.
pub(super) struct BlockAllocator<'a> {
    bitmap: &'a mut [u8],
    blocks: u32,
    first_data: u32,
}

impl<'a> BlockAllocator<'a> {
    /// Validate bitmap capacity and the reserved-block allocation invariant.
    pub(super) fn new(
        bitmap: &'a mut [u8],
        blocks: u32,
        first_data: u32,
    ) -> Result<Self, &'static str> {
        if blocks == 0 || first_data > blocks || (blocks as u64 + 7) / 8 > bitmap.len() as u64 {
            return Err("Invalid allocation bitmap bounds");
        }
        let allocator = Self {
            bitmap,
            blocks,
            first_data,
        };
        if (0..first_data).any(|block| !allocator.allocated(block)) {
            return Err("Reserved block is unallocated");
        }
        Ok(allocator)
    }

    fn allocated(&self, block: u32) -> bool {
        self.bitmap[(block / 8) as usize] & (1 << (block % 8)) != 0
    }

    fn set(&mut self, block: u32, allocated: bool) {
        let byte = &mut self.bitmap[(block / 8) as usize];
        let mask = 1 << (block % 8);
        if allocated {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }

    /// Mark the first contiguous run of `count` free data blocks and return its start.
    ///
    /// Invalid or unsatisfiable requests leave the bitmap unchanged.
    pub(super) fn allocate(&mut self, count: u32) -> Result<u32, &'static str> {
        if count == 0 {
            return Err("Invalid allocation length");
        }
        let mut start = self.first_data;
        let mut available = 0;
        for block in self.first_data..self.blocks {
            if self.allocated(block) {
                available = 0;
            } else {
                if available == 0 {
                    start = block;
                }
                available += 1;
                if available == count {
                    for block in start..start + count {
                        self.set(block, true);
                    }
                    return Ok(start);
                }
            }
        }
        Err("No contiguous free blocks")
    }

    /// Release an entirely allocated data range, leaving the bitmap unchanged on error.
    pub(super) fn release(&mut self, start: u32, count: u32) -> Result<(), &'static str> {
        let end = start.checked_add(count).ok_or("Invalid release range")?;
        if count == 0 || start < self.first_data || end > self.blocks {
            return Err("Invalid release range");
        }
        if (start..end).any(|block| !self.allocated(block)) {
            return Err("Release includes free blocks");
        }
        for block in start..end {
            self.set(block, false);
        }
        Ok(())
    }
}
