// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! Symmetric multiprocessing.

#[cfg(target_arch = "aarch64")]
#[path = "../_arch/aarch64/cpu/aarch64_smp.rs"]
mod arch_smp;

#[cfg(target_arch = "x86_64")]
#[path = "../_arch/x86_64/cpu/x86_64_smp.rs"]
mod arch_smp;

use crate::bsp;
use core::sync::atomic::{AtomicBool, Ordering};

//--------------------------------------------------------------------------------------------------
// Architectural Public Reexports
//--------------------------------------------------------------------------------------------------
pub use arch_smp::core_id;

#[cfg(target_arch = "aarch64")]
pub use arch_smp::{PsciConduit, PsciRelease, SpinTableRelease};

//--------------------------------------------------------------------------------------------------
// Public Definitions
//--------------------------------------------------------------------------------------------------

/// Errors that can occur while releasing a secondary core.
#[derive(Debug)]
pub enum SmpReleaseError {
    /// The underlying release mechanism reported failure.
    MechanismFailed(&'static str),

    /// The requested core ID is out of range for this board.
    InvalidCoreId,
}

/// Identifies a core using the representation selected by its BSP.
///
/// On AArch64 this is the masked `MPIDR_EL1` affinity required by PSCI and need
/// not be sequential. The x86 BSP uses a logical index and translates it to an
/// APIC hardware ID when sending startup or wakeup requests.
#[derive(Copy, Clone, Eq, PartialEq)]
pub struct CpuId(u64);

impl CpuId {
    /// Wrap a BSP-defined core identifier without validating it.
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Return the BSP-defined raw identifier.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Per-core state.
pub struct Cpu {
    id: CpuId,
    online: AtomicBool,
}

impl Cpu {
    /// Create an instance.
    ///
    /// `is_boot_core` marks the core that is already running at the time this array is
    /// initialized (it never goes through the release protocol).
    pub const fn new(id: CpuId, is_boot_core: bool) -> Self {
        Self {
            id,
            online: AtomicBool::new(is_boot_core),
        }
    }

    /// Return this core's id.
    pub const fn id(&self) -> CpuId {
        self.id
    }

    /// Return whether this core is known to be online.
    pub fn is_online(&self) -> bool {
        self.online.load(Ordering::Acquire)
    }

    /// Mark this core as online.
    ///
    /// Called exactly once by each secondary core, immediately after it starts executing Rust
    /// code at its designated entry point.
    pub fn mark_online(&self) {
        self.online.store(true, Ordering::Release);
    }
}

/// A pluggable mechanism for releasing secondary cores out of their reset/parked state.
///
/// Different boards (and even different firmware versions of the same board) use different
/// conventions for this. Two are implemented architecturally (see
/// `crate::_arch::aarch64::cpu::smp`):
///
/// - PSCI `CPU_ON` (the modern, DT/ACPI-standard mechanism).
/// - Spin-tables (the classic Raspberry Pi firmware mechanism).
///
/// The BSP selects which one applies to a given board.
pub trait SmpReleaseMethod {
    /// Release the core identified by `id` at `entry_point` using the provided stack reservation.
    /// AArch64 firmware receives a physical entry address; its startup assembly chooses the stack.
    ///
    /// # Safety
    ///
    /// - `entry_point` must identify valid, non-returning startup code for the release mechanism.
    /// - `stack_top` must point to the exclusive end of a stack region reserved solely for this
    ///   core; it must not overlap any other core's stack or memory region.
    unsafe fn release_core(
        &self,
        id: CpuId,
        entry_point: usize,
        stack_top: usize,
    ) -> Result<(), SmpReleaseError>;
}

//--------------------------------------------------------------------------------------------------
// Public Code
//--------------------------------------------------------------------------------------------------

/// Return the full, board-defined array of cores (boot core included).
///
/// The BSP is responsible for populating this with the correct topology/affinity values and for
/// marking exactly one entry as the boot core.
pub fn cores() -> &'static [Cpu] {
    bsp::cpu::cores()
}

/// Bring up every non-boot core known to this board.
///
/// For each core not already marked online, invokes the board's release method, then polls that
/// core's `online` flag with a bounded timeout. QEMU x86 panics on release or timeout failure;
/// other targets log the failure and continue with the core offline. A timed-out core may still
/// start later, so its reserved stack and entry point must remain valid.
///
/// Returns the number of cores that came online (not including the boot core).
///
/// # Safety
///
/// - `entry_point` must identify non-returning startup code in the address space required by
///   the release mechanism (a physical address for AArch64 firmware).
/// - `stack_top_for_core` must return a unique, valid, exclusive-end stack address for each core
///   id it is called with.
pub unsafe fn bring_up_all_cores(
    entry_point: usize,
    stack_top_for_core: impl Fn(CpuId) -> usize,
) -> usize {
    const POLL_ATTEMPTS: usize = 10_000_000;

    let method = bsp::cpu::smp_release_method();
    let mut brought_up = 0;

    for cpu in cores() {
        if cpu.is_online() {
            continue;
        }

        let stack_top = stack_top_for_core(cpu.id());

        if let Err(error) = method.release_core(cpu.id(), entry_point, stack_top) {
            #[cfg(feature = "bsp_qemu_x86")]
            panic!("CPU {} startup failed: {:?}", cpu.id().raw(), error);
            #[cfg(not(feature = "bsp_qemu_x86"))]
            {
                crate::warn!("CPU {} startup failed: {:?}", cpu.id().raw(), error);
                continue;
            }
        }

        for _ in 0..POLL_ATTEMPTS {
            if cpu.is_online() {
                break;
            }

            core::hint::spin_loop();
        }

        if cpu.is_online() {
            brought_up += 1;
        } else {
            #[cfg(feature = "bsp_qemu_x86")]
            panic!("CPU {} did not acknowledge startup", cpu.id().raw());
            #[cfg(not(feature = "bsp_qemu_x86"))]
            crate::warn!("CPU {} did not acknowledge startup", cpu.id().raw());
        }
    }

    brought_up
}

