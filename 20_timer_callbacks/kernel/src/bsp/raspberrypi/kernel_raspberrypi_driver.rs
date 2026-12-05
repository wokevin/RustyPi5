// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! BSP driver support.

use super::{exception, memory::map::mmio};
use crate::{
    bsp::device_driver,
    console, driver as generic_driver,
    exception::{self as generic_exception},
    memory,
    memory::mmu::MMIODescriptor,
};
use core::{
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, Ordering},
};

//--------------------------------------------------------------------------------------------------
// Global instances
//--------------------------------------------------------------------------------------------------

static mut PL011_UART: MaybeUninit<device_driver::PL011Uart> = MaybeUninit::uninit();
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
static mut GPIO: MaybeUninit<device_driver::GPIO> = MaybeUninit::uninit();

#[cfg(feature = "pi5_nvme_identify")]
#[repr(C, align(4096))]
struct NvmeDmaPage([u8; 4096]);

#[cfg(feature = "pi5_nvme_identify")]
#[repr(C)]
struct NvmeAdminDma {
    submission: NvmeDmaPage,
    completion: NvmeDmaPage,
    identify: NvmeDmaPage,
    #[cfg(feature = "pi5_nvme_read_sector")]
    io_submission: NvmeDmaPage,
    #[cfg(feature = "pi5_nvme_read_sector")]
    io_completion: NvmeDmaPage,
    #[cfg(feature = "pi5_nvme_read_sector")]
    sector: NvmeDmaPage,
}

#[cfg(feature = "pi5_nvme_identify")]
static mut NVME_ADMIN_DMA: NvmeAdminDma = NvmeAdminDma {
    submission: NvmeDmaPage([0; 4096]),
    completion: NvmeDmaPage([0; 4096]),
    identify: NvmeDmaPage([0; 4096]),
    #[cfg(feature = "pi5_nvme_read_sector")]
    io_submission: NvmeDmaPage([0; 4096]),
    #[cfg(feature = "pi5_nvme_read_sector")]
    io_completion: NvmeDmaPage([0; 4096]),
    #[cfg(feature = "pi5_nvme_read_sector")]
    sector: NvmeDmaPage([0; 4096]),
};

#[cfg(feature = "pi5_nvme_identify")]
static NVME_SHUTDOWN_FAILED: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "bsp_rpi3")]
static mut INTERRUPT_CONTROLLER: MaybeUninit<device_driver::InterruptController> =
    MaybeUninit::uninit();

#[cfg(any(feature = "bsp_rpi4", feature = "bsp_rpi5"))]
static mut INTERRUPT_CONTROLLER: MaybeUninit<device_driver::GICv2> = MaybeUninit::uninit();

#[cfg(feature = "bsp_rpi3")]
static mut USB: MaybeUninit<device_driver::Dwc2Usb> = MaybeUninit::uninit();

//--------------------------------------------------------------------------------------------------
// Private Code
//--------------------------------------------------------------------------------------------------

/// This must be called only after successful init of the memory subsystem.
unsafe fn instantiate_uart() -> Result<(), &'static str> {
    let mmio_descriptor = MMIODescriptor::new(mmio::PL011_UART_START, mmio::PL011_UART_SIZE);
    let virt_addr =
        memory::mmu::kernel_map_mmio(device_driver::PL011Uart::COMPATIBLE, &mmio_descriptor)?;

    PL011_UART.write(device_driver::PL011Uart::new(virt_addr));

    Ok(())
}

/// This must be called only after successful init of the UART driver.
unsafe fn post_init_uart() -> Result<(), &'static str> {
    console::register_console(PL011_UART.assume_init_ref());

    Ok(())
}

/// This must be called only after successful init of the memory subsystem.
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
unsafe fn instantiate_gpio() -> Result<(), &'static str> {
    let mmio_descriptor = MMIODescriptor::new(mmio::GPIO_START, mmio::GPIO_SIZE);
    let virt_addr =
        memory::mmu::kernel_map_mmio(device_driver::GPIO::COMPATIBLE, &mmio_descriptor)?;

    GPIO.write(device_driver::GPIO::new(virt_addr));

    Ok(())
}

/// This must be called only after successful init of the GPIO driver.
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
unsafe fn post_init_gpio() -> Result<(), &'static str> {
    GPIO.assume_init_ref().map_pl011_uart();
    Ok(())
}

/// This must be called only after successful init of the memory subsystem.
#[cfg(feature = "bsp_rpi3")]
unsafe fn instantiate_interrupt_controller() -> Result<(), &'static str> {
    let local_mmio_descriptor = MMIODescriptor::new(mmio::LOCAL_IC_START, mmio::LOCAL_IC_SIZE);
    let local_virt_addr = memory::mmu::kernel_map_mmio(
        device_driver::InterruptController::COMPATIBLE,
        &local_mmio_descriptor,
    )?;

    let periph_mmio_descriptor =
        MMIODescriptor::new(mmio::PERIPHERAL_IC_START, mmio::PERIPHERAL_IC_SIZE);
    let periph_virt_addr = memory::mmu::kernel_map_mmio(
        device_driver::InterruptController::COMPATIBLE,
        &periph_mmio_descriptor,
    )?;

    INTERRUPT_CONTROLLER.write(device_driver::InterruptController::new(
        local_virt_addr,
        periph_virt_addr,
    ));

    Ok(())
}

/// This must be called only after successful init of the memory subsystem.
#[cfg(any(feature = "bsp_rpi4", feature = "bsp_rpi5"))]
unsafe fn instantiate_interrupt_controller() -> Result<(), &'static str> {
    let gicd_mmio_descriptor = MMIODescriptor::new(mmio::GICD_START, mmio::GICD_SIZE);
    let gicd_virt_addr = memory::mmu::kernel_map_mmio("GICv2 GICD", &gicd_mmio_descriptor)?;

    let gicc_mmio_descriptor = MMIODescriptor::new(mmio::GICC_START, mmio::GICC_SIZE);
    let gicc_virt_addr = memory::mmu::kernel_map_mmio("GICV2 GICC", &gicc_mmio_descriptor)?;

    INTERRUPT_CONTROLLER.write(device_driver::GICv2::new(gicd_virt_addr, gicc_virt_addr));

    Ok(())
}

/// This must be called only after successful init of the interrupt controller driver.
unsafe fn post_init_interrupt_controller() -> Result<(), &'static str> {
    generic_exception::asynchronous::register_irq_manager(INTERRUPT_CONTROLLER.assume_init_ref());

    Ok(())
}

/// Function needs to ensure that driver registration happens only after correct instantiation.
unsafe fn driver_uart() -> Result<(), &'static str> {
    instantiate_uart()?;

    let uart_descriptor = generic_driver::DeviceDriverDescriptor::new(
        PL011_UART.assume_init_ref(),
        Some(post_init_uart),
        Some(exception::asynchronous::irq_map::PL011_UART),
    );
    generic_driver::driver_manager().register_driver(uart_descriptor);

    Ok(())
}

/// Function needs to ensure that driver registration happens only after correct instantiation.
#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
unsafe fn driver_gpio() -> Result<(), &'static str> {
    instantiate_gpio()?;

    let gpio_descriptor = generic_driver::DeviceDriverDescriptor::new(
        GPIO.assume_init_ref(),
        Some(post_init_gpio),
        None,
    );
    generic_driver::driver_manager().register_driver(gpio_descriptor);

    Ok(())
}

/// Function needs to ensure that driver registration happens only after correct instantiation.
unsafe fn driver_interrupt_controller() -> Result<(), &'static str> {
    instantiate_interrupt_controller()?;

    let interrupt_controller_descriptor = generic_driver::DeviceDriverDescriptor::new(
        INTERRUPT_CONTROLLER.assume_init_ref(),
        Some(post_init_interrupt_controller),
        None,
    );
    generic_driver::driver_manager().register_driver(interrupt_controller_descriptor);

    Ok(())
}

/// This must be called only after successful init of the memory subsystem.
#[cfg(feature = "bsp_rpi3")]
unsafe fn instantiate_usb() -> Result<(), &'static str> {
    let mmio_descriptor = MMIODescriptor::new(mmio::USB_START, mmio::USB_SIZE);
    let virt_addr =
        memory::mmu::kernel_map_mmio(device_driver::Dwc2Usb::COMPATIBLE, &mmio_descriptor)?;

    USB.write(device_driver::Dwc2Usb::new(virt_addr));

    Ok(())
}

/// Function needs to ensure that driver registration happens only after correct instantiation.
#[cfg(feature = "bsp_rpi3")]
unsafe fn driver_usb() -> Result<(), &'static str> {
    instantiate_usb()?;

    let usb_descriptor = generic_driver::DeviceDriverDescriptor::new(
        USB.assume_init_ref(),
        None,
        Some(exception::asynchronous::irq_map::USB),
    );
    generic_driver::driver_manager().register_driver(usb_descriptor);

    Ok(())
}

//--------------------------------------------------------------------------------------------------
// Public Code
//--------------------------------------------------------------------------------------------------

/// Initialize the driver subsystem.
///
/// # Safety
///
/// See child function calls.
pub unsafe fn init() -> Result<(), &'static str> {
    static INIT_DONE: AtomicBool = AtomicBool::new(false);
    if INIT_DONE.load(Ordering::Relaxed) {
        return Err("Init already done");
    }

    driver_uart()?;
    #[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
    driver_gpio()?;
    driver_interrupt_controller()?;
    #[cfg(feature = "bsp_rpi3")]
    driver_usb()?;

    INIT_DONE.store(true, Ordering::Relaxed);
    Ok(())
}

#[cfg(feature = "pi5_nvme_identify")]
fn bcm2712_ibar_size_code(size: u64) -> Option<u32> {
    if !size.is_power_of_two() {
        return None;
    }
    let log2 = size.trailing_zeros();
    match log2 {
        12..=15 => Some(log2 - 12 + 0x1c),
        16..=36 => Some(log2 - 15),
        _ => None,
    }
}

#[cfg(feature = "pi5_nvme_identify")]
unsafe fn bcm2712_dma_window_is_programmed(
    host: usize,
    window: crate::device_tree::PcieDmaWindow,
) -> bool {
    let read = |offset: usize| core::ptr::read_volatile((host + offset) as *const u32);
    let Some(size_code) = bcm2712_ibar_size_code(window.size) else {
        return false;
    };
    for bar in 1usize..=10 {
        let bar_offset = if bar <= 3 {
            0x402c + (bar - 1) * 8
        } else {
            0x40d4 + (bar - 4) * 8
        };
        let remap_offset = if bar <= 3 {
            0x40ac + (bar - 1) * 8
        } else {
            0x410c + (bar - 4) * 8
        };
        let bar_low = read(bar_offset);
        let bar_high = read(bar_offset + 4);
        let remap_low = read(remap_offset);
        let remap_high = read(remap_offset + 4);
        let pci_base = (u64::from(bar_high) << 32) | u64::from(bar_low & !0x1f);
        let physical_base = (u64::from(remap_high) << 32) | u64::from(remap_low & !0xfff);
        if bar_low & 0x1f == size_code
            && pci_base == window.bus_start
            && remap_low & 1 != 0
            && physical_base == window.physical_start
        {
            return true;
        }
    }
    false
}

#[cfg(feature = "pi5_nvme_identify")]
unsafe fn nvme_wait_ready(
    controller: usize,
    expected_ready: bool,
    timeout: core::time::Duration,
) -> Result<(), &'static str> {
    let deadline = crate::time::time_manager()
        .uptime()
        .checked_add(timeout)
        .ok_or("NVMe timeout deadline overflow")?;
    loop {
        let status = core::ptr::read_volatile((controller + 0x1c) as *const u32);
        if status == u32::MAX {
            return Err("NVMe controller status became inaccessible");
        }
        if status & 2 != 0 {
            return Err("NVMe controller reported a fatal status");
        }
        if (status & 1 != 0) == expected_ready {
            return Ok(());
        }
        if crate::time::time_manager().uptime() >= deadline {
            return Err("NVMe controller ready transition timed out");
        }
        core::hint::spin_loop();
    }
}

#[cfg(feature = "pi5_nvme_identify")]
unsafe fn nvme_submit_admin(
    controller: usize,
    submission: *mut u8,
    completion: *mut u8,
    doorbell_stride: usize,
    timeout: core::time::Duration,
    command_id: u16,
    opcode: u32,
    namespace_id: u32,
    prp1: u64,
    cdw10: u32,
    cdw11: u32,
    submission_tail: &mut usize,
    completion_head: &mut usize,
    completion_phase: &mut u32,
) -> Result<(), &'static str> {
    let command = submission.add(*submission_tail * 64);
    core::ptr::write_bytes(command, 0, 64);
    let words = command as *mut u32;
    core::ptr::write_volatile(words, opcode | (u32::from(command_id) << 16));
    core::ptr::write_volatile(words.add(1), namespace_id);
    core::ptr::write_volatile(words.add(6), prp1 as u32);
    core::ptr::write_volatile(words.add(7), (prp1 >> 32) as u32);
    core::ptr::write_volatile(words.add(10), cdw10);
    core::ptr::write_volatile(words.add(11), cdw11);
    memory::dma::clean_to_poc(command, 64)?;
    aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);

    *submission_tail = (*submission_tail + 1) & 1;
    core::ptr::write_volatile((controller + 0x1000) as *mut u32, *submission_tail as u32);
    let deadline = crate::time::time_manager()
        .uptime()
        .checked_add(timeout)
        .ok_or("NVMe command deadline overflow")?;
    let cqe = completion.add(*completion_head * 16);
    let cqe_words = cqe as *const u32;
    loop {
        memory::dma::invalidate_to_poc(cqe, 16)?;
        let status = core::ptr::read_volatile(cqe_words.add(3));
        if (status >> 16) & 1 == *completion_phase {
            let command_id_done = status as u16;
            let status_code = (status >> 17) & 0x7fff;
            let submission_id = core::ptr::read_volatile(cqe_words.add(2)) >> 16;
            *completion_head = (*completion_head + 1) & 1;
            if *completion_head == 0 {
                *completion_phase ^= 1;
            }
            aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
            core::ptr::write_volatile(
                (controller + 0x1000 + doorbell_stride) as *mut u32,
                *completion_head as u32,
            );
            if command_id_done != command_id || submission_id != 0 {
                return Err("NVMe admin completion returned an unexpected command");
            }
            if status_code != 0 {
                return Err("NVMe admin command completed with an error");
            }
            return Ok(());
        }
        let controller_status = core::ptr::read_volatile((controller + 0x1c) as *const u32);
        if controller_status == u32::MAX || controller_status & 2 != 0 {
            return Err("NVMe controller failed while processing an admin command");
        }
        if crate::time::time_manager().uptime() >= deadline {
            return Err("NVMe admin command timed out");
        }
        core::hint::spin_loop();
    }
}

#[cfg(feature = "pi5_nvme_read_sector")]
struct NvmeSectorReader {
    controller: usize,
    submission: *mut u8,
    completion: *mut u8,
    sector_buffer: *mut u8,
    sector_bus: u64,
    doorbell_stride: usize,
    timeout: core::time::Duration,
    sectors: u64,
    submission_tail: usize,
    completion_head: usize,
    completion_phase: u32,
    command_id: u16,
}

#[cfg(feature = "pi5_nvme_read_sector")]
impl crate::filesystem::SectorRead for NvmeSectorReader {
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if lba >= self.sectors {
            return Err("NVMe read outside namespace");
        }
        unsafe {
            nvme_read_sector(
                self.controller,
                self.submission,
                self.completion,
                self.sector_buffer,
                self.sector_bus,
                self.doorbell_stride,
                self.timeout,
                lba,
                self.command_id,
                &mut self.submission_tail,
                &mut self.completion_head,
                &mut self.completion_phase,
            )?;
            core::ptr::copy_nonoverlapping(self.sector_buffer, output.as_mut_ptr(), 512);
        }
        self.command_id = self.command_id.wrapping_add(1);
        Ok(())
    }

    #[cfg(feature = "pi5_nvme_write_sector")]
    fn write_data_sector(
        &mut self,
        start: u64,
        end: u64,
        lba: u64,
        data: &[u8; 512],
    ) -> Result<(), &'static str> {
        let data_start = start
            .checked_add(88)
            .ok_or("NVMe filesystem bounds overflow")?;
        if start >= end || end > self.sectors || lba < data_start || lba >= end {
            return Err("NVMe filesystem data write outside permitted region");
        }
        unsafe {
            nvme_write_sector(
                self.controller,
                self.submission,
                self.completion,
                self.sector_buffer,
                self.sector_bus,
                self.doorbell_stride,
                self.timeout,
                lba,
                data,
                self.command_id,
                &mut self.submission_tail,
                &mut self.completion_head,
                &mut self.completion_phase,
            )?;
        }
        self.command_id = self.command_id.wrapping_add(1);
        Ok(())
    }

    #[cfg(feature = "pi5_nvme_write_sector")]
    fn flush_data(&mut self) -> Result<(), &'static str> {
        unsafe {
            nvme_flush(
                self.controller,
                self.submission,
                self.completion,
                self.doorbell_stride,
                self.timeout,
                self.command_id,
                &mut self.submission_tail,
                &mut self.completion_head,
                &mut self.completion_phase,
            )?;
        }
        self.command_id = self.command_id.wrapping_add(1);
        Ok(())
    }
}

#[cfg(feature = "pi5_nvme_write_sector")]
impl crate::storage::BlockDevice for NvmeSectorReader {
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        crate::filesystem::SectorRead::read_sector(self, lba, output)
    }

    fn write_sector(&mut self, lba: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if lba >= self.sectors {
            return Err("NVMe write outside namespace");
        }
        unsafe {
            nvme_write_sector(
                self.controller,
                self.submission,
                self.completion,
                self.sector_buffer,
                self.sector_bus,
                self.doorbell_stride,
                self.timeout,
                lba,
                data,
                self.command_id,
                &mut self.submission_tail,
                &mut self.completion_head,
                &mut self.completion_phase,
            )?;
        }
        self.command_id = self.command_id.wrapping_add(1);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        crate::filesystem::SectorRead::flush_data(self)
    }
}

/// Privileged, scoped access to the experimental Pi 5 NVMe namespace 1.
///
/// An I/O error permanently disables the session until it is shut down. The
/// session is only valid for the duration of the `with_nvme_namespace` callback.
#[cfg(feature = "pi5_nvme_device_access")]
pub struct NvmeDeviceSession<'a> {
    reader: &'a mut NvmeSectorReader,
    serial: [u8; 20],
    namespace_identifiers: ([u8; 16], [u8; 8]),
    admin_submission: *mut u8,
    admin_completion: *mut u8,
    identify: *mut u8,
    identify_bus: u64,
    admin_tail: usize,
    admin_head: usize,
    admin_phase: u32,
    admin_command_id: u16,
    failed: bool,
}

#[cfg(feature = "pi5_nvme_device_access")]
impl NvmeDeviceSession<'_> {
    /// Number of 512-byte sectors reported by the last successful Identify.
    pub fn sectors(&self) -> u64 {
        self.reader.sectors
    }

    /// Initial device-reported namespace NGUID and EUI-64 for operator review.
    pub fn namespace_identifiers(&self) -> ([u8; 16], [u8; 8]) {
        self.namespace_identifiers
    }

    /// Re-identify the controller and namespace, checking serial, identifiers and capacity.
    /// Device-reported identifiers are not authenticated.
    pub fn refresh_identity(&mut self) -> Result<([u8; 20], u32), &'static str> {
        if self.failed {
            return Err("NVMe session is unusable after I/O failure");
        }
        let result = unsafe { self.identify_device() };
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    unsafe fn identify_device(&mut self) -> Result<([u8; 20], u32), &'static str> {
        for (namespace, cns) in [(0, 1), (1, 0)] {
            core::ptr::write_bytes(self.identify, 0, 4096);
            memory::dma::clean_invalidate_to_poc(self.identify, 4096)?;
            nvme_submit_admin(
                self.reader.controller,
                self.admin_submission,
                self.admin_completion,
                self.reader.doorbell_stride,
                self.reader.timeout,
                self.admin_command_id,
                0x06,
                namespace,
                self.identify_bus,
                cns,
                0,
                &mut self.admin_tail,
                &mut self.admin_head,
                &mut self.admin_phase,
            )?;
            self.admin_command_id = self.admin_command_id.wrapping_add(1);
            memory::dma::invalidate_to_poc(self.identify, 4096)?;
            let response = core::slice::from_raw_parts(self.identify, 4096);
            if namespace == 0 {
                let serial = crate::storage::nvme_controller_identity::controller_serial(response)
                    .map_err(|_| "NVMe controller serial unavailable")?;
                if serial != self.serial {
                    return Err("NVMe controller identity changed");
                }
            } else {
                let namespace = crate::storage::nvme_namespace::parse_namespace(response)
                    .map_err(|_| "NVMe namespace identity or geometry is invalid")?;
                let identifiers = crate::storage::nvme_namespace::namespace_identifiers(response)?;
                if identifiers != self.namespace_identifiers {
                    return Err("NVMe namespace identifiers changed");
                }
                if namespace.sectors != self.reader.sectors {
                    return Err("NVMe namespace capacity changed");
                }
            }
        }
        Ok((self.serial, 1))
    }

    /// Read one namespace sector.
    pub fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if self.failed {
            return Err("NVMe session is unusable after I/O failure");
        }
        let result = crate::storage::BlockDevice::read_sector(self.reader, lba, output);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Write one namespace sector. The caller must authorize this destructive operation.
    pub fn write_sector(&mut self, lba: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if self.failed {
            return Err("NVMe session is unusable after I/O failure");
        }
        let result = crate::storage::BlockDevice::write_sector(self.reader, lba, data);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Flush completed namespace writes.
    pub fn flush(&mut self) -> Result<(), &'static str> {
        if self.failed {
            return Err("NVMe session is unusable after I/O failure");
        }
        let result = crate::storage::BlockDevice::flush(self.reader);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

#[cfg(feature = "pi5_nvme_read_sector")]
unsafe fn nvme_read_sector(
    controller: usize,
    submission: *mut u8,
    completion: *mut u8,
    sector_buffer: *mut u8,
    sector_bus: u64,
    doorbell_stride: usize,
    timeout: core::time::Duration,
    lba: u64,
    command_id: u16,
    submission_tail: &mut usize,
    completion_head: &mut usize,
    completion_phase: &mut u32,
) -> Result<(), &'static str> {
    let command = submission.add(*submission_tail * 64);
    core::ptr::write_bytes(command, 0, 64);
    let words = command as *mut u32;
    core::ptr::write_volatile(words, 0x02 | (u32::from(command_id) << 16));
    core::ptr::write_volatile(words.add(1), 1);
    core::ptr::write_volatile(words.add(6), sector_bus as u32);
    core::ptr::write_volatile(words.add(7), (sector_bus >> 32) as u32);
    core::ptr::write_volatile(words.add(10), lba as u32);
    core::ptr::write_volatile(words.add(11), (lba >> 32) as u32);
    core::ptr::write_volatile(words.add(12), 0);
    core::ptr::write_bytes(sector_buffer, 0, 512);
    memory::dma::clean_to_poc(command, 64)?;
    memory::dma::clean_invalidate_to_poc(sector_buffer, 512)?;
    aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
    *submission_tail = (*submission_tail + 1) & 1;
    core::ptr::write_volatile(
        (controller + 0x1000 + 2 * doorbell_stride) as *mut u32,
        *submission_tail as u32,
    );

    let deadline = crate::time::time_manager()
        .uptime()
        .checked_add(timeout)
        .ok_or("NVMe read deadline overflow")?;
    let cqe = completion.add(*completion_head * 16);
    let cqe_words = cqe as *const u32;
    loop {
        memory::dma::invalidate_to_poc(cqe, 16)?;
        let status = core::ptr::read_volatile(cqe_words.add(3));
        if (status >> 16) & 1 == *completion_phase {
            let command_id_done = status as u16;
            let status_code = (status >> 17) & 0x7fff;
            let submission_id = core::ptr::read_volatile(cqe_words.add(2)) >> 16;
            *completion_head = (*completion_head + 1) & 1;
            if *completion_head == 0 {
                *completion_phase ^= 1;
            }
            aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
            core::ptr::write_volatile(
                (controller + 0x1000 + 3 * doorbell_stride) as *mut u32,
                *completion_head as u32,
            );
            if command_id_done != command_id || submission_id != 1 {
                return Err("NVMe I/O completion returned an unexpected command");
            }
            if status_code != 0 {
                return Err("NVMe namespace read completed with an error");
            }
            memory::dma::invalidate_to_poc(sector_buffer, 512)?;
            return Ok(());
        }
        let controller_status = core::ptr::read_volatile((controller + 0x1c) as *const u32);
        if controller_status == u32::MAX || controller_status & 2 != 0 {
            return Err("NVMe controller failed while reading namespace");
        }
        if crate::time::time_manager().uptime() >= deadline {
            return Err("NVMe namespace read timed out");
        }
        core::hint::spin_loop();
    }
}

#[cfg(feature = "pi5_nvme_write_sector")]
unsafe fn nvme_write_sector(
    controller: usize,
    submission: *mut u8,
    completion: *mut u8,
    sector_buffer: *mut u8,
    sector_bus: u64,
    doorbell_stride: usize,
    timeout: core::time::Duration,
    lba: u64,
    data: &[u8; 512],
    command_id: u16,
    submission_tail: &mut usize,
    completion_head: &mut usize,
    completion_phase: &mut u32,
) -> Result<(), &'static str> {
    let command = submission.add(*submission_tail * 64);
    core::ptr::write_bytes(command, 0, 64);
    let words = command as *mut u32;
    core::ptr::write_volatile(words, 0x01 | (u32::from(command_id) << 16));
    core::ptr::write_volatile(words.add(1), 1);
    core::ptr::write_volatile(words.add(6), sector_bus as u32);
    core::ptr::write_volatile(words.add(7), (sector_bus >> 32) as u32);
    core::ptr::write_volatile(words.add(10), lba as u32);
    core::ptr::write_volatile(words.add(11), (lba >> 32) as u32);
    core::ptr::write_volatile(words.add(12), 0);
    core::ptr::write_bytes(sector_buffer, 0, 4096);
    core::ptr::copy_nonoverlapping(data.as_ptr(), sector_buffer, 512);
    memory::dma::clean_to_poc(command, 64)?;
    memory::dma::clean_to_poc(sector_buffer, 4096)?;
    aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
    *submission_tail = (*submission_tail + 1) & 1;
    core::ptr::write_volatile(
        (controller + 0x1000 + 2 * doorbell_stride) as *mut u32,
        *submission_tail as u32,
    );
    let deadline = crate::time::time_manager()
        .uptime()
        .checked_add(timeout)
        .ok_or("NVMe write deadline overflow")?;
    let cqe = completion.add(*completion_head * 16);
    let cqe_words = cqe as *const u32;
    loop {
        memory::dma::invalidate_to_poc(cqe, 16)?;
        let status = core::ptr::read_volatile(cqe_words.add(3));
        if (status >> 16) & 1 == *completion_phase {
            let command_id_done = status as u16;
            let status_code = (status >> 17) & 0x7fff;
            let submission_id = core::ptr::read_volatile(cqe_words.add(2)) >> 16;
            *completion_head = (*completion_head + 1) & 1;
            if *completion_head == 0 {
                *completion_phase ^= 1;
            }
            aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
            core::ptr::write_volatile(
                (controller + 0x1000 + 3 * doorbell_stride) as *mut u32,
                *completion_head as u32,
            );
            if command_id_done != command_id || submission_id != 1 {
                return Err("NVMe I/O completion returned an unexpected write command");
            }
            if status_code != 0 {
                return Err("NVMe namespace write completed with an error");
            }
            return Ok(());
        }
        let controller_status = core::ptr::read_volatile((controller + 0x1c) as *const u32);
        if controller_status == u32::MAX || controller_status & 2 != 0 {
            return Err("NVMe controller failed while writing namespace");
        }
        if crate::time::time_manager().uptime() >= deadline {
            return Err("NVMe namespace write timed out");
        }
        core::hint::spin_loop();
    }
}

#[cfg(feature = "pi5_nvme_write_sector")]
unsafe fn nvme_flush(
    controller: usize,
    submission: *mut u8,
    completion: *mut u8,
    doorbell_stride: usize,
    timeout: core::time::Duration,
    command_id: u16,
    submission_tail: &mut usize,
    completion_head: &mut usize,
    completion_phase: &mut u32,
) -> Result<(), &'static str> {
    let command = submission.add(*submission_tail * 64);
    core::ptr::write_bytes(command, 0, 64);
    core::ptr::write_volatile(command as *mut u32, u32::from(command_id) << 16);
    core::ptr::write_volatile((command as *mut u32).add(1), 1);
    memory::dma::clean_to_poc(command, 64)?;
    aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
    *submission_tail = (*submission_tail + 1) & 1;
    core::ptr::write_volatile(
        (controller + 0x1000 + 2 * doorbell_stride) as *mut u32,
        *submission_tail as u32,
    );
    let deadline = crate::time::time_manager()
        .uptime()
        .checked_add(timeout)
        .ok_or("NVMe flush deadline overflow")?;
    let cqe = completion.add(*completion_head * 16);
    let cqe_words = cqe as *const u32;
    loop {
        memory::dma::invalidate_to_poc(cqe, 16)?;
        let status = core::ptr::read_volatile(cqe_words.add(3));
        if (status >> 16) & 1 == *completion_phase {
            let command_id_done = status as u16;
            let status_code = (status >> 17) & 0x7fff;
            let submission_id = core::ptr::read_volatile(cqe_words.add(2)) >> 16;
            *completion_head = (*completion_head + 1) & 1;
            if *completion_head == 0 {
                *completion_phase ^= 1;
            }
            aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
            core::ptr::write_volatile(
                (controller + 0x1000 + 3 * doorbell_stride) as *mut u32,
                *completion_head as u32,
            );
            if command_id_done != command_id || submission_id != 1 {
                return Err("NVMe I/O completion returned an unexpected flush command");
            }
            if status_code != 0 {
                return Err("NVMe namespace flush completed with an error");
            }
            return Ok(());
        }
        let controller_status = core::ptr::read_volatile((controller + 0x1c) as *const u32);
        if controller_status == u32::MAX || controller_status & 2 != 0 {
            return Err("NVMe controller failed while flushing namespace");
        }
        if crate::time::time_manager().uptime() >= deadline {
            return Err("NVMe namespace flush timed out");
        }
        core::hint::spin_loop();
    }
}

#[cfg(feature = "pi5_nvme_identify")]
fn confirm_nvme_commands() -> bool {
    use core::time::Duration;

    const CONFIRMATION: &[u8] = b"READ NVME";
    let console = crate::console::console();
    console.clear_rx();
    crate::info!("NVMe detected and DMA checks passed. Type READ NVME and press Enter within 15 seconds to permit Identify and read commands. This does not authorize writes.");
    console.flush();
    let deadline = match crate::time::time_manager()
        .uptime()
        .checked_add(Duration::from_secs(15))
    {
        Some(deadline) => deadline,
        None => {
            crate::warn!("NVMe confirmation deadline overflow; commands remain disabled");
            return false;
        }
    };
    let mut matched = 0usize;
    let mut invalid = false;
    loop {
        if let Some(character) = console.try_read_char() {
            if character == '\n' {
                console.write_char(character);
                if let Err(error) = console.check_rx() {
                    crate::warn!("NVMe confirmation failed: {}", error);
                    return false;
                }
                if !invalid && matched == CONFIRMATION.len() {
                    crate::info!("NVMe commands confirmed on local serial console");
                    return true;
                }
                matched = 0;
                invalid = false;
            } else if !invalid
                && matched < CONFIRMATION.len()
                && character.is_ascii()
                && character as u8 == CONFIRMATION[matched]
            {
                matched += 1;
                console.write_char(character);
            } else {
                invalid = true;
            }
        }
        if crate::time::time_manager().uptime() >= deadline {
            crate::warn!("NVMe confirmation timed out; commands remain disabled");
            return false;
        }
        core::hint::spin_loop();
    }
}

#[cfg(feature = "pi5_nvme_identify")]
unsafe fn identify_nvme(
    capability: u64,
    config: u32,
    controller_status: u32,
    pci_command: u32,
    pci_host: usize,
    controller: usize,
    dma_window: Option<crate::device_tree::PcieDmaWindow>,
    #[cfg(feature = "pi5_nvme_device_access")] mut access: Option<
        &mut dyn FnMut(&mut NvmeDeviceSession<'_>) -> Result<(), &'static str>,
    >,
) -> Result<(), &'static str> {
    use crate::memory::{Address, Virtual};

    if NVME_SHUTDOWN_FAILED.load(Ordering::Acquire) {
        return Err("NVMe access disabled after controller shutdown failure");
    }
    if config & 1 != 0 || controller_status & 3 != 0 {
        return Err("NVMe controller is already enabled or not quiescent; refusing takeover");
    }
    if capability & 0xffff < 1 || (capability >> 48) & 0xf != 0 {
        return Err("NVMe controller does not support the required 4 KiB admin pages");
    }
    if (capability >> 37) & 1 == 0 {
        return Err("NVMe controller does not advertise the NVM command set");
    }
    let doorbell_stride = 4usize
        .checked_shl(((capability >> 32) & 0xf) as u32)
        .ok_or("NVMe doorbell stride overflow")?;
    let io_doorbell_end = 0x1000usize
        .checked_add(
            3usize
                .checked_mul(doorbell_stride)
                .ok_or("NVMe doorbell offset overflow")?,
        )
        .and_then(|offset| offset.checked_add(4));
    if io_doorbell_end.map_or(true, |end| end > 0x1_0000) {
        return Err("NVMe doorbells exceed the safely mapped controller registers");
    }
    let window = dma_window.ok_or("Live firmware DTB has no usable PCIe DMA window")?;
    if !bcm2712_dma_window_is_programmed(pci_host, window) {
        return Err("BCM2712 inbound DMA window does not match the live firmware DTB");
    }

    let dma = core::ptr::addr_of_mut!(NVME_ADMIN_DMA);
    let submission = core::ptr::addr_of_mut!((*dma).submission.0) as *mut u8;
    let completion = core::ptr::addr_of_mut!((*dma).completion.0) as *mut u8;
    let identify = core::ptr::addr_of_mut!((*dma).identify.0) as *mut u8;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let io_submission = core::ptr::addr_of_mut!((*dma).io_submission.0) as *mut u8;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let io_completion = core::ptr::addr_of_mut!((*dma).io_completion.0) as *mut u8;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let sector_buffer = core::ptr::addr_of_mut!((*dma).sector.0) as *mut u8;
    let physical = |buffer: *mut u8| -> Result<u64, &'static str> {
        memory::mmu::try_kernel_virt_addr_to_phys_addr(Address::<Virtual>::new(buffer as usize))
            .map(|address| address.as_usize() as u64)
    };
    let submission_phys = physical(submission)?;
    let completion_phys = physical(completion)?;
    let identify_phys = physical(identify)?;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let io_submission_phys = physical(io_submission)?;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let io_completion_phys = physical(io_completion)?;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let sector_phys = physical(sector_buffer)?;
    let completion_expected = submission_phys
        .checked_add(4096)
        .ok_or("NVMe DMA physical address overflow")?;
    let identify_expected = submission_phys
        .checked_add(8192)
        .ok_or("NVMe DMA physical address overflow")?;
    if submission_phys & 0xfff != 0
        || completion_phys != completion_expected
        || identify_phys != identify_expected
    {
        return Err("NVMe DMA pages are not physically contiguous and 4 KiB aligned");
    }
    #[cfg(feature = "pi5_nvme_read_sector")]
    {
        let io_submission_expected = identify_phys
            .checked_add(4096)
            .ok_or("NVMe DMA physical address overflow")?;
        let io_completion_expected = identify_phys
            .checked_add(8192)
            .ok_or("NVMe DMA physical address overflow")?;
        let sector_expected = identify_phys
            .checked_add(12288)
            .ok_or("NVMe DMA physical address overflow")?;
        if io_submission_phys != io_submission_expected
            || io_completion_phys != io_completion_expected
            || sector_phys != sector_expected
        {
            return Err("NVMe I/O DMA pages are not physically contiguous");
        }
    }
    let submission_bus = window
        .translate(submission_phys, 4096)
        .ok_or("Submission queue is outside the PCIe DMA window")?;
    let completion_bus = window
        .translate(completion_phys, 4096)
        .ok_or("Completion queue is outside the PCIe DMA window")?;
    let identify_bus = window
        .translate(identify_phys, 4096)
        .ok_or("Identify buffer is outside the PCIe DMA window")?;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let io_submission_bus = window
        .translate(io_submission_phys, 4096)
        .ok_or("I/O submission queue is outside the PCIe DMA window")?;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let io_completion_bus = window
        .translate(io_completion_phys, 4096)
        .ok_or("I/O completion queue is outside the PCIe DMA window")?;
    #[cfg(feature = "pi5_nvme_read_sector")]
    let sector_bus = window
        .translate(sector_phys, 4096)
        .ok_or("Sector buffer is outside the PCIe DMA window")?;
    if submission_bus & 0xfff != 0 || completion_bus & 0xfff != 0 || identify_bus & 0xfff != 0 {
        return Err("PCIe DMA bus addresses are not 4 KiB aligned");
    }
    #[cfg(feature = "pi5_nvme_read_sector")]
    if io_submission_bus & 0xfff != 0 || io_completion_bus & 0xfff != 0 || sector_bus & 0xfff != 0 {
        return Err("PCIe I/O DMA bus addresses are not 4 KiB aligned");
    }
    if !confirm_nvme_commands() {
        return Err("NVMe commands skipped because local serial confirmation was not received");
    }

    core::ptr::write_bytes(submission, 0, 4096);
    core::ptr::write_bytes(completion, 0, 4096);
    core::ptr::write_bytes(identify, 0, 4096);
    memory::dma::clean_invalidate_to_poc(submission, 4096)?;
    memory::dma::clean_invalidate_to_poc(completion, 4096)?;
    memory::dma::clean_invalidate_to_poc(identify, 4096)?;
    #[cfg(feature = "pi5_nvme_read_sector")]
    {
        core::ptr::write_bytes(io_submission, 0, 4096);
        core::ptr::write_bytes(io_completion, 0, 4096);
        core::ptr::write_bytes(sector_buffer, 0, 4096);
        memory::dma::clean_invalidate_to_poc(io_submission, 4096)?;
        memory::dma::clean_invalidate_to_poc(io_completion, 4096)?;
        memory::dma::clean_invalidate_to_poc(sector_buffer, 4096)?;
    }

    let timeout_units = ((capability >> 24) & 0xff).max(1);
    let timeout = core::time::Duration::from_millis(timeout_units * 500);
    let write = |offset: usize, value: u32| {
        core::ptr::write_volatile((controller + offset) as *mut u32, value)
    };

    write(0x0c, u32::MAX);
    write(0x24, 0x0001_0001);
    core::ptr::write_volatile((controller + 0x28) as *mut u64, submission_bus);
    core::ptr::write_volatile((controller + 0x30) as *mut u64, completion_bus);
    core::ptr::write_volatile((pci_host + 0x8004) as *mut u16, (pci_command | 4) as u16);
    write(0x14, 0x0046_0001);
    aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);

    let operation = (|| -> Result<u64, &'static str> {
        nvme_wait_ready(controller, true, timeout)?;
        let mut submission_tail = 0usize;
        let mut completion_head = 0usize;
        let mut completion_phase = 1u32;
        core::ptr::write_bytes(identify, 0, 4096);
        memory::dma::clean_invalidate_to_poc(identify, 4096)?;
        nvme_submit_admin(
            controller,
            submission,
            completion,
            doorbell_stride,
            timeout,
            1,
            0x06,
            0,
            identify_bus,
            1,
            0,
            &mut submission_tail,
            &mut completion_head,
            &mut completion_phase,
        )?;
        memory::dma::invalidate_to_poc(identify, 4096)?;
        crate::info!("NVMe Identify Controller completed");
        #[cfg(feature = "pi5_nvme_write_sector")]
        let controller_serial = crate::storage::nvme_controller_identity::controller_serial(
            core::slice::from_raw_parts(identify, 4096),
        );
        #[cfg(feature = "pi5_nvme_write_sector")]
        {
            match &controller_serial {
                Ok(serial) => {
                    let length = serial
                        .iter()
                        .position(|&byte| byte == 0)
                        .unwrap_or(serial.len());
                    let serial = core::str::from_utf8(&serial[..length])
                        .map_err(|_| "NVMe controller serial is not ASCII")?;
                    crate::info!("NVMe namespace 1 controller serial: {}", serial);
                }
                Err(error) => crate::warn!(
                    "NVMe controller serial unavailable for installer use: {:?}",
                    error
                ),
            }
        }
        core::ptr::write_bytes(identify, 0, 4096);
        memory::dma::clean_invalidate_to_poc(identify, 4096)?;
        nvme_submit_admin(
            controller,
            submission,
            completion,
            doorbell_stride,
            timeout,
            2,
            0x06,
            1,
            identify_bus,
            0,
            0,
            &mut submission_tail,
            &mut completion_head,
            &mut completion_phase,
        )?;
        memory::dma::invalidate_to_poc(identify, 4096)?;
        let namespace = crate::storage::nvme_namespace::parse_namespace(
            core::slice::from_raw_parts(identify, 4096),
        )
        .map_err(|error| match error {
            crate::storage::nvme_namespace::NamespaceError::InvalidLength => {
                "Invalid Identify Namespace response length"
            }
            crate::storage::nvme_namespace::NamespaceError::Inactive => {
                "NVMe namespace 1 is inactive"
            }
            crate::storage::nvme_namespace::NamespaceError::InvalidCapacity => {
                "NVMe namespace 1 reports invalid capacity"
            }
            crate::storage::nvme_namespace::NamespaceError::InvalidFormat => {
                "NVMe namespace 1 selects an invalid LBA format"
            }
            crate::storage::nvme_namespace::NamespaceError::UnsupportedBlockSize => {
                "NVMe namespace 1 is not 512-byte block formatted"
            }
            crate::storage::nvme_namespace::NamespaceError::UnsupportedMetadata => {
                "NVMe namespace 1 uses unsupported metadata"
            }
            crate::storage::nvme_namespace::NamespaceError::UnsupportedProtection => {
                "NVMe namespace 1 uses unsupported protection information"
            }
        })?;
        #[cfg(feature = "pi5_nvme_device_access")]
        let namespace_identifiers = if access.is_some() {
            Some(crate::storage::nvme_namespace::namespace_identifiers(
                core::slice::from_raw_parts(identify, 4096),
            )?)
        } else {
            None
        };
        #[cfg(feature = "pi5_nvme_read_sector")]
        {
            let queue_size = (1 << 16) | 1;
            let submission_attributes = (1 << 16) | 1;
            nvme_submit_admin(
                controller,
                submission,
                completion,
                doorbell_stride,
                timeout,
                3,
                0x05,
                0,
                io_completion_bus,
                queue_size,
                1,
                &mut submission_tail,
                &mut completion_head,
                &mut completion_phase,
            )?;
            nvme_submit_admin(
                controller,
                submission,
                completion,
                doorbell_stride,
                timeout,
                4,
                0x01,
                0,
                io_submission_bus,
                queue_size,
                submission_attributes,
                &mut submission_tail,
                &mut completion_head,
                &mut completion_phase,
            )?;
            let mut reader = NvmeSectorReader {
                controller,
                submission: io_submission,
                completion: io_completion,
                sector_buffer,
                sector_bus,
                doorbell_stride,
                timeout,
                sectors: namespace.sectors,
                submission_tail: 0,
                completion_head: 0,
                completion_phase: 1,
                command_id: 1,
            };
            #[cfg(feature = "pi5_nvme_device_access")]
            if let Some(callback) = access.as_mut() {
                let serial = controller_serial.map_err(|_| "NVMe controller serial unavailable")?;
                let identifiers =
                    namespace_identifiers.ok_or("NVMe namespace identifiers unavailable")?;
                let mut session = NvmeDeviceSession {
                    reader: &mut reader,
                    serial,
                    namespace_identifiers: identifiers,
                    admin_submission: submission,
                    admin_completion: completion,
                    identify,
                    identify_bus,
                    admin_tail: submission_tail,
                    admin_head: completion_head,
                    admin_phase: completion_phase,
                    admin_command_id: 5,
                    failed: false,
                };
                callback(&mut session)?;
                if session.failed {
                    return Err("NVMe session had an I/O failure");
                }
                return Ok(namespace.sectors);
            }
            let mut mbr = [0u8; 512];
            crate::filesystem::SectorRead::read_sector(&mut reader, 0, &mut mbr)?;
            let mbr_signature = mbr[510] == 0x55 && mbr[511] == 0xaa;
            let partitions = crate::filesystem::gpt::inspect(
                &mut reader,
                crate::filesystem::gpt::Selector::Index(0),
            )?;
            crate::info!("NVMe namespace 1 read-only partition probe: MBR signature valid: {}, GPT entries: {}",
                mbr_signature, partitions.count);
            if let Some(partition) = partitions.first {
                crate::info!(
                    "NVMe GPT entry {} spans LBAs {}..{}",
                    partition.index,
                    partition.first_lba,
                    partition.last_lba
                );
            }
            #[cfg(feature = "pi5_nvme_model_partition_probe")]
            {
                let mut source =
                    crate::filesystem::partition_model_source::PartitionModelSource::open(
                        &mut reader,
                    )?;
                let metadata = model_format::inspect(&mut source).map_err(|error| {
                    crate::warn!(
                        "NVMe model partition metadata inspection failed: {:?}",
                        error
                    );
                    "Model partition metadata inspection failed"
                })?;
                crate::info!(
                    "NVMe model partition: name={:?}, architecture={:?}, tensors={}, entries={}, bytes={}",
                    metadata.name(), metadata.architecture(), metadata.tensor_count,
                    metadata.metadata_count, model_compute::ModelSource::len(&source)
                );
                let offset = model_format::inspect_tensors(&mut source, &metadata, |_| {})
                    .map_err(|error| {
                        crate::warn!("NVMe model partition tensor inspection failed: {:?}", error);
                        "Model partition tensor inspection failed"
                    })?;
                if offset > model_compute::ModelSource::len(&source) {
                    return Err("Model tensor data offset exceeds payload length");
                }
                crate::info!("Model tensor data starts at byte {}; weights and compatibility not validated; no inference performed", offset);
            }
            #[cfg(feature = "pi5_nvme_filesystem_probe")]
            {
                let filesystem = crate::filesystem::Filesystem::mount(&mut reader)?;
                crate::info!("NVMe RustyPi5FS mounted read-only for UID/GID 1000; root entries:");
                filesystem.list(
                    &mut reader,
                    0,
                    crate::filesystem::Identity {
                        uid: 1000,
                        gid: 1000,
                    },
                    |entry| crate::info!("  {:?}", entry),
                )?;
                let user = crate::filesystem::Identity {
                    uid: 1000,
                    gid: 1000,
                };
                let inode = filesystem.lookup(&mut reader, 0, b"/etc/os-release", user)?;
                let mut contents = [0u8; 256];
                let count = filesystem.read_file_at(&mut reader, inode, user, 0, &mut contents)?;
                crate::info!(
                    "NVMe /etc/os-release prefix ({} bytes): {:?}",
                    count,
                    &contents[..count]
                );
                #[cfg(feature = "pi5_nvme_model_probe")]
                {
                    let mut source = crate::filesystem::model_source::FileModelSource::open(
                        &filesystem,
                        &mut reader,
                        0,
                        b"/home/usera/model.gguf",
                        user,
                    )?;
                    let metadata = model_format::inspect(&mut source).map_err(|error| {
                        crate::warn!("NVMe GGUF metadata inspection failed: {:?}", error);
                        "Model metadata inspection failed"
                    })?;
                    crate::info!(
                        "NVMe GGUF metadata: name={:?}, architecture={:?}, tensors={}, entries={}",
                        metadata.name(),
                        metadata.architecture(),
                        metadata.tensor_count,
                        metadata.metadata_count
                    );
                    let tensor_data_offset = model_format::inspect_tensors(
                        &mut source,
                        &metadata,
                        |_| {},
                    )
                    .map_err(|error| {
                        crate::warn!("NVMe GGUF tensor directory inspection failed: {:?}", error);
                        "Model tensor directory inspection failed"
                    })?;
                    if tensor_data_offset > model_compute::ModelSource::len(&source) {
                        return Err("Model tensor data offset exceeds file length");
                    }
                    crate::info!(
                        "NVMe GGUF tensor directory parsed; tensor data starts at byte {}",
                        tensor_data_offset
                    );
                    crate::info!("Tensor sizes, weights, overlap and model compatibility have not been validated; no inference performed");
                }
                crate::info!(
                    "NVMe RustyPi5FS read-only probe complete; namespace sectors: {}",
                    namespace.sectors
                );
            }
        }
        Ok(namespace.sectors)
    })();

    write(0x14, 0);
    aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::OSHST);
    if let Err(error) = nvme_wait_ready(controller, false, timeout) {
        NVME_SHUTDOWN_FAILED.store(true, Ordering::Release);
        core::ptr::write_volatile((pci_host + 0x8004) as *mut u16, pci_command as u16);
        aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::SY);
        if let Err(operation_error) = operation {
            crate::warn!(
                "NVMe operation also failed before shutdown: {}",
                operation_error
            );
        }
        return Err(error);
    }
    core::ptr::write_volatile((pci_host + 0x8004) as *mut u16, pci_command as u16);
    aarch64_cpu::asm::barrier::dsb(aarch64_cpu::asm::barrier::SY);
    let sectors = operation?;
    crate::info!(
        "NVMe namespace 1: {} 512-byte sectors identified; controller stopped",
        sectors
    );
    Ok(())
}

/// Inspect the firmware-configured Pi 5 external PCIe root port.
///
/// This does not initialize the host. It issues no NVMe commands unless the
/// `pi5_nvme_identify` feature is enabled; `pi5_nvme_read_sector` additionally
/// reads namespace 1 LBA 0 and validates the primary GPT. It writes the host's configuration-space
/// selector, reads PCI configuration and walks the assigned
/// bus tree. NVMe registers are read only for a directly attached endpoint;
/// downstream BAR routing is not validated.
///
/// # Safety
///
/// A local serial confirmation gates NVMe commands when the Identify feature is
/// enabled, but does not authenticate an administrator or establish exclusive
/// device ownership. The caller must guarantee that the host at the reference
/// BCM2712 address is powered, accessible, exclusively owned and configured by firmware,
/// including a functioning configuration-error response and the reference
/// outbound address window. The endpoint must be quiescent and all its DMA
/// stopped before kernel entry. An inaccessible or unstable host or endpoint
/// can fault or hang the CPU even when the link status is checked.
#[cfg(all(feature = "bsp_rpi5", feature = "pi5_pcie_probe"))]
pub unsafe fn probe_firmware_pcie(
    dma_window: Option<crate::device_tree::PcieDmaWindow>,
) -> Result<(), &'static str> {
    probe_firmware_pcie_inner(
        dma_window,
        #[cfg(feature = "pi5_nvme_device_access")]
        None,
    )
}

/// Run a scoped operation on the firmware-configured NVMe namespace 1.
///
/// This is experimental and does not provide authorization or authenticate the
/// drive. A nonzero namespace NGUID or EUI-64 is required and rechecked with
/// serial and capacity, but these device-reported values are not authenticated.
/// No writes occur unless the callback explicitly requests them. A callback
/// error is propagated after shutdown; a shutdown error takes precedence and
/// disables further NVMe access for this boot.
///
/// # Safety
///
/// The caller must satisfy all safety requirements of `probe_firmware_pcie`,
/// own the namespace exclusively for the entire call, and ensure the callback
/// authorizes and confines any destructive writes. DMA and NVMe write handling
/// have not been validated on Pi 5 hardware.
#[cfg(feature = "pi5_nvme_device_access")]
pub unsafe fn with_nvme_namespace(
    dma_window: Option<crate::device_tree::PcieDmaWindow>,
    callback: &mut dyn FnMut(&mut NvmeDeviceSession<'_>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    probe_firmware_pcie_inner(dma_window, Some(callback))
}

#[cfg(all(feature = "bsp_rpi5", feature = "pi5_pcie_probe"))]
unsafe fn probe_firmware_pcie_inner(
    dma_window: Option<crate::device_tree::PcieDmaWindow>,
    #[cfg(feature = "pi5_nvme_device_access")] access: Option<
        &mut dyn FnMut(&mut NvmeDeviceSession<'_>) -> Result<(), &'static str>,
    >,
) -> Result<(), &'static str> {
    use crate::memory::{Address, Physical};
    use aarch64_cpu::asm::barrier;

    let descriptor = MMIODescriptor::new(
        Address::<Physical>::new(crate::device_tree::PI5_PCIE_HOST_BASE as usize),
        crate::device_tree::PI5_PCIE_HOST_SIZE as usize,
    );
    let base = memory::mmu::kernel_map_mmio("Pi 5 external PCIe host", &descriptor)?.as_usize();
    let read = |offset: usize| core::ptr::read_volatile((base + offset) as *const u32);

    crate::warn!("Pi 5 PCIe diagnostic assumes firmware configured and quiesced the external host");
    if let Some(window) = dma_window {
        crate::info!(
            "Pi 5 PCIe1 DMA range: PCI {:#018x} -> physical {:#018x}, size {:#x}",
            window.bus_start,
            window.physical_start,
            window.size
        );
    } else {
        crate::warn!("Pi 5 PCIe1 DMA range is not validated from the live firmware DTB");
    }
    let status = read(0x4068);
    if status == u32::MAX {
        return Err("host status is inaccessible");
    }
    if status & 0x80 == 0 {
        return Err("host is not in root-port mode");
    }
    if status & 0x30 != 0x30 {
        return Err("link is not active; host initialization is not implemented");
    }
    core::ptr::write_volatile((base + 0x9000) as *mut u32, 0);
    barrier::dsb(barrier::SY);
    let buses = read(0x8000 + 0x18);
    let primary = buses & 0xff;
    let secondary = (buses >> 8) & 0xff;
    let subordinate = (buses >> 16) & 0xff;
    if secondary == 0 || secondary <= primary || subordinate < secondary {
        return Err("firmware did not configure a valid downstream bus");
    }

    let status = read(0x4068);
    if status == u32::MAX || status & 0x30 != 0x30 {
        return Err("host became inaccessible or link went down before endpoint access");
    }

    const MAX_SCANNED_BUSES: usize = 32;
    let mut pending_buses = [0u8; MAX_SCANNED_BUSES];
    let mut visited_buses = [false; 256];
    let mut pending_count = 1usize;
    let mut pending_index = 0usize;
    pending_buses[0] = secondary as u8;
    visited_buses[secondary as usize] = true;
    let mut nvme_endpoint = None;

    while pending_index < pending_count {
        let bus = u32::from(pending_buses[pending_index]);
        pending_index += 1;
        for slot in 0u32..32 {
            let selector = (bus << 20) | (slot << 15);
            core::ptr::write_volatile((base + 0x9000) as *mut u32, selector);
            barrier::dsb(barrier::SY);
            let identity = read(0x8000);
            if identity & 0xffff == 0xffff || identity & 0xffff == 0 {
                continue;
            }
            let header = read(0x800c);
            let functions = if header & (1 << 23) != 0 { 8 } else { 1 };
            for function in 0u32..functions {
                let selector = (bus << 20) | (slot << 15) | (function << 12);
                core::ptr::write_volatile((base + 0x9000) as *mut u32, selector);
                barrier::dsb(barrier::SY);
                let identity = read(0x8000);
                if identity & 0xffff == 0xffff || identity & 0xffff == 0 {
                    continue;
                }
                let class = read(0x8008) >> 8;
                if class == 0xff_ffff {
                    continue;
                }
                crate::info!(
                    "Pi 5 PCIe {:02x}:{:02x}.{} vendor {:04x} device {:04x} class {:06x}",
                    bus,
                    slot,
                    function,
                    identity & 0xffff,
                    identity >> 16,
                    class
                );
                if class == 0x010802 {
                    #[cfg(feature = "pi5_nvme_device_access")]
                    if access.is_some() && nvme_endpoint.is_some() {
                        return Err("Multiple NVMe controllers detected; target selection is not implemented");
                    }
                    if nvme_endpoint.is_none() {
                        nvme_endpoint = Some((bus, slot, function));
                    }
                }
                if class == 0x060400 {
                    let bridge_buses = read(0x8018);
                    let bridge_secondary = ((bridge_buses >> 8) & 0xff) as usize;
                    let bridge_subordinate = ((bridge_buses >> 16) & 0xff) as usize;
                    if bridge_secondary > bus as usize
                        && bridge_secondary <= bridge_subordinate
                        && bridge_subordinate <= subordinate as usize
                        && !visited_buses[bridge_secondary]
                    {
                        if pending_count == MAX_SCANNED_BUSES {
                            return Err("firmware PCI topology exceeds the bounded bus scan");
                        }
                        visited_buses[bridge_secondary] = true;
                        pending_buses[pending_count] = bridge_secondary as u8;
                        pending_count += 1;
                    }
                }
            }
        }
    }

    let (nvme_bus, nvme_slot, nvme_function) =
        nvme_endpoint.ok_or("no firmware-enumerated NVMe endpoint was found")?;
    if nvme_bus != secondary {
        return Err(
            "NVMe endpoint is behind a bridge; downstream BAR routing is not yet validated",
        );
    }
    let selector = (nvme_bus << 20) | (nvme_slot << 15) | (nvme_function << 12);
    core::ptr::write_volatile((base + 0x9000) as *mut u32, selector);
    barrier::dsb(barrier::SY);
    crate::info!(
        "Pi 5 PCIe: selected NVMe controller {:02x}:{:02x}.{}",
        nvme_bus,
        nvme_slot,
        nvme_function
    );

    let endpoint_header = read(0x800c);
    if (endpoint_header >> 16) & 0x7f != 0 {
        return Err("NVMe endpoint does not have a type 0 PCI header");
    }
    let command = read(0x8004) & 0xffff;
    if command == 0xffff || command & 2 == 0 {
        return Err("NVMe memory decoding is not enabled by firmware");
    }
    if command & 4 != 0 {
        return Err("NVMe bus mastering is enabled; refusing register access");
    }
    core::ptr::write_volatile((base + 0x9000) as *mut u32, 0);
    barrier::dsb(barrier::SY);
    let root_command = read(0x8004) & 0xffff;
    if root_command == 0xffff || root_command & 2 == 0 {
        return Err("root port memory decoding is inaccessible or disabled");
    }
    let bridge_window = read(0x8020);
    core::ptr::write_volatile((base + 0x9000) as *mut u32, selector);
    barrier::dsb(barrier::SY);
    let bar_low = read(0x8010);
    if bar_low == u32::MAX || (bar_low & 0xf != 0 && bar_low & 0xf != 4) {
        return Err("unsupported NVMe BAR0 type");
    }
    if bar_low & 4 != 0 && read(0x8014) != 0 {
        return Err("NVMe BAR0 is outside the 32-bit PCI window");
    }
    let bar = u64::from(bar_low & !0xf);
    let bar_end = bar
        .checked_add(0x1_0000)
        .ok_or("NVMe BAR address overflow")?;
    if bar == 0 || bar_end > 0x1_0000_0000 {
        return Err("NVMe BAR0 is unassigned or outside the reference PCI window");
    }
    let bridge_start = u64::from(bridge_window & 0xfff0) << 16;
    let bridge_end = u64::from(bridge_window & 0xfff0_0000) + 0x10_0000;
    if bar < bridge_start || bar_end > bridge_end {
        return Err("NVMe BAR0 is outside the root bridge memory window");
    }

    // Confirm an existing host window translates the reference non-prefetchable range.
    let mut physical = None;
    for index in 0..4 {
        let base_limit = read(0x4070 + index * 4);
        let cpu_start = ((u64::from(read(0x4080 + index * 8) & 0xff) << 12)
            | u64::from((base_limit >> 4) & 0xfff))
            << 20;
        let cpu_end = (((u64::from(read(0x4084 + index * 8) & 0xff) << 12)
            | u64::from((base_limit >> 20) & 0xfff))
            + 1)
            << 20;
        let pci_start =
            (u64::from(read(0x4010 + index * 8)) << 32) | u64::from(read(0x400c + index * 8));
        if cpu_start < 0x1b_0000_0000
            || cpu_end > 0x1c_0000_0000
            || cpu_start >= cpu_end
            || pci_start > bar
        {
            continue;
        }
        let translated = match cpu_start.checked_add(bar - pci_start) {
            Some(address) => address,
            None => continue,
        };
        if translated != 0x1b_0000_0000 + bar
            || translated
                .checked_add(0x1_0000)
                .map_or(true, |end| end > cpu_end)
        {
            continue;
        }
        if physical.replace(translated).is_some() {
            return Err("multiple host windows cover NVMe BAR0");
        }
    }
    let physical = physical.ok_or("no compatible host window covers NVMe BAR0")?;
    let descriptor = MMIODescriptor::new(Address::<Physical>::new(physical as usize), 0x1_0000);
    let nvme =
        memory::mmu::kernel_map_mmio("Pi 5 NVMe controller registers", &descriptor)?.as_usize();
    let nvme_read = |offset: usize| core::ptr::read_volatile((nvme + offset) as *const u32);
    let status = read(0x4068);
    if status == u32::MAX || status & 0x30 != 0x30 {
        return Err("host became inaccessible or link went down before NVMe register access");
    }
    let capability = u64::from(nvme_read(0)) | (u64::from(nvme_read(4)) << 32);
    let version = nvme_read(8);
    let config = nvme_read(0x14);
    let controller_status = nvme_read(0x1c);
    if capability == u64::MAX
        || version == 0
        || version == u32::MAX
        || config == u32::MAX
        || controller_status == u32::MAX
    {
        return Err("NVMe registers returned invalid data");
    }
    crate::info!(
        "NVMe version {}.{}.{}; CAP {:#018x}; CC {:#010x}; CSTS {:#010x}",
        version >> 16,
        (version >> 8) & 0xff,
        version & 0xff,
        capability,
        config,
        controller_status
    );
    crate::info!(
        "NVMe maximum queue entries {}; page-size exponents {}..{}; doorbell stride {}",
        (capability & 0xffff) + 1,
        (capability >> 48) & 0xf,
        (capability >> 52) & 0xf,
        4u64 << ((capability >> 32) & 0xf)
    );
    #[cfg(feature = "pi5_nvme_identify")]
    identify_nvme(
        capability,
        config,
        controller_status,
        command,
        base,
        nvme,
        dma_window,
        #[cfg(feature = "pi5_nvme_device_access")]
        access,
    )?;
    Ok(())
}

/// Minimal code needed to bring up the console in QEMU (for testing only). This is often less steps
/// than on real hardware due to QEMU's abstractions.
#[cfg(feature = "test_build")]
pub fn qemu_bring_up_console() {
    use crate::{cpu, driver::interface::DeviceDriver};

    unsafe {
        instantiate_uart().unwrap_or_else(|_| cpu::qemu_exit_failure());
        let uart = PL011_UART.assume_init_ref();
        uart.init().unwrap_or_else(|_| cpu::qemu_exit_failure());
        console::register_console(uart);
    };
}
