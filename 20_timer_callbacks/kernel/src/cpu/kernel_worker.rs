// SPDX-License-Identifier: MIT OR Apache-2.0

//! Deferred work executed exclusively by logical CPU 0.

use super::work_queue::{Work, WorkQueue};
use crate::{
    bsp,
    exception::asynchronous,
    synchronization::{interface::Mutex, SpinLock},
};
use core::{
    arch::asm,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

static QUEUE: SpinLock<WorkQueue<64>> = SpinLock::new(WorkQueue::new());
static READY: AtomicBool = AtomicBool::new(false);
static WAKE_INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static COMPLETED: AtomicU64 = AtomicU64::new(0);
static SLEEPING: AtomicBool = AtomicBool::new(false);
static POWER_OFF_FAILED: AtomicBool = AtomicBool::new(false);

/// Report whether the platform returned from its power-off request.
pub fn power_off_failed() -> bool {
    POWER_OFF_FAILED.swap(false, Ordering::AcqRel)
}

/// Initialize the worker on CPU 0 with local interrupts masked.
pub fn init() -> Result<(), &'static str> {
    if bsp::cpu::current_core_id().raw() != 0 {
        return Err("Kernel worker must be initialized on CPU 0");
    }
    if !asynchronous::is_local_irq_masked() {
        return Err("Kernel worker initialization requires masked interrupts");
    }
    if READY.load(Ordering::Acquire) {
        return Err("Kernel worker already initialized");
    }

    bsp::apic::init_kernel_worker()?;
    READY.store(true, Ordering::Release);
    Ok(())
}

/// Enqueue work and notify CPU 0; reject requests when uninitialized or full.
///
/// Panics if the notification fails after the item was accepted, since silently
/// losing the wakeup would leave accepted work stranded.
pub fn submit(work: Work) -> Result<(), &'static str> {
    if !READY.load(Ordering::Acquire) {
        return Err("Kernel worker is not initialized");
    }

    let target = bsp::cpu::hardware_id_for(super::smp::CpuId::new(0))
        .ok_or("Kernel CPU has no hardware APIC ID")?;

    if let Err(message) = QUEUE.lock(|queue| queue.push(work)) {
        crate::warn!("{}", message);
        return Err(message);
    }

    if let Err(message) = bsp::apic::notify_kernel(target) {
        panic!("Kernel work accepted but notification failed: {}", message);
    }

    Ok(())
}

/// Record and acknowledge a kernel-worker wakeup interrupt.
pub fn handle_wakeup() {
    WAKE_INTERRUPTS.fetch_add(1, Ordering::Release);
    bsp::apic::end_of_interrupt();
}

fn process(work: Work) {
    match work {
        Work::Probe {
            source_cpu,
            sequence,
        } => {
            assert_eq!(bsp::cpu::current_core_id().raw(), 0);
            crate::info!(
                "Kernel worker: CPU {} probe {} processed on CPU 0; wake IRQs={}",
                source_cpu,
                sequence,
                WAKE_INTERRUPTS.load(Ordering::Acquire),
            );
            COMPLETED.store(sequence, Ordering::Release);
        }
        Work::PowerOff => unreachable!("Power-off requires the network owner"),
    }
}

/// Boot acceptance check on the selected shell CPU, before entering ring 3.
pub fn verify_cross_core() -> Result<(), &'static str> {
    let source_cpu = bsp::cpu::current_core_id().raw() as usize;
    if source_cpu == 0 {
        return Err("Cross-core probe requires a secondary CPU");
    }
    for sequence in 1..=16 {
        wait_until(|| SLEEPING.load(Ordering::Acquire))?;
        let interrupts = WAKE_INTERRUPTS.load(Ordering::Acquire);
        submit(Work::Probe {
            source_cpu,
            sequence,
        })?;
        wait_until(|| {
            COMPLETED.load(Ordering::Acquire) == sequence
                && WAKE_INTERRUPTS.load(Ordering::Acquire) > interrupts
        })?;
    }
    wait_until(|| SLEEPING.load(Ordering::Acquire))?;
    crate::info!("Kernel worker verification: 16 cross-core completions and wake IRQs PASS");
    Ok(())
}

fn wait_until(ready: impl Fn() -> bool) -> Result<(), &'static str> {
    for _ in 0..50_000_000 {
        if ready() {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("Kernel worker wakeup/completion timed out")
}

fn verify_irq_restore() {
    assert!(asynchronous::is_local_irq_masked());
    let masked = asynchronous::local_irq_mask_save();
    asynchronous::local_irq_restore(masked);
    assert!(asynchronous::is_local_irq_masked());
    asynchronous::local_irq_unmask();
    assert!(!asynchronous::is_local_irq_masked());
    let enabled = asynchronous::local_irq_mask_save();
    assert!(asynchronous::is_local_irq_masked());
    let nested = asynchronous::local_irq_mask_save();
    asynchronous::local_irq_restore(nested);
    assert!(asynchronous::is_local_irq_masked());
    asynchronous::local_irq_restore(enabled);
    assert!(!asynchronous::is_local_irq_masked());
    asynchronous::local_irq_mask();
    crate::info!("Hardware IRQ mask/restore verification PASS on CPU 0");
}

fn qemu_pc_power_off() -> Result<(), &'static str> {
    unsafe fn pci_read(offset: u32) -> u32 {
        let value: u32;
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") 0x8000_0b00u32 | offset,
            options(nomem, nostack, preserves_flags));
        asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value,
            options(nomem, nostack, preserves_flags));
        value
    }
    unsafe {
        if pci_read(0) != 0x7113_8086 || pci_read(0x80) & 1 == 0 {
            return Err("QEMU PIIX4 power management is unavailable");
        }
        let base = pci_read(0x40) & 0xffc0;
        if base == 0 || base > 0xfff8 {
            return Err("Invalid QEMU PIIX4 power register");
        }
        let port = (base + 4) as u16;
        let control: u16;
        asm!("in ax, dx", in("dx") port, out("ax") control,
            options(nomem, nostack, preserves_flags));
        let s5 = (control & !0x3c00) | 0x2000;
        asm!("out dx, ax", in("dx") port, in("ax") s5,
            options(nomem, nostack, preserves_flags));
    }
    Err("QEMU power-off returned")
}

/// Run CPU 0's work and network-poll loop, sleeping when both are idle.
///
/// Requires prior worker initialization and never returns.
pub fn run(mut network: Option<crate::network::Runtime>) -> ! {
    assert_eq!(bsp::cpu::current_core_id().raw(), 0);
    assert!(READY.load(Ordering::Acquire));
    verify_irq_restore();
    if let Some(service) = network.as_ref() {
        service.start_timer();
    }

    loop {
        asynchronous::local_irq_mask();
        let work = QUEUE.lock(|queue| queue.pop());
        let poll_network = crate::network::take_poll_due();

        if work.is_some() || poll_network {
            asynchronous::local_irq_unmask();
            if let Some(work) = work {
                if work == Work::PowerOff {
                    drop(network.take());
                    crate::info!("Storage flushed; network stopped; requesting QEMU power-off");
                    if let Err(error) = qemu_pc_power_off() {
                        crate::warn!("{}", error);
                    }
                    POWER_OFF_FAILED.store(true, Ordering::Release);
                } else {
                    process(work);
                }
            }
            if poll_network {
                let finished = network.as_mut().map_or(false, |service| service.poll());
                if finished {
                    network = None;
                }
            }
        } else {
            SLEEPING.store(true, Ordering::Release);
            // Keep the empty check and sleep free of an enabled-interrupt gap.
            unsafe {
                asm!("sti", "hlt", options(nostack));
            }
            SLEEPING.store(false, Ordering::Release);
        }
    }
}
