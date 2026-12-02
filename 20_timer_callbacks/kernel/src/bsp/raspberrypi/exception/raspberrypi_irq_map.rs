// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2020-2023 Andre Richter <andre.o.richter@gmail.com>

//! BSP asynchronous exception handling.

use crate::bsp;

//--------------------------------------------------------------------------------------------------
// Public Definitions
//--------------------------------------------------------------------------------------------------

/// Export for reuse by the generic IRQ management module.
pub use bsp::device_driver::IRQNumber;

/// The IRQ map.
#[cfg(feature = "bsp_rpi3")]
pub mod irq_map {
    use super::bsp::device_driver::{IRQNumber, LocalIRQ, PeripheralIRQ};

    /// The non-secure physical timer IRQ number.
    pub const ARM_NS_PHYSICAL_TIMER: IRQNumber = IRQNumber::Local(LocalIRQ::new(1));

    pub(in crate::bsp) const PL011_UART: IRQNumber = IRQNumber::Peripheral(PeripheralIRQ::new(57));

    /// DWC2 USB controller IRQ number (BCM2837 peripheral IRQ 9).
    pub(in crate::bsp) const USB: IRQNumber = IRQNumber::Peripheral(PeripheralIRQ::new(9));
}

/// The IRQ map.
#[cfg(any(feature = "bsp_rpi4", feature = "bsp_rpi5"))]
pub mod irq_map {
    use super::bsp::device_driver::IRQNumber;

    /// The non-secure physical timer IRQ number.
    pub const ARM_NS_PHYSICAL_TIMER: IRQNumber = IRQNumber::new(30);

    // Pi 5 debug UART is GIC SPI 121, whose interrupt ID is 32 + 121.
    // Pi 4's existing PL011 mapping also uses interrupt ID 153.
    pub(in crate::bsp) const PL011_UART: IRQNumber = IRQNumber::new(153);
}
