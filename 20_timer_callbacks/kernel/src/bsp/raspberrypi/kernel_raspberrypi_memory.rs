// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! BSP Memory Management.
//!
//! The physical memory layout.
//!
//! The Raspberry's firmware copies the kernel binary to 0x8_0000. Kernel stacks are reserved
//! after the image rather than using the firmware-reserved memory below that address.
//!
//! +---------------------------------------+
//! |                                       | code_start @ 0x8_0000
//! | .text                                 |
//! | .rodata                               |
//! | .got                                  |
//! | .kernel_symbols                       |
//! |                                       |
//! +---------------------------------------+
//! |                                       | data_start == code_end_exclusive
//! | .data                                 |
//! | .bss                                  |
//! |                                       |
//! +---------------------------------------+
//! |                                       | heap_start == data_end_exclusive
//! | .heap                                 |
//! |                                       |
//! +---------------------------------------+
//! |                                       | heap_end_exclusive
//! | Secondary core stacks                 |
//! | Reserved guard page                   |
//! | Boot core stack                       |
//! +---------------------------------------+
//!
//! The virtual memory layout is as follows:
//!
//! +---------------------------------------+
//! |                                       | code_start @ __kernel_virt_start_addr
//! | .text                                 |
//! | .rodata                               |
//! | .got                                  |
//! | .kernel_symbols                       |
//! |                                       |
//! +---------------------------------------+
//! |                                       | data_start == code_end_exclusive
//! | .data                                 |
//! | .bss                                  |
//! |                                       |
//! +---------------------------------------+
//! |                                       | heap_start == data_end_exclusive
//! | .heap                                 |
//! |                                       |
//! +---------------------------------------+
//! | Secondary core stacks                 |
//! | Unmapped guard page                   |
//! | Boot core stack                       |
//! +---------------------------------------+
//! | VA region for MMIO remapping          |
//! +---------------------------------------+
#[path = "memory/raspberrypi_bsp_mmu.rs"]
pub mod mmu;

use crate::memory::{mmu::PageAddress, Address, Physical, Virtual};
use core::cell::UnsafeCell;

//--------------------------------------------------------------------------------------------------
// Private Definitions
//--------------------------------------------------------------------------------------------------

// Symbols from the linker script.
extern "Rust" {
    static __code_start: UnsafeCell<()>;
    static __code_end_exclusive: UnsafeCell<()>;

    static __data_start: UnsafeCell<()>;
    static __data_end_exclusive: UnsafeCell<()>;

    static __heap_start: UnsafeCell<()>;
    static __heap_end_exclusive: UnsafeCell<()>;

    static __secondary_core_stacks_start: UnsafeCell<()>;
    static __secondary_core_stacks_end_exclusive: UnsafeCell<()>;

    static __mmio_remap_start: UnsafeCell<()>;
    static __mmio_remap_end_exclusive: UnsafeCell<()>;

    static __boot_core_stack_start: UnsafeCell<()>;
    static __boot_core_stack_end_exclusive: UnsafeCell<()>;
}

//--------------------------------------------------------------------------------------------------
// Public Definitions
//--------------------------------------------------------------------------------------------------

/// The board's physical memory map.
#[rustfmt::skip]
pub(super) mod map {
    use super::*;

    /// Physical devices.
    #[cfg(feature = "bsp_rpi3")]
    pub mod mmio {
        use super::*;

        pub const PERIPHERAL_IC_START: Address<Physical> = Address::new(0x3F00_B200);
        pub const PERIPHERAL_IC_SIZE:  usize             =              0x24;

        pub const GPIO_START:          Address<Physical> = Address::new(0x3F20_0000);
        pub const GPIO_SIZE:           usize             =              0xA0;

        pub const PL011_UART_START:    Address<Physical> = Address::new(0x3F20_1000);
        pub const PL011_UART_SIZE:     usize             =              0x48;

        pub const LOCAL_IC_START:      Address<Physical> = Address::new(0x4000_0000);
        pub const LOCAL_IC_SIZE:       usize             =              0x100;

        /// DWC2 USB On-The-Go controller (BCM2835/2836/2837 "synopsys,dwc2").
        pub const USB_START:           Address<Physical> = Address::new(0x3F98_0000);
        pub const USB_SIZE:            usize             =              0x1_0000;

        pub const END:                 Address<Physical> = Address::new(0x4001_0000);
    }

    /// Physical devices.
    #[cfg(feature = "bsp_rpi4")]
    pub mod mmio {
        use super::*;

        pub const GPIO_START:       Address<Physical> = Address::new(0xFE20_0000);
        pub const GPIO_SIZE:        usize             =              0xA0;

        pub const PL011_UART_START: Address<Physical> = Address::new(0xFE20_1000);
        pub const PL011_UART_SIZE:  usize             =              0x48;

        pub const GICD_START:       Address<Physical> = Address::new(0xFF84_1000);
        pub const GICD_SIZE:        usize             =              0x824;

        pub const GICC_START:       Address<Physical> = Address::new(0xFF84_2000);
        pub const GICC_SIZE:        usize             =              0x14;

        pub const END:              Address<Physical> = Address::new(0xFF85_0000);
    }

    /// BCM2712 (Pi 5) on-SoC debug UART and GIC-400.
    /// Addresses follow the Raspberry Pi Linux bcm2712 device tree's SoC ranges.
    #[cfg(feature = "bsp_rpi5")]
    pub mod mmio {
        use super::*;

        pub const PL011_UART_START:    Address<Physical> = Address::new(0x10_7D00_1000);
        pub const PL011_UART_SIZE:     usize             =              0x200;

        pub const GICD_START:          Address<Physical> = Address::new(0x10_7FFF_9000);
        pub const GICD_SIZE:           usize             =              0x1000;

        pub const GICC_START:          Address<Physical> = Address::new(0x10_7FFF_A000);
        pub const GICC_SIZE:           usize             =              0x1000;

        pub const END:                 Address<Physical> = Address::new(0x1F_0010_0000);
    }

    pub const END: Address<Physical> = mmio::END;
}

//--------------------------------------------------------------------------------------------------
// Private Code
//--------------------------------------------------------------------------------------------------

/// Start page address of the code segment.
///
/// # Safety
///
/// - Value is provided by the linker script and must be trusted as-is.
#[inline(always)]
fn virt_code_start() -> PageAddress<Virtual> {
    PageAddress::from(unsafe { __code_start.get() as usize })
}

/// Size of the code segment.
///
/// # Safety
///
/// - Value is provided by the linker script and must be trusted as-is.
#[inline(always)]
fn code_size() -> usize {
    unsafe { (__code_end_exclusive.get() as usize) - (__code_start.get() as usize) }
}

/// Start page address of the data segment.
#[inline(always)]
fn virt_data_start() -> PageAddress<Virtual> {
    PageAddress::from(unsafe { __data_start.get() as usize })
}

/// Size of the data segment.
///
/// # Safety
///
/// - Value is provided by the linker script and must be trusted as-is.
#[inline(always)]
fn data_size() -> usize {
    unsafe { (__data_end_exclusive.get() as usize) - (__data_start.get() as usize) }
}

/// Start page address of the heap segment.
#[inline(always)]
fn virt_heap_start() -> PageAddress<Virtual> {
    PageAddress::from(unsafe { __heap_start.get() as usize })
}

/// Size of the heap segment.
///
/// # Safety
///
/// - Value is provided by the linker script and must be trusted as-is.
#[inline(always)]
fn heap_size() -> usize {
    unsafe { (__heap_end_exclusive.get() as usize) - (__heap_start.get() as usize) }
}

/// Start page address of the secondary-core stacks region.
#[inline(always)]
fn virt_secondary_core_stacks_start() -> PageAddress<Virtual> {
    PageAddress::from(unsafe { __secondary_core_stacks_start.get() as usize })
}

/// Size of the secondary-core stacks region.
///
/// # Safety
///
/// - Value is provided by the linker script and must be trusted as-is.
#[inline(always)]
fn secondary_core_stacks_size() -> usize {
    unsafe {
        (__secondary_core_stacks_end_exclusive.get() as usize)
            - (__secondary_core_stacks_start.get() as usize)
    }
}

/// Size of a single secondary core's reserved stack.
///
/// # Safety
///
/// - Must stay in sync with `SECONDARY_CORE_STACK_SIZE` in `kernel.ld`.
const SECONDARY_CORE_STACK_SIZE: usize = 128 * 1024;

/// Start page address of the MMIO remap reservation.
///
/// # Safety
///
/// - Value is provided by the linker script and must be trusted as-is.
#[inline(always)]
fn virt_mmio_remap_start() -> PageAddress<Virtual> {
    PageAddress::from(unsafe { __mmio_remap_start.get() as usize })
}

/// Size of the MMIO remap reservation.
///
/// # Safety
///
/// - Value is provided by the linker script and must be trusted as-is.
#[inline(always)]
fn mmio_remap_size() -> usize {
    unsafe { (__mmio_remap_end_exclusive.get() as usize) - (__mmio_remap_start.get() as usize) }
}

/// Start page address of the boot core's stack.
#[inline(always)]
fn virt_boot_core_stack_start() -> PageAddress<Virtual> {
    PageAddress::from(unsafe { __boot_core_stack_start.get() as usize })
}

/// Size of the boot core's stack.
#[inline(always)]
fn boot_core_stack_size() -> usize {
    unsafe {
        (__boot_core_stack_end_exclusive.get() as usize) - (__boot_core_stack_start.get() as usize)
    }
}

//--------------------------------------------------------------------------------------------------
// Public Code
//--------------------------------------------------------------------------------------------------

/// Exclusive end address of the physical address space.
#[inline(always)]
pub fn phys_addr_space_end_exclusive_addr() -> PageAddress<Physical> {
    PageAddress::from(map::END)
}

/// Return the exclusive-end stack address (i.e., the initial stack pointer value) for the given
/// secondary core.
///
/// `id` must not be the boot core's id. Core 0 (the boot core) uses a separate, dedicated stack
/// region and must not call this function.
///
/// # Panics
///
/// - Panics if `id` is out of range for the reserved secondary-core stacks region.
#[inline(always)]
pub fn secondary_core_stack_top_exclusive(id: crate::cpu::smp::CpuId) -> Address<Virtual> {
    let raw = id.raw();
    #[cfg(feature = "bsp_rpi5")]
    let core = {
        assert!(raw & !0xff00 == 0, "Unsupported Pi 5 affinity");
        raw >> 8
    };
    #[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
    let core = raw;

    assert!((1..=3).contains(&core), "Invalid secondary core affinity");

    let index = (core - 1) as usize;
    let offset = (index + 1) * SECONDARY_CORE_STACK_SIZE;

    assert!(
        offset <= secondary_core_stacks_size(),
        "core id out of range for reserved secondary core stacks"
    );

    virt_secondary_core_stacks_start().into_inner() + offset
}
