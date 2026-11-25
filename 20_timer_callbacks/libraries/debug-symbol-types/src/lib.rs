// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2022-2023 Andre Richter <andre.o.richter@gmail.com>

//! Types for implementing debug symbol support.

#![no_std]

use core::ops::Range;

/// A named, half-open address range used to resolve kernel debug symbols.
///
/// The range end is computed as `start + size`; callers must provide values
/// whose sum fits in `usize`.
#[repr(C)]
#[derive(Clone)]
pub struct Symbol {
    addr_range: Range<usize>,
    name: &'static str,
}

impl Symbol {
    /// Create a symbol covering `start..start + size`.
    ///
    /// `name` must remain available for the program's lifetime. The range is
    /// half-open, so its end address is not included by [`contains`](Self::contains).
    pub const fn new(start: usize, size: usize, name: &'static str) -> Symbol {
        Symbol {
            addr_range: Range {
                start,
                end: start + size,
            },
            name,
        }
    }

    /// Return whether `addr` lies in this symbol's half-open address range.
    pub fn contains(&self, addr: usize) -> bool {
        self.addr_range.contains(&addr)
    }

    /// Return the symbol's statically stored name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Return the number of addresses covered by the symbol.
    pub fn size(&self) -> usize {
        self.addr_range.end - self.addr_range.start
    }
}
