// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded request state, independent of the shell's input and output.

pub const CAPACITY: usize = 2048;

/// One nonpersistent request. This is not a model or a generated proposal.
pub struct Request {
    bytes: [u8; CAPACITY],
    length: usize,
}

impl Request {
    /// Construct an empty request.
    pub const fn new() -> Self {
        Self {
            bytes: [0; CAPACITY],
            length: 0,
        }
    }

    /// Discard the request logically; this does not securely erase memory.
    #[link_section = ".user_text"]
    pub fn clear(&mut self) {
        self.length = 0;
    }

    /// Return the stored bytes and their length, valid until the next mutation.
    #[link_section = ".user_text"]
    pub fn contents(&self) -> (*const u8, usize) {
        (self.bytes.as_ptr(), self.length)
    }

    /// Append a line and CRLF, or leave the request unchanged if it will not fit.
    ///
    /// # Safety
    ///
    /// `line` must be readable for `length` bytes and must not overlap `self`.
    #[link_section = ".user_text"]
    pub unsafe fn append(&mut self, line: *const u8, length: usize) -> bool {
        let remaining = CAPACITY - self.length;
        if length > remaining || remaining - length < 2 {
            return false;
        }
        let target = self.bytes.as_mut_ptr().add(self.length);
        let mut index = 0;
        while index < length {
            // Avoid lowering this copy to a supervisor-only memcpy in the x86 demo.
            target.add(index).write_volatile(line.add(index).read());
            index += 1;
        }
        target.add(length).write(b'\r');
        target.add(length + 1).write(b'\n');
        self.length += length + 2;
        true
    }
}
