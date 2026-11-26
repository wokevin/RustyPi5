// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2020-2023 Andre Richter <andre.o.richter@gmail.com>

//! IRQ handling sanity tests.

#![feature(custom_test_frameworks)]
#![no_main]
#![no_std]
#![reexport_test_harness_main = "test_main"]
#![test_runner(libkernel::test_runner)]

use libkernel::{
    bsp, cpu, exception, memory,
    synchronization::{interface::ReadWriteEx, InitStateLock},
};
use test_macros::kernel_test;

#[no_mangle]
unsafe fn kernel_init() -> ! {
    memory::init();
    bsp::driver::qemu_bring_up_console();

    exception::handling_init();
    exception::asynchronous::local_irq_unmask();

    test_main();

    cpu::qemu_exit_success()
}

/// Check that a masked closure and initialization lock preserve the prior IRQ state.
#[kernel_test]
fn masked_init_lock_restores_irq_state() {
    let lock = InitStateLock::new(0);
    assert!(!exception::asynchronous::is_local_irq_masked());
    exception::asynchronous::exec_with_irq_masked(|| {
        assert!(exception::asynchronous::is_local_irq_masked());
        lock.write(|value| *value = 42);
        exception::asynchronous::exec_with_irq_masked(|| {
            assert!(exception::asynchronous::is_local_irq_masked());
        });
        assert!(exception::asynchronous::is_local_irq_masked());
    });
    assert!(!exception::asynchronous::is_local_irq_masked());
    assert_eq!(lock.read(|value| *value), 42);
}

/// Check that IRQ masking works.
#[kernel_test]
fn local_irq_mask_works() {
    assert!(!exception::asynchronous::is_local_irq_masked());

    exception::asynchronous::local_irq_mask();
    assert!(exception::asynchronous::is_local_irq_masked());

    exception::asynchronous::local_irq_unmask();
}

/// Check that IRQ unmasking works.
#[kernel_test]
fn local_irq_unmask_works() {
    exception::asynchronous::local_irq_mask();
    assert!(exception::asynchronous::is_local_irq_masked());

    exception::asynchronous::local_irq_unmask();
    assert!(!exception::asynchronous::is_local_irq_masked());
}

/// Check nested mask saves restore both masked and unmasked states.
#[kernel_test]
fn local_irq_mask_save_works() {
    assert!(!exception::asynchronous::is_local_irq_masked());

    let first = exception::asynchronous::local_irq_mask_save();
    assert!(exception::asynchronous::is_local_irq_masked());

    let second = exception::asynchronous::local_irq_mask_save();
    assert_ne!(first, second);
    exception::asynchronous::local_irq_restore(second);
    assert!(exception::asynchronous::is_local_irq_masked());

    exception::asynchronous::local_irq_restore(first);
    assert!(!exception::asynchronous::is_local_irq_masked());
}
