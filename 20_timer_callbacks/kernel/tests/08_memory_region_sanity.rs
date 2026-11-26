// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2026 RustyPi5 contributors

//! Memory region intersection tests.

#![feature(custom_test_frameworks)]
#![feature(step_trait)]
#![no_main]
#![no_std]
#![reexport_test_harness_main = "test_main"]
#![test_runner(libkernel::test_runner)]

use core::{iter::Step, num::NonZeroUsize};
use libkernel::{
    bsp, cpu, exception, memory,
    memory::{
        mmu::{MemoryRegion, PageAddress},
        Virtual,
    },
};
use test_macros::kernel_test;

#[no_mangle]
unsafe fn kernel_init() -> ! {
    memory::init();
    bsp::driver::qemu_bring_up_console();
    exception::handling_init();
    test_main();
    cpu::qemu_exit_success()
}

/// Check empty, adjacent, equal, partial and contained regions in both orders.
#[kernel_test]
fn overlap_matches_page_intersection() {
    let page =
        |index: usize| PageAddress::<Virtual>::from(index * bsp::memory::mmu::KernelGranule::SIZE);
    for start in 0..=4 {
        for end in start..=4 {
            let left = MemoryRegion::new(page(start), page(end));
            for other_start in 0..=4 {
                for other_end in other_start..=4 {
                    let right = MemoryRegion::new(page(other_start), page(other_end));
                    let expected = (0..4).any(|p| {
                        (start..end).contains(&p) && (other_start..other_end).contains(&p)
                    });
                    assert_eq!(left.overlaps(&right), expected);
                    assert_eq!(right.overlaps(&left), expected);
                }
            }
        }
    }

    let end = PageAddress::<Virtual>::MAX;
    let last = end.checked_offset(-1).unwrap();
    let high = MemoryRegion::new(last, end);
    let empty = MemoryRegion::new(end, end);
    assert!(high.overlaps(&high));
    assert!(!high.overlaps(&empty));
    assert!(!empty.overlaps(&high));
}

/// Oversized page counts must fail without wrapping or changing the region.
#[kernel_test]
fn oversized_steps_and_allocations_fail() {
    let zero = PageAddress::<Virtual>::from(0);
    let max = PageAddress::<Virtual>::MAX;
    let excessive = (isize::MAX as usize) + 1;
    assert_eq!(PageAddress::forward_checked(zero, excessive), None);
    assert_eq!(PageAddress::backward_checked(max, excessive), None);
    assert_eq!(PageAddress::forward_checked(max, 1), None);
    assert_eq!(PageAddress::backward_checked(zero, 1), None);

    let mut region = MemoryRegion::new(zero, max);
    let original = region;
    assert!(region
        .take_first_n_pages(NonZeroUsize::new(excessive).unwrap())
        .is_err());
    assert_eq!(region, original);
}
