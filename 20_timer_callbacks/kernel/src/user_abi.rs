// SPDX-License-Identifier: MIT OR Apache-2.0

//! Shared identifiers for the current demo user syscall interface.
//!
//! These numbers describe the existing demo, not a stable POSIX ABI. Architecture
//! code supplies the syscall entry, user mappings, and platform-specific services.

/// Write bytes to the demo console.
pub const SYS_WRITE: u64 = 1;
/// Read a line from the demo console.
pub const SYS_READ: u64 = 2;
/// List a filesystem path.
pub const SYS_LS: u64 = 3;
/// Display the current directory.
pub const SYS_PWD: u64 = 4;
/// Change the current directory.
pub const SYS_CD: u64 = 5;
/// Display a file.
pub const SYS_CAT: u64 = 6;
/// Load a shell script.
pub const SYS_SCRIPT_LOAD: u64 = 7;
/// Report demo network availability.
pub const SYS_NET_STATUS: u64 = 8;
/// Submit a demo network request.
pub const SYS_NET_SEND: u64 = 9;
/// Collect a demo network result.
pub const SYS_NET_RESULT: u64 = 10;
/// Create a directory.
pub const SYS_MKDIR: u64 = 11;
/// Create a file.
pub const SYS_MKFILE: u64 = 12;
/// Replace file contents.
pub const SYS_WRITEFILE: u64 = 13;
/// Append file contents.
pub const SYS_APPEND: u64 = 14;
/// Recycle an owned regular file.
pub const SYS_RM: u64 = 15;
/// Recycle an owned empty directory.
pub const SYS_RMDIR: u64 = 16;
/// Record an agent prototype event in the demo activity log.
pub const SYS_AGENT_LOG: u64 = 17;
/// Display the QEMU demo's UTC calendar clock.
pub const SYS_DATE: u64 = 18;
/// List processes in the QEMU single-shell demo.
pub const SYS_PROCESS_LIST: u64 = 19;
/// Terminate a process in the QEMU single-shell demo.
pub const SYS_KILL: u64 = 20;
/// Terminate the calling process.
pub const SYS_EXIT: u64 = 21;
/// Truncate an existing regular file to zero bytes in the demo session.
pub const SYS_TRUNCATE: u64 = 22;
/// Move an entry without replacing an existing destination in the demo session.
pub const SYS_MOVE: u64 = 23;
/// Recycle an owned regular file.
pub const SYS_RECYCLE: u64 = 24;
/// Recycle an owned empty directory.
pub const SYS_RECYCLE_DIR: u64 = 25;
/// List the demo identity's recycled entries.
pub const SYS_BIN: u64 = 26;
/// Restore a recycled entry by ID.
pub const SYS_RESTORE: u64 = 27;
/// Permanently delete a recycled entry by ID.
pub const SYS_PURGE: u64 = 28;
/// Permanently remove a live regular file.
pub const SYS_UNLINK: u64 = 29;
/// Permanently remove a live empty directory.
pub const SYS_REMOVE_DIR: u64 = 30;
/// Enter the single-session QEMU desktop until returning to the shell.
pub const SYS_DESKTOP: u64 = 31;

/// Agent request text was added.
pub const AGENT_ADDED: usize = 1;
/// Agent request exceeded its capacity.
pub const AGENT_ADD_REJECTED: usize = 2;
/// Agent request was reviewed.
pub const AGENT_REVIEWED: usize = 3;
/// Agent request was cleared.
pub const AGENT_CLEARED: usize = 4;
/// A question could not be answered because inference is unavailable.
pub const AGENT_ASK_UNAVAILABLE: usize = 5;
