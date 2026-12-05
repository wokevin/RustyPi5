// SPDX-License-Identifier: MIT OR Apache-2.0

//! Experimental standalone Pi 5 NVMe installer entry point.

#![no_std]
#![no_main]
#![feature(format_args_nl)]

use libkernel::{bsp, console, cpu, driver, exception, memory, time};
use rustypi5_installer::{
    nvme_installer_bridge::SessionDevice,
    nvme_installer_input::{parse_gpt_uuid, InputLine},
    InstallIds, InstallProgress, PreparedInstall,
};

// Supplied at compile time. The kernel must be the intended, prepatched payload,
// not the installer itself. Neither payload's provenance or bootability is verified.
static KERNEL_PAYLOAD: &[u8] = include_bytes!(env!("RUSTYPI5_INSTALL_KERNEL"));
static DEVICE_TREE: &[u8] = include_bytes!(env!("RUSTYPI5_INSTALL_DTB"));

fn read_line<'a>(prompt: &str, buffer: &'a mut [u8]) -> Result<&'a str, &'static str> {
    let console = console::console();
    console.clear_rx();
    libkernel::info!("{}", prompt);
    console.flush();
    let mut line = InputLine::new(buffer);
    loop {
        let c = console.read_char();
        if c == '\n' {
            console.write_char('\n');
            console.check_rx()?;
            return line.finish();
        }
        if line.push(c) {
            console.write_char(c);
        }
    }
}

fn read_uuid(prompt: &str) -> Result<[u8; 16], &'static str> {
    let mut input = [0; 36];
    parse_gpt_uuid(read_line(prompt, &mut input)?)
}

unsafe fn run_installer() -> Result<(), &'static str> {
    rustypi5_installer::nvme_installer_input::validate_pi5_kernel(KERNEL_PAYLOAD)?;
    let tree = libkernel::device_tree::DeviceTree::parse(DEVICE_TREE)
        .map_err(|_| "Installation device tree is invalid")?;
    if !tree
        .is_pi5_model_b()
        .map_err(|_| "Installation device tree has invalid root compatibility")?
    {
        return Err("Installation device tree is not for Raspberry Pi 5 Model B");
    }
    let mut input = [0; 48];
    libkernel::warn!("EXPERIMENTAL: Pi NVMe hardware and boot compatibility are unverified. Incorrect assumptions may hang the system or destroy data.");
    libkernel::warn!("Only continue if the firmware-configured PCIe host and NVMe controller are exclusively owned and quiescent, and their DMA has stopped.");
    if read_line(
        "Type I OWN PCIE to attest these conditions, or anything else to cancel:",
        &mut input,
    )? != "I OWN PCIE"
    {
        return Err("PCIe ownership was not confirmed");
    }
    libkernel::info!("Provide three independently generated, unique version-4 UUIDs. The installer cannot verify randomness or global uniqueness.");
    let ids = InstallIds {
        disk: read_uuid("Disk UUID:")?,
        boot: read_uuid("Boot partition UUID:")?,
        root: read_uuid("Root partition UUID:")?,
    };
    let physical = cpu::firmware_boot_argument();
    let size = cpu::firmware_boot_argument_size();
    if physical == 0 || size < 40 || size > libkernel::device_tree::MAX_SIZE as u64 {
        return Err("Firmware device tree extent is unavailable");
    }
    let address = memory::mmu::kernel_map_readonly_ram(
        "Pi 5 firmware DTB",
        memory::Address::<memory::Physical>::new(physical as usize),
        size as usize,
    )?;
    let bytes = core::slice::from_raw_parts(address.as_usize() as *const u8, size as usize);
    let window = libkernel::device_tree::DeviceTree::parse(bytes)
        .and_then(|tree| tree.pcie1_dma_window())
        .map_err(|_| "Firmware device tree or PCIe DMA window is invalid")?;
    let mut ids = Some(ids);
    bsp::driver::with_nvme_namespace(window, &mut |session| {
        let (nguid, eui64) = session.namespace_identifiers();
        libkernel::info!("Namespace NGUID {:02x?}; EUI-64 {:02x?}", nguid, eui64);
        let mut device = SessionDevice::new(session);
        let plan = PreparedInstall::new(
            &mut device,
            KERNEL_PAYLOAD,
            DEVICE_TREE,
            ids.take()
                .ok_or("Installer callback invoked more than once")?,
        )?;
        let target = plan.target();
        let (boot_start, boot_end) = plan.boot_range();
        let (root_start, root_end) = plan.root_range();
        libkernel::warn!("ALL EXISTING PARTITIONS AND DATA ON THIS NAMESPACE MAY BE LOST. Power loss or errors may leave it unusable; old data is not securely erased.");
        libkernel::info!("Target: only detected NVMe controller, serial '{}', namespace {}, {} sectors of 512 bytes", target.serial_number()?, target.namespace, plan.sectors());
        libkernel::info!(
            "Boot LBAs [{}..{}); root LBAs [{}..{}); kernel {} bytes; device tree {} bytes",
            boot_start,
            boot_end,
            root_start,
            root_end,
            KERNEL_PAYLOAD.len(),
            DEVICE_TREE.len()
        );
        libkernel::info!(
            "Unused LBAs [{}..{}); backup GPT occupies the final 33 sectors",
            root_end,
            plan.sectors() - 33
        );
        libkernel::warn!("Device identifiers are not authenticated; verify the target independently. This confirmation is not administrator authentication.");
        let mut challenge_buffer = [0; 48];
        let challenge = plan.confirmation_text(&mut challenge_buffer)?;
        libkernel::info!(
            "To destroy the target and install, enter exactly: {}",
            challenge
        );
        let mut response_buffer = [0; 48];
        let response = read_line(
            "Confirmation (anything else cancels):",
            &mut response_buffer,
        )?;
        plan.confirm_and_install_with_progress(response, |stage| match stage {
            InstallProgress::InvalidatingPartitionHeaders => {
                libkernel::info!("Install: invalidating and checking old partition headers")
            }
            InstallProgress::WritingContents => libkernel::info!("Install: writing contents"),
            InstallProgress::ContentsWritten(count) => {
                libkernel::info!("Install: wrote {} content sectors", count)
            }
            InstallProgress::VerifyingContents => libkernel::info!("Install: verifying contents"),
            InstallProgress::ContentsVerified(count) => {
                libkernel::info!("Install: verified {} content sectors", count)
            }
            InstallProgress::PublishingPartitionHeaders => {
                libkernel::info!("Install: publishing partition headers")
            }
            InstallProgress::VerifyingPartitionHeaders => {
                libkernel::info!("Install: verifying partition headers")
            }
        })
    })
}

#[no_mangle]
unsafe extern "C" fn kernel_init() -> ! {
    exception::handling_init();
    memory::init();
    memory::heap_alloc::kernel_init_heap_allocator();
    if let Err(error) = time::init() {
        panic!("Timer initialization failed: {}", error);
    }
    if let Err(error) = bsp::driver::init() {
        panic!("Driver initialization failed: {}", error);
    }
    driver::driver_manager().init_drivers_and_irqs();
    bsp::memory::mmu::kernel_add_mapping_records_for_precomputed();
    match run_installer() {
        Ok(()) => libkernel::info!(
            "Installation writes and readback completed; boot and durability remain unverified."
        ),
        Err(error) => libkernel::warn!(
            "Installer stopped: {}. If writing began, the target may be unusable.",
            error
        ),
    }
    cpu::wait_forever()
}

#[no_mangle]
unsafe extern "C" fn kernel_init_secondary() -> ! {
    cpu::wait_forever()
}
