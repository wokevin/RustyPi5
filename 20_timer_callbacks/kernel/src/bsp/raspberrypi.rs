// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! Top-level BSP file for the Raspberry Pi 3 and 4.

#[path = "raspberrypi/kernel_raspberrypi_cpu.rs"]
pub mod cpu;
#[path = "raspberrypi/kernel_raspberrypi_driver.rs"]
pub mod driver;
#[path = "raspberrypi/raspberrypi_exception.rs"]
pub mod exception;
#[path = "raspberrypi/kernel_raspberrypi_memory.rs"]
pub mod memory;

//--------------------------------------------------------------------------------------------------
// Public Code
//--------------------------------------------------------------------------------------------------

/// Board identification.
pub fn board_name() -> &'static str {
    #[cfg(feature = "bsp_rpi3")]
    {
        "Raspberry Pi 3"
    }

    #[cfg(feature = "bsp_rpi4")]
    {
        "Raspberry Pi 4"
    }

    #[cfg(feature = "bsp_rpi5")]
    {
        "Raspberry Pi 5"
    }
}
