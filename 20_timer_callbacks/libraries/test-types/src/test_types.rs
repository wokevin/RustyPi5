// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2019-2023 Andre Richter <andre.o.richter@gmail.com>

//! Types for the `custom_test_frameworks` implementation.

#![no_std]

/// Function and stable name passed to the custom kernel test harness.
///
/// The harness invokes `test_func` when it runs the registered case; this type
/// does not catch panics or provide per-test setup and teardown.
pub struct UnitTest {
    /// Name reported by the test harness.
    pub name: &'static str,

    /// Zero-argument test body invoked by the harness.
    pub test_func: fn(),
}
