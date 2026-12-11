// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded polling of the QEMU PS/2 auxiliary mouse.

use super::{read_port, write_port};

pub(super) struct Mouse {
    ready: bool,
    packet: [u8; 3],
    used: usize,
    dx: i32,
    dy: i32,
    buttons: u8,
    clicked: bool,
    changed: bool,
}

impl Mouse {
    pub const fn new() -> Self {
        Self {
            ready: false,
            packet: [0; 3],
            used: 0,
            dx: 0,
            dy: 0,
            buttons: 0,
            clicked: false,
            changed: false,
        }
    }

    pub unsafe fn init(&mut self) -> Result<(), &'static str> {
        if self.ready {
            return Ok(());
        }
        command(0xA8)?;
        command(0x20)?;
        let config = read_response(false)?;
        command(0x60)?;
        data((config & !0x22) | 0x00)?;
        command(0xD4)?;
        data(0xF4)?;
        if read_response(true)? != 0xFA {
            return Err("PS/2 mouse did not acknowledge enable");
        }
        self.ready = true;
        Ok(())
    }

    pub fn push(&mut self, byte: u8) -> bool {
        if !self.ready {
            return false;
        }
        if self.used == 0 && byte & 8 == 0 {
            return false;
        }
        self.packet[self.used] = byte;
        self.used += 1;
        if self.used != 3 {
            return false;
        }
        self.used = 0;
        let flags = self.packet[0];
        let dx = if flags & 0x40 != 0 {
            if flags & 0x10 != 0 {
                -255
            } else {
                255
            }
        } else {
            self.packet[1] as i32 - if flags & 0x10 != 0 { 256 } else { 0 }
        };
        let dy = if flags & 0x80 != 0 {
            if flags & 0x20 != 0 {
                -255
            } else {
                255
            }
        } else {
            self.packet[2] as i32 - if flags & 0x20 != 0 { 256 } else { 0 }
        };
        self.dx = self.dx.saturating_add(dx).clamp(-4096, 4096);
        self.dy = self.dy.saturating_sub(dy).clamp(-4096, 4096);
        self.clicked |= self.buttons & 1 == 0 && flags & 1 != 0;
        self.buttons = flags & 7;
        self.changed = true;
        true
    }

    pub fn take(&mut self) -> Option<(i32, i32, u8, bool)> {
        if !self.changed {
            return None;
        }
        let result = (self.dx, self.dy, self.buttons, self.clicked);
        self.dx = 0;
        self.dy = 0;
        self.clicked = false;
        self.changed = false;
        Some(result)
    }
}

unsafe fn wait_write() -> Result<(), &'static str> {
    for _ in 0..1_000_000 {
        if read_port(0x64) & 2 == 0 {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("PS/2 controller write timed out")
}
unsafe fn command(value: u8) -> Result<(), &'static str> {
    wait_write()?;
    write_port(0x64, value);
    Ok(())
}
unsafe fn data(value: u8) -> Result<(), &'static str> {
    wait_write()?;
    write_port(0x60, value);
    Ok(())
}
unsafe fn read_response(auxiliary: bool) -> Result<u8, &'static str> {
    for _ in 0..1_000_000 {
        let status = read_port(0x64);
        if status & 1 != 0 {
            let value = read_port(0x60);
            if status & 0xC0 != 0 {
                return Err("PS/2 controller reported an error");
            }
            if (status & 0x20 != 0) == auxiliary {
                return Ok(value);
            }
        }
        core::hint::spin_loop();
    }
    Err("PS/2 controller response timed out")
}
