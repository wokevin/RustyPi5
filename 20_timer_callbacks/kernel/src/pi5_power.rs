// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pi 5 firmware-mediated system power-off.

use core::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(feature = "pi5_nvme_root"))]
use libkernel::console;
use libkernel::{cpu, device_tree::DeviceTree, memory};

static AVAILABLE: AtomicBool = AtomicBool::new(false);
#[cfg(not(feature = "pi5_nvme_root"))]
static DEVICES_QUIESCED: AtomicBool = AtomicBool::new(false);

const PSCI_VERSION: u64 = 0x8400_0000;
const PSCI_SYSTEM_OFF: u64 = 0x8400_0008;
const PSCI_FEATURES: u64 = 0x8400_000a;

unsafe fn call(function: u64, argument: u64) -> i32 {
    let result: u64;
    core::arch::asm!(
        "smc #0",
        inout("x0") function => result,
        inout("x1") argument => _,
        lateout("x2") _,
        lateout("x3") _,
        options(nostack)
    );
    result as u32 as i32
}

/// Check the live firmware tree and PSCI implementation before offering shutdown.
///
/// The bootloader must provide an immutable, readable device tree in RAM. The
/// tree and firmware are not authenticated by this check.
pub unsafe fn discover() -> Result<(), &'static str> {
    let physical = cpu::firmware_boot_argument();
    let size = cpu::firmware_boot_argument_size();
    if physical == 0 || size < 40 || size > libkernel::device_tree::MAX_SIZE as u64 {
        return Err("Pi 5 firmware device tree is unavailable");
    }
    let address = memory::mmu::kernel_map_readonly_ram(
        "Pi 5 power firmware DTB",
        memory::Address::<memory::Physical>::new(physical as usize),
        size as usize,
    )?;
    let bytes = core::slice::from_raw_parts(address.as_usize() as *const u8, size as usize);
    let tree = DeviceTree::parse(bytes).map_err(|_| "Invalid firmware device tree")?;
    if !tree
        .has_pi5_psci_smc()
        .map_err(|_| "Invalid Pi 5 PSCI firmware node")?
    {
        return Err("Firmware tree does not advertise a Pi 5 PSCI SMC interface");
    }
    let version = call(PSCI_VERSION, 0);
    if version < 2 {
        return Err("Firmware does not provide PSCI 0.2 or newer");
    }
    if version >= 0x1_0000 && call(PSCI_FEATURES, PSCI_SYSTEM_OFF) < 0 {
        return Err("Firmware does not support PSCI system off");
    }
    AVAILABLE.store(true, Ordering::Release);
    Ok(())
}

pub fn available() -> bool {
    AVAILABLE.load(Ordering::Acquire)
}

/// Request firmware system-off after all owned devices and writes are quiescent.
///
/// # Safety
///
/// `discover` must have succeeded for this boot. The caller must stop new I/O,
/// flush storage, stop owned DMA devices, and ensure other CPUs cannot start work.
/// A successful firmware call does not return.
pub unsafe fn power_off() -> Result<(), &'static str> {
    if !available() {
        return Err("Pi 5 firmware shutdown is unavailable");
    }
    core::arch::asm!("dsb sy", options(nostack, preserves_flags));
    call(PSCI_SYSTEM_OFF, 0);
    Err("PSCI system-off returned; system may still be powered")
}

#[cfg(not(feature = "pi5_nvme_root"))]
pub fn set_devices_quiesced(quiesced: bool) {
    DEVICES_QUIESCED.store(quiesced, Ordering::Release);
}

/// Provide shutdown on Pi serial builds without a mounted root session.
#[cfg(not(feature = "pi5_nvme_root"))]
pub fn serial_console() -> ! {
    let console = console::console();
    libkernel::info!("Pi 5 serial console: type shutdown to power off");
    loop {
        console.clear_rx();
        let mut input = [0u8; 16];
        let mut length = 0;
        let mut invalid = false;
        loop {
            let character = console.read_char();
            if character == '\n' {
                break;
            }
            if !character.is_ascii() || !((' '..='~').contains(&character)) || length == input.len()
            {
                invalid = true;
            } else if !invalid {
                input[length] = character as u8;
                length += 1;
            }
        }
        if invalid || console.check_rx().is_err() {
            libkernel::warn!("Serial command rejected: invalid input or receive error");
        } else if &input[..length] == b"shutdown" {
            if !DEVICES_QUIESCED.load(Ordering::Acquire) {
                libkernel::warn!("Shutdown unavailable: device cleanup was not confirmed");
                continue;
            }
            libkernel::info!("Requesting Pi 5 firmware power-off");
            console.flush();
            if let Err(error) = unsafe { power_off() } {
                libkernel::warn!("Shutdown failed: {}", error);
            }
        } else {
            libkernel::warn!("Unknown command; type shutdown to power off");
        }
    }
}
