// SPDX-License-Identifier: MIT OR Apache-2.0

//! Host-side checks for bitmap bounds, first-fit contiguous allocation, release
//! validation, reuse, and the invariant that rejected operations do not mutate bits.

#[path = "../kernel/src/filesystem/allocator.rs"]
mod allocator;

use allocator::BlockAllocator;

#[test]
fn first_fit_allocates_across_bytes_and_reuses_released_blocks() {
    let mut bits = [0xff, 0x07, 0x00, 0xa0];
    {
        let mut allocator = BlockAllocator::new(&mut bits, 21, 11).unwrap();
        assert_eq!(allocator.allocate(6), Ok(11));
        assert_eq!(allocator.allocate(4), Ok(17));
        assert_eq!(allocator.allocate(1), Err("No contiguous free blocks"));
        assert_eq!(allocator.release(12, 4), Ok(()));
        assert_eq!(allocator.allocate(3), Ok(12));
        assert_eq!(allocator.allocate(1), Ok(15));
    }
    assert_eq!(bits, [0xff, 0xff, 0x1f, 0xa0]);
}

#[test]
fn fragmentation_and_failure_do_not_mutate_bitmap() {
    let mut bits = [0xff, 0b0101_0111, 0xaa];
    let original = bits;
    {
        let mut allocator = BlockAllocator::new(&mut bits, 16, 11).unwrap();
        assert_eq!(allocator.allocate(2), Err("No contiguous free blocks"));
        assert_eq!(allocator.allocate(0), Err("Invalid allocation length"));
        assert_eq!(allocator.release(11, 2), Err("Release includes free blocks"));
        assert_eq!(allocator.release(10, 1), Err("Invalid release range"));
        assert_eq!(allocator.release(15, 2), Err("Invalid release range"));
        assert_eq!(allocator.release(u32::MAX, 2), Err("Invalid release range"));
        assert_eq!(allocator.release(11, 0), Err("Invalid release range"));
    }
    assert_eq!(bits, original);
}

#[test]
fn rejects_invalid_bitmap_and_unallocated_reserved_blocks() {
    let mut short = [0xff];
    assert!(matches!(BlockAllocator::new(&mut short, 9, 0), Err("Invalid allocation bitmap bounds")));
    assert!(matches!(BlockAllocator::new(&mut short, 0, 0), Err("Invalid allocation bitmap bounds")));
    assert!(matches!(BlockAllocator::new(&mut short, 8, 9), Err("Invalid allocation bitmap bounds")));
    let mut missing = [0xfe, 0xff];
    assert!(matches!(BlockAllocator::new(&mut missing, 16, 11), Err("Reserved block is unallocated")));
}

#[test]
fn release_rejects_double_free_and_keeps_adjacent_bits() {
    let mut bits = [0xff, 0xff, 0xff];
    {
        let mut allocator = BlockAllocator::new(&mut bits, 20, 11).unwrap();
        allocator.release(12, 3).unwrap();
        assert_eq!(allocator.release(12, 3), Err("Release includes free blocks"));
        assert_eq!(allocator.allocate(3), Ok(12));
    }
    assert_eq!(bits, [0xff, 0xff, 0xff]);
}

#[test]
fn allocator_respects_end_of_partial_bitmap_byte() {
    let mut bits = [0xff, 0x07, 0xa0];
    {
        let mut allocator = BlockAllocator::new(&mut bits, 19, 11).unwrap();
        assert_eq!(allocator.allocate(8), Ok(11));
        assert_eq!(allocator.allocate(1), Err("No contiguous free blocks"));
    }
    assert_eq!(bits, [0xff, 0xff, 0xa7]);
}
