// SPDX-License-Identifier: MIT OR Apache-2.0

use git_protocol::{decode, encode_branch_list_request, parse_branch_ref, Packet};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Repository(PathBuf);

impl Drop for Repository {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("remove Git interoperability fixture");
    }
}

fn git(arguments: &[&str], directory: &PathBuf) -> Vec<u8> {
    let output = Command::new("git")
        .args(["-c", "core.hooksPath=."])
        .args(arguments)
        .current_dir(directory)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn exchanges_protocol_v2_ls_refs_with_real_git() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "rustypi5-git-interop-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&path).unwrap();
    let repository = Repository(path);
    git(
        &[
            "-c",
            "init.defaultBranch=master",
            "init",
            "-q",
            "--template=",
        ],
        &repository.0,
    );
    git(
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "fixture",
        ],
        &repository.0,
    );
    let head = git(&["rev-parse", "refs/heads/master"], &repository.0);
    let head = std::str::from_utf8(&head).unwrap().trim();

    let mut request = [0; 128];
    let request_len = encode_branch_list_request(&mut request).unwrap();
    let mut child = Command::new("git")
        .args(["upload-pack", "--stateless-rpc", "."])
        .current_dir(&repository.0)
        .env("GIT_PROTOCOL", "version=2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start git upload-pack");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&request[..request_len])
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "upload-pack failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut remaining = result.stdout.as_slice();
    let mut found = false;
    let mut flushed = false;
    while !remaining.is_empty() {
        let (packet, used) = decode(remaining)
            .unwrap()
            .expect("complete packet from Git");
        match packet {
            Packet::Data(data) => {
                let branch = parse_branch_ref(data).unwrap();
                if branch.name == b"refs/heads/master" && branch.object_id == head.as_bytes() {
                    found = true;
                }
            }
            Packet::Flush => flushed = true,
            other => panic!("unexpected packet: {:?}", other),
        }
        remaining = &remaining[used..];
    }
    assert!(found, "Git did not advertise the fixture branch");
    assert!(flushed, "Git did not terminate the response");
}
