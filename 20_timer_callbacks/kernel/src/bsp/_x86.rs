// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2024 Kevin Wood <kevin.j.wood@gmail.com>

//! Shared x86-64 UEFI bring-up code used by the QEMU and Hyper-V BSPs.

pub mod acpi;
pub mod apic;
#[cfg(feature = "bsp_qemu_x86")]
pub mod rtc;
#[path = "_x86/x86_bsp_console.rs"]
pub mod console;
#[path = "_x86/x86_bsp_cpu.rs"]
pub mod cpu;
#[path = "_x86/x86_bsp_exception.rs"]
pub mod exception;
pub mod gdt;
pub mod idt;
#[path = "_x86/x86_bsp_memory.rs"]
pub mod memory;
#[cfg(feature = "bsp_qemu_x86")]
#[path = "../../../ai/kernel/agent_request.rs"]
mod agent_request;
#[cfg(feature = "bsp_qemu_x86")]
#[path = "../../../ai/kernel/agent_shell_commands.rs"]
mod agent_shell_commands;
#[cfg(feature = "bsp_qemu_x86")]
mod network_shell;
#[cfg(feature = "bsp_qemu_x86")]
mod script;
#[cfg(feature = "bsp_qemu_x86")]
mod script_shell;
pub mod trampoline;
pub mod user;
pub mod video;
