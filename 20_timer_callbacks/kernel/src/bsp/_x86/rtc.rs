// SPDX-License-Identifier: MIT OR Apache-2.0

//! QEMU PC CMOS real-time clock. QEMU must be configured with a UTC RTC.

use crate::{
    calendar::DateTime,
    synchronization::{interface::Mutex, SpinLock},
};

static CMOS: SpinLock<()> = SpinLock::new(());

#[derive(Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    second: u8,
    minute: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
    century: u8,
    status: u8,
}

unsafe fn read(register: u8) -> u8 {
    let value: u8;
    core::arch::asm!("out dx, al", in("dx") 0x70u16, in("al") register, options(nomem, nostack, preserves_flags));
    core::arch::asm!("in al, dx", in("dx") 0x71u16, out("al") value, options(nomem, nostack, preserves_flags));
    value
}

unsafe fn snapshot() -> Snapshot {
    Snapshot {
        second: read(0),
        minute: read(2),
        hour: read(4),
        day: read(7),
        month: read(8),
        year: read(9),
        century: read(0x32),
        status: read(0x0b),
    }
}

fn decode(value: u8, binary: bool) -> Result<u8, &'static str> {
    if binary {
        return Ok(value);
    }
    let hi = value >> 4;
    let lo = value & 15;
    if hi > 9 || lo > 9 {
        return Err("Invalid RTC BCD value");
    }
    Ok(hi * 10 + lo)
}

/// Read a stable QEMU PC RTC value. Returns an error if unavailable or invalid.
///
/// This is wall-clock time, not a monotonic timer or an authenticated clock.
/// QEMU's configured RTC base must be UTC; this does not set the RTC.
pub fn now() -> Result<DateTime, &'static str> {
    CMOS.lock(|_| unsafe {
        for _ in 0..10_000 {
            if read(0x0a) & 0x80 != 0 {
                continue;
            }
            let first = snapshot();
            if read(0x0a) & 0x80 != 0 {
                continue;
            }
            let second = snapshot();
            if read(0x0a) & 0x80 != 0 || first != second {
                continue;
            }
            if read(0x0d) & 0x80 == 0 {
                return Err("RTC reports invalid battery or time");
            }
            let binary = first.status & 4 != 0;
            let hour24 = first.status & 2 != 0;
            let pm = first.hour & 0x80 != 0;
            let mut hour = decode(first.hour & 0x7f, binary)?;
            if !hour24 {
                if hour == 0 || hour > 12 {
                    return Err("Invalid RTC hour");
                }
                hour = hour % 12 + if pm { 12 } else { 0 };
            } else if pm {
                return Err("Invalid RTC 24-hour value");
            }
            let year = decode(first.year, binary)? as u16;
            let century = decode(first.century, binary)? as u16;
            return DateTime {
                year: century * 100 + year,
                month: decode(first.month, binary)?,
                day: decode(first.day, binary)?,
                hour,
                minute: decode(first.minute, binary)?,
                second: decode(first.second, binary)?,
            }
            .validate();
        }
        Err("RTC did not provide a stable reading")
    })
}
