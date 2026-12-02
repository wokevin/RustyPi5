// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! BSP Processor code.

#[cfg(all(target_arch = "aarch64", feature = "bsp_rpi5"))]
use crate::cpu::smp::{PsciConduit, PsciRelease};

#[cfg(all(
    target_arch = "aarch64",
    any(feature = "bsp_rpi3", feature = "bsp_rpi4")
))]
use crate::cpu::smp::SpinTableRelease;

use crate::cpu::smp::{Cpu, CpuId, SmpReleaseMethod};

#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
use crate::memory::{mmu::MMIODescriptor, Address, Physical};
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
use core::{
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, Ordering},
};

//--------------------------------------------------------------------------------------------------
// Public Definitions
//--------------------------------------------------------------------------------------------------

/// Used by `arch` code to find the early boot core.
#[no_mangle]
#[link_section = ".text._start_arguments"]
pub static BOOT_CORE_ID: u64 = 0;

/// The maximum number of cores this board's static structures are sized for.
///
/// This is a compile-time ceiling used only for reserving stack memory in the linker script; it is
/// not an assumption about how many cores actually exist or respond at boot. All Raspberry Pi
/// models (3, 4, 5) to date have 4 cores in a single cluster, so a small ceiling above that is used
/// to leave headroom without wasting excessive memory.
pub const MAX_SUPPORTED_CORES: usize = 8;

/// Board-specific candidate affinities; these are not discovered from firmware.
/// BCM2712 identifies its four CPUs in Aff1; Pi 3/4 use Aff0.
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
pub static CORES: [Cpu; 4] = [
    Cpu::new(CpuId::new(0), true),
    Cpu::new(CpuId::new(1), false),
    Cpu::new(CpuId::new(2), false),
    Cpu::new(CpuId::new(3), false),
];

/// BCM2712 candidate CPU affinities from the board device tree.
#[cfg(feature = "bsp_rpi5")]
pub static CORES: [Cpu; 4] = [
    Cpu::new(CpuId::new(0), true),
    Cpu::new(CpuId::new(0x100), false),
    Cpu::new(CpuId::new(0x200), false),
    Cpu::new(CpuId::new(0x300), false),
];

/// Return the board's core table (boot core included).
pub fn cores() -> &'static [Cpu] {
    &CORES
}

//--------------------------------------------------------------------------------------------------
// Private Definitions
//--------------------------------------------------------------------------------------------------

/// Spin-table mailbox physical addresses indexed by Aff0, used by the classic
/// Pi 3/4 armstub and QEMU's Raspberry Pi direct-boot holding pen. They must be
/// mapped before access after the MMU is enabled.
///
/// # Resources
///
/// - <https://github.com/raspberrypi/tools/blob/master/armstubs/armstub8.S>
/// - <https://github.com/qemu/qemu/blob/master/hw/arm/raspi.c>
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
const SPIN_TABLE_MAILBOXES_PHYS: [Option<Address<Physical>>; 4] = [
    None,                                 // Core 0 (boot core) is never released via spin-table.
    Some(Address::<Physical>::new(0xE0)), // Core 1
    Some(Address::<Physical>::new(0xE8)), // Core 2
    Some(Address::<Physical>::new(0xF0)), // Core 3
];

/// Virtual (mapped) mailbox pointers, populated by `init_smp_mailboxes()` prior to any core
/// release attempt.
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
static mut SPIN_TABLE_MAILBOXES_VIRT: [Option<*mut u64>; 4] = [None, None, None, None];

#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
static mut SPIN_TABLE_RELEASE: MaybeUninit<SpinTableRelease> = MaybeUninit::uninit();

#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
static SPIN_TABLE_MAILBOXES_INIT_DONE: AtomicBool = AtomicBool::new(false);

/// BCM2712's reference device tree advertises SMC; actual firmware is not yet inspected.
#[cfg(feature = "bsp_rpi5")]
static PSCI_RELEASE: PsciRelease = PsciRelease::new(PsciConduit::Smc);

//--------------------------------------------------------------------------------------------------
// Public Code
//--------------------------------------------------------------------------------------------------

/// Map each spin-table mailbox's physical address into the kernel's virtual address space.
///
/// Must be called exactly once, after `memory::mmu::kernel_init_mmio_va_allocator()` has run and
/// before any call to `smp_release_method()` / `bring_up_all_cores()`.
///
/// # Safety
///
/// - Must only be called once, on the boot core, during single-core init.
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
pub unsafe fn init_smp_mailboxes() -> Result<(), &'static str> {
    use crate::memory::mmu::kernel_map_mmio;

    if SPIN_TABLE_MAILBOXES_INIT_DONE.load(Ordering::Relaxed) {
        return Err("SMP mailboxes already initialized");
    }

    for (i, phys) in SPIN_TABLE_MAILBOXES_PHYS.iter().enumerate() {
        if let Some(phys_addr) = phys {
            let mmio_descriptor = MMIODescriptor::new(*phys_addr, core::mem::size_of::<u64>());
            let virt_addr = kernel_map_mmio("SMP spin-table mailbox", &mmio_descriptor)?;

            SPIN_TABLE_MAILBOXES_VIRT[i] = Some(virt_addr.as_usize() as *mut u64);
        }
    }

    core::ptr::addr_of_mut!(SPIN_TABLE_RELEASE).write(MaybeUninit::new(SpinTableRelease::new(
        &SPIN_TABLE_MAILBOXES_VIRT,
    )));

    SPIN_TABLE_MAILBOXES_INIT_DONE.store(true, Ordering::Release);

    Ok(())
}

/// Return this board's secondary-core release mechanism.
///
/// # Safety
///
/// - On Pi 3/4 builds, `init_smp_mailboxes()` must have been called first.
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
pub unsafe fn smp_release_method() -> &'static dyn SmpReleaseMethod {
    &*SPIN_TABLE_RELEASE.as_ptr()
}

/// Return this board's secondary-core release mechanism.
#[cfg(feature = "bsp_rpi5")]
pub fn smp_release_method() -> &'static dyn SmpReleaseMethod {
    &PSCI_RELEASE
}
