// SPDX-License-Identifier: MIT OR Apache-2.0

//! Check that the ARM boot path retains QEMU's firmware device-tree argument.

#![feature(custom_test_frameworks)]
#![no_main]
#![no_std]
#![reexport_test_harness_main = "test_main"]
#![test_runner(libkernel::test_runner)]

use libkernel::{bsp, cpu, exception, memory};
use test_macros::kernel_test;

#[cfg(all(feature = "bsp_rpi3", feature = "qemu"))]
static SECONDARY_STACK_OK: [core::sync::atomic::AtomicBool; 3] = [
    core::sync::atomic::AtomicBool::new(false),
    core::sync::atomic::AtomicBool::new(false),
    core::sync::atomic::AtomicBool::new(false),
];

#[cfg(all(feature = "bsp_rpi3", feature = "qemu"))]
#[no_mangle]
unsafe extern "C" fn kernel_init_secondary() -> ! {
    use core::sync::atomic::Ordering;
    let id = cpu::smp::core_id();
    let index = id.raw() as usize - 1;
    let top = bsp::memory::secondary_core_stack_top_exclusive(id).as_usize();
    let sp: usize;
    core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags));
    SECONDARY_STACK_OK[index].store(sp > top - 128 * 1024 && sp <= top, Ordering::Release);
    for core in cpu::smp::cores() {
        if core.id() == id {
            core.mark_online();
            break;
        }
    }
    cpu::wait_forever()
}

#[no_mangle]
unsafe fn kernel_init() -> ! {
    memory::init();
    bsp::driver::qemu_bring_up_console();
    exception::handling_init();
    #[cfg(all(feature = "bsp_rpi3", feature = "qemu"))]
    bsp::cpu::init_smp_mailboxes().expect("Cannot map spin-table mailboxes");
    test_main();
    cpu::qemu_exit_success()
}

/// The tested QEMU raspi3b raw-image boot stub passes 0x100 in x0.
#[cfg(all(feature = "bsp_rpi3", feature = "qemu"))]
#[kernel_test]
fn boot_argument_matches_qemu_entry_register() {
    assert_eq!(cpu::firmware_boot_argument(), 0x100);
}

/// Exercise spin-table release and distinct secondary stacks on QEMU Pi 3.
/// Regression: release state written through an immutable static returned InvalidCoreId.
#[cfg(all(feature = "bsp_rpi3", feature = "qemu"))]
#[kernel_test]
fn secondary_cpus_start_on_their_own_stacks() {
    use core::sync::atomic::Ordering;
    extern "C" {
        fn _start_secondary();
    }
    let entry = memory::mmu::try_kernel_virt_addr_to_phys_addr(
        memory::Address::<memory::Virtual>::new(_start_secondary as usize),
    )
    .unwrap()
    .as_usize();
    let online = unsafe {
        cpu::smp::bring_up_all_cores(entry, |id| {
            bsp::memory::secondary_core_stack_top_exclusive(id).as_usize()
        })
    };
    assert_eq!(online, 3);
    for slot in &SECONDARY_STACK_OK {
        assert!(slot.load(Ordering::Acquire));
    }
}

/// The current stack is mapped above low memory and has an unmapped guard.
#[kernel_test]
fn boot_stack_is_above_low_memory_and_has_a_guard() {
    use libkernel::memory::mmu::try_kernel_virt_page_addr_to_phys_page_addr;
    let stack = bsp::memory::mmu::virt_boot_core_stack_region();
    let code = bsp::memory::mmu::virt_code_region();
    let start = stack.start_page_addr();
    let physical = try_kernel_virt_page_addr_to_phys_page_addr(start)
        .unwrap()
        .into_inner()
        .as_usize();
    let code_physical = try_kernel_virt_page_addr_to_phys_page_addr(code.start_page_addr())
        .unwrap()
        .into_inner()
        .as_usize();
    let code_virtual = code.start_page_addr().into_inner().as_usize();
    assert!(physical >= 0x80000);
    assert_eq!(
        physical - code_physical,
        start.into_inner().as_usize() - code_virtual
    );
    assert!(
        try_kernel_virt_page_addr_to_phys_page_addr(start.checked_offset(-1).unwrap()).is_err()
    );
    let sp: usize;
    unsafe {
        core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags));
    }
    assert!(
        sp > stack.start_addr().as_usize()
            && sp <= stack.end_exclusive_page_addr().into_inner().as_usize()
    );
}
