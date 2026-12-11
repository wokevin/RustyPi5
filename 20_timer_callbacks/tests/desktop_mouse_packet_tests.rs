// SPDX-License-Identifier: MIT OR Apache-2.0

use std::sync::atomic::{AtomicUsize, Ordering};

static READS: AtomicUsize = AtomicUsize::new(0);
unsafe fn read_port(port: u16) -> u8 {
    if port == 0x64 {
        if READS.load(Ordering::Relaxed) == 0 { 1 } else { 0x21 }
    } else if READS.fetch_add(1, Ordering::Relaxed) == 0 { 0 }
    else { 0xfa }
}
unsafe fn write_port(_: u16, _: u8) {}

#[path = "../kernel/src/bsp/_x86/desktop_mouse.rs"]
mod desktop_mouse;

#[test]
fn packets_preserve_movement_clicks_and_overflow_button_transitions() {
    let mut mouse = desktop_mouse::Mouse::new();
    unsafe { mouse.init().unwrap(); }
    assert!(!mouse.push(0));
    assert!(!mouse.push(0x08));
    assert!(!mouse.push(5));
    assert!(mouse.push(3));
    assert_eq!(mouse.take(), Some((5, -3, 0, false)));
    assert!(!mouse.push(0x49));
    assert!(!mouse.push(0));
    assert!(mouse.push(0));
    assert_eq!(mouse.take(), Some((255, 0, 1, true)));
    assert!(!mouse.push(0xb8));
    assert!(!mouse.push(255));
    assert!(mouse.push(0));
    assert_eq!(mouse.take(), Some((-1, 255, 0, false)));
    assert_eq!(mouse.take(), None);
}
