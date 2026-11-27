// SPDX-License-Identifier: MIT OR Apache-2.0

//! Check that the ARM boot path retains QEMU's firmware device-tree argument.

#![feature(custom_test_frameworks)]
#![no_main]
#![no_std]
#![reexport_test_harness_main = "test_main"]
#![test_runner(libkernel::test_runner)]

use libkernel::{bsp, cpu, exception, memory};
use test_macros::kernel_test;

#[no_mangle]
unsafe fn kernel_init() -> ! {
    memory::init();
    bsp::driver::qemu_bring_up_console();
    exception::handling_init();
    test_main();
    cpu::qemu_exit_success()
}

/// The tested QEMU raspi3b raw-image boot stub passes 0x100 in x0.
#[cfg(all(feature = "bsp_rpi3", feature = "qemu"))]
#[kernel_test]
fn boot_argument_matches_qemu_entry_register() {
    assert_eq!(cpu::firmware_boot_argument(), 0x100);
}
