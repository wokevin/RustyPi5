// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../kernel/assistant_file_proposal.rs"]
mod proposal;

#[test]
fn editing_paths_are_confined_to_nonprotected_workspace_files() {
    assert!(proposal::check_path(b"/home/usera/workspace/src/example.rs").is_ok());
    for path in [
        "/home/usera/welcome.txt", "/home/usera/workspace/", "/home/usera/workspace/../secret",
        "/home/usera/workspace/./example.rs", "/home/usera/workspace//example.rs",
        "/home/usera/workspace/kernel/x.rs", "/home/usera/workspace/Kernel/x.rs",
        "/home/usera/workspace/.git/config", "/home/usera/workspace/Shims/x.rs",
        "/home/usera/workspace/boot/x.rs", "/home/usera/workspace/x\\..\\secret",
    ] {
        assert!(proposal::check_path(path.as_bytes()).is_err(), "{}", path);
    }
}

#[test]
fn file_and_task_are_included_without_truncation() {
    let mut buffer = [0; proposal::MAX_REQUEST];
    let prompt = proposal::request(b"Fix the return value.", b"fn value() -> u32 { 1 }", &mut buffer).unwrap();
    assert!(prompt.starts_with("Fix the return value."));
    assert!(prompt.ends_with("fn value() -> u32 { 1 }"));
    assert!(proposal::request(b"Fix", &[b'x'; proposal::MAX_SOURCE + 1], &mut buffer).is_err());
    assert!(proposal::request(b"Fix", b"", &mut buffer).is_err());
    assert!(proposal::request(b"Fix", b"\x1b[2J", &mut buffer).is_err());
    assert!(proposal::request(b"Fix", b"text", &mut [0; 8]).is_err());
    assert!(proposal::request(b"\n", b"text", &mut buffer).is_err());
}

#[test]
fn review_selects_exactly_the_first_complete_code_block() {
    let response = b"Modified file:\n```rust\nfn value() -> u32 { 2 }\n```\nExample:\n```rust\nfn main() {}\n```";
    assert_eq!(proposal::replacement(response).unwrap(), b"fn value() -> u32 { 2 }\n");
    assert_eq!(proposal::replacement(b"```\nx\n``` trailing prose").unwrap(), b"x\n");
}

#[test]
fn partial_empty_or_control_containing_proposals_cannot_be_saved() {
    for response in [
        &b"explanation without code"[..], &b"```rust"[..], &b"```rust\npartial"[..],
        &b"```rust\n```"[..], &b"```rust\ninline```"[..], &b"```rust\n\x1b[2J\n```"[..],
        &b"```rust\n\xff\n```"[..],
    ] {
        assert!(proposal::replacement(response).is_err());
    }
    let large = format!("```rust\n{}\n```", "x".repeat(6144));
    assert!(proposal::replacement(large.as_bytes()).is_err());
}
