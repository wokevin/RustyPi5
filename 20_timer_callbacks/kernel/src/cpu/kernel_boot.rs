// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2021-2023 Andre Richter <andre.o.richter@gmail.com>

//! Boot code.

#[cfg(target_arch = "aarch64")]
#[path = "../_arch/aarch64/cpu/kernel_aarch64_boot.rs"]
mod arch_boot;

#[cfg(target_arch = "x86_64")]
#[path = "../_arch/x86_64/cpu/kernel_x86_64_boot.rs"]
mod arch_boot;

#[cfg(target_arch = "aarch64")]
pub use arch_boot::{firmware_boot_argument, firmware_boot_argument_size};
