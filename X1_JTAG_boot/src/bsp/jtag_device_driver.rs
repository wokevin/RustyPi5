// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! Device driver.

#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
#[path = "device_driver/jtag_bcm.rs"]
mod bcm;
#[path = "device_driver/jtag_driver_common.rs"]
mod common;

#[cfg(any(feature = "bsp_rpi3", feature = "bsp_rpi4"))]
pub use bcm::*;
