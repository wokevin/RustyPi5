// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../kernel/src/agent_request.rs"]
mod agent_request;

use agent_request::{Request, CAPACITY};

fn contents(request: &Request) -> &[u8] {
    let (bytes, length) = request.contents();
    unsafe { core::slice::from_raw_parts(bytes, length) }
}

fn append(request: &mut Request, line: &[u8]) -> bool {
    unsafe { request.append(line.as_ptr(), line.len()) }
}

#[test]
fn append_review_and_clear() {
    let mut request = Request::new();
    assert!(contents(&request).is_empty());
    assert!(append(&mut request, b"first"));
    assert!(append(&mut request, b"second"));
    assert_eq!(contents(&request), b"first\r\nsecond\r\n");
    request.clear();
    assert!(contents(&request).is_empty());
    assert!(append(&mut request, b"new"));
    assert_eq!(contents(&request), b"new\r\n");
}

#[test]
fn exact_capacity_and_rejected_append() {
    let mut request = Request::new();
    let maximum = [b'x'; CAPACITY - 2];
    assert!(append(&mut request, &maximum));
    assert_eq!(contents(&request).len(), CAPACITY);
    assert!(!append(&mut request, b"z"));
    assert_eq!(&contents(&request)[..CAPACITY - 2], &maximum);
    assert_eq!(&contents(&request)[CAPACITY - 2..], b"\r\n");
    request.clear();
    assert!(!append(&mut request, &[b'y'; CAPACITY - 1]));
    assert!(contents(&request).is_empty());
}
