// SPDX-License-Identifier: MIT OR Apache-2.0

//! Architectural interrupt masking.
//!
//! QEMU x86 uses the CPU interrupt flag. Other x86 configurations currently
//! use a single simulated atomic flag; it is not per-core hardware masking and
//! cannot protect code from real interrupts or concurrent CPUs.

#[cfg(feature = "bsp_qemu_x86")]
use core::arch::asm;
#[cfg(not(feature = "bsp_qemu_x86"))]
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(not(feature = "bsp_qemu_x86"))]
static IRQ_MASKED: AtomicBool = AtomicBool::new(false);

/// Report whether interrupts are masked, or the simulated state off QEMU.
#[inline(always)]
pub fn is_local_irq_masked() -> bool {
    #[cfg(feature = "bsp_qemu_x86")]
    {
        let flags: u64;
        unsafe {
            asm!(
                "pushfq",
                "pop {}",
                out(reg) flags,
                options(preserves_flags),
            );
        }
        flags & (1 << 9) == 0
    }

    #[cfg(not(feature = "bsp_qemu_x86"))]
    {
        IRQ_MASKED.load(Ordering::Relaxed)
    }
}

/// Unmask interrupts on QEMU's current CPU; update the simulated state elsewhere.
#[inline(always)]
pub fn local_irq_unmask() {
    #[cfg(feature = "bsp_qemu_x86")]
    unsafe {
        asm!("sti", options(nostack));
    }

    #[cfg(not(feature = "bsp_qemu_x86"))]
    IRQ_MASKED.store(false, Ordering::Relaxed);
}

/// Mask interrupts on QEMU's current CPU; update the simulated state elsewhere.
#[inline(always)]
pub fn local_irq_mask() {
    #[cfg(feature = "bsp_qemu_x86")]
    unsafe {
        asm!("cli", options(nostack));
    }

    #[cfg(not(feature = "bsp_qemu_x86"))]
    IRQ_MASKED.store(true, Ordering::Relaxed);
}

/// Mask interrupts and return zero if previously unmasked, nonzero if masked.
#[inline(always)]
pub fn local_irq_mask_save() -> u64 {
    #[cfg(feature = "bsp_qemu_x86")]
    {
        let flags: u64;
        unsafe {
            asm!(
                "pushfq",
                "pop {}",
                "cli",
                out(reg) flags,
            );
        }
        u64::from(flags & (1 << 9) == 0)
    }

    #[cfg(not(feature = "bsp_qemu_x86"))]
    {
        let saved = IRQ_MASKED.load(Ordering::Relaxed) as u64;
        local_irq_mask();
        saved
    }
}

/// Restore the state returned by `local_irq_mask_save` on the same CPU.
#[inline(always)]
pub fn local_irq_restore(saved: u64) {
    if saved == 0 {
        local_irq_unmask();
    } else {
        local_irq_mask();
    }
}

/// Print the current hardware or simulated interrupt mask state.
pub fn print_state() {
    crate::info!(
        "      IRQ:    {}",
        if is_local_irq_masked() {
            "Masked"
        } else {
            "Unmasked"
        }
    );
}
