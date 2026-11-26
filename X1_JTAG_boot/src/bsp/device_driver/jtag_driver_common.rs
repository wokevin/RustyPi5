// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2020-2023 Andre Richter <andre.o.richter@gmail.com>

//! Common device driver code.

use core::{marker::PhantomData, ops};

//--------------------------------------------------------------------------------------------------
// Public Definitions
//--------------------------------------------------------------------------------------------------

/// A typed view over a memory-mapped hardware register block.
///
/// The wrapper stores an address rather than owning the registers; dereferencing it creates a
/// shared reference to the register block at that address.
pub struct MMIODerefWrapper<T> {
    start_addr: usize,
    phantom: PhantomData<fn() -> T>,
}

//--------------------------------------------------------------------------------------------------
// Public Code
//--------------------------------------------------------------------------------------------------

impl<T> MMIODerefWrapper<T> {
    /// Create a typed view of an MMIO register block.
    ///
    /// # Safety
    ///
    /// `start_addr` must be aligned and valid for a `T` register block for every use of the
    /// wrapper. The address must refer to the intended device mapping, and accesses through the
    /// resulting shared reference must obey the hardware's register-access rules.
    pub const unsafe fn new(start_addr: usize) -> Self {
        Self {
            start_addr,
            phantom: PhantomData,
        }
    }
}

impl<T> ops::Deref for MMIODerefWrapper<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        // SAFETY: `new` requires the address to remain aligned and valid for `T` while this
        // wrapper is used; register accesses themselves are provided by the register types.
        unsafe { &*(self.start_addr as *const _) }
    }
}
