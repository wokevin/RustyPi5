// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! Top-level BSP file for the Raspberry Pi 3 and 4.

#[path = "raspberrypi/jtag_raspberrypi_cpu.rs"]
pub mod cpu;
#[path = "raspberrypi/jtag_raspberrypi_driver.rs"]
pub mod driver;
#[path = "raspberrypi/jtag_raspberrypi_memory.rs"]
pub mod memory;
