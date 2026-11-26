// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

//! BCM driver top level.

#[path = "bcm/jtag_bcm2xxx_gpio.rs"]
mod bcm2xxx_gpio;
#[path = "bcm/jtag_bcm2xxx_pl011_uart.rs"]
mod bcm2xxx_pl011_uart;

pub use bcm2xxx_gpio::*;
pub use bcm2xxx_pl011_uart::*;
