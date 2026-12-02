// SPDX-License-Identifier: MIT OR Apache-2.0

//! Explicit cache maintenance for non-coherent device DMA.

use aarch64_cpu::asm::barrier;
use core::arch::asm;

#[derive(Clone, Copy)]
enum CacheOperation {
    Clean,
    CleanInvalidate,
    Invalidate,
}

fn cache_line_size() -> Result<usize, &'static str> {
    let ctr: u64;
    unsafe {
        asm!(
            "mrs {value}, ctr_el0",
            value = out(reg) ctr,
            options(nomem, nostack, preserves_flags)
        );
    }
    let dminline = ((ctr >> 16) & 0xf) as u32;
    let line_size = 4usize
        .checked_shl(dminline)
        .ok_or("Invalid D-cache line size")?;
    if line_size < 16 || !line_size.is_power_of_two() {
        return Err("Unsupported D-cache line size");
    }
    Ok(line_size)
}

unsafe fn maintain_range(
    start: *const u8,
    size: usize,
    operation: CacheOperation,
) -> Result<(), &'static str> {
    if size == 0 {
        barrier::dsb(barrier::OSH);
        return Ok(());
    }
    let line_size = cache_line_size()?;
    let address = start as usize;
    let end = address.checked_add(size).ok_or("DMA range overflow")?;
    let first_line = address & !(line_size - 1);
    let end_line = end.checked_add(line_size - 1).ok_or("DMA range overflow")? & !(line_size - 1);
    let mut line = first_line;
    while line < end_line {
        match operation {
            CacheOperation::Clean => {
                asm!("dc cvac, {address}", address = in(reg) line, options(nostack, preserves_flags));
            }
            CacheOperation::CleanInvalidate => {
                asm!("dc civac, {address}", address = in(reg) line, options(nostack, preserves_flags));
            }
            CacheOperation::Invalidate => {
                asm!("dc ivac, {address}", address = in(reg) line, options(nostack, preserves_flags));
            }
        }
        line = line.checked_add(line_size).ok_or("DMA range overflow")?;
    }
    barrier::dsb(barrier::OSH);
    Ok(())
}

/// Clean CPU writes to the point of coherency before a device reads the buffer.
///
/// # Safety
///
/// The range must be mapped normal memory and must not be concurrently modified
/// while the device reads it.
pub unsafe fn clean_to_poc(start: *const u8, size: usize) -> Result<(), &'static str> {
    maintain_range(start, size, CacheOperation::Clean)
}

/// Clean and invalidate a range before a device writes into it.
///
/// # Safety
///
/// The range must be mapped normal memory, and CPU code must not access it until
/// device writes have completed and the range has been invalidated again.
pub unsafe fn clean_invalidate_to_poc(start: *const u8, size: usize) -> Result<(), &'static str> {
    maintain_range(start, size, CacheOperation::CleanInvalidate)
}

/// Invalidate a range after a device has written it.
///
/// # Safety
///
/// The device must have stopped writing the range, and no dirty CPU data may
/// share any affected cache line.
pub unsafe fn invalidate_to_poc(start: *const u8, size: usize) -> Result<(), &'static str> {
    maintain_range(start, size, CacheOperation::Invalidate)
}
