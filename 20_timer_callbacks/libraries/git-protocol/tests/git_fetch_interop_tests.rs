// SPDX-License-Identifier: MIT OR Apache-2.0

use git_protocol::{
    encode_fetch_request, Error, FetchEvent, FetchResponse, FetchStream, Packet, MAX_PACKET_LEN,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("remove Git fetch fixture");
    }
}

fn git(dir: &Path, arguments: &[&str]) -> Vec<u8> {
    let result = Command::new("git")
        .args(["-c", "core.hooksPath=."])
        .args(arguments)
        .current_dir(dir)
        .output()
        .expect("run Git");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn fetches_real_git_pack_and_verifies_its_objects() {
    fetch_and_verify("sha1");
    fetch_and_verify("sha256");
}

fn fetch_and_verify(object_format: &str) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("rustypi5-fetch-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let fixture = Fixture(path);
    let source = fixture.0.join("source");
    let destination = fixture.0.join("destination");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&destination).unwrap();
    git(
        &source,
        &[
            "-c",
            "init.defaultBranch=master",
            "init",
            "-q",
            "--template=",
            &format!("--object-format={object_format}"),
        ],
    );
    std::fs::write(source.join("file.txt"), b"content for the Git fetch test\n").unwrap();
    git(&source, &["add", "file.txt"]);
    git(
        &source,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "test",
        ],
    );
    let oid = git(&source, &["rev-parse", "refs/heads/master"]);
    let oid = std::str::from_utf8(&oid).unwrap().trim();
    let mut request = [0; 160];
    let length = encode_fetch_request(oid.as_bytes(), &mut request).unwrap();
    let mut exact = vec![0xaa; length];
    assert_eq!(encode_fetch_request(oid.as_bytes(), &mut exact), Ok(length));
    let mut short = vec![0xaa; length - 1];
    assert_eq!(
        encode_fetch_request(oid.as_bytes(), &mut short),
        Err(Error::OutputTooSmall)
    );
    assert!(short.iter().all(|&byte| byte == 0xaa));
    let mut server = Command::new("git")
        .args(["upload-pack", "--stateless-rpc", "."])
        .current_dir(&source)
        .env("GIT_PROTOCOL", "version=2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    server
        .stdin
        .take()
        .unwrap()
        .write_all(&request[..length])
        .unwrap();
    let result = server.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut packet_buffer = vec![0; MAX_PACKET_LEN];
    let mut parser = FetchStream::new(&mut packet_buffer).unwrap();
    let mut pack = Vec::new();
    let mut complete = false;
    for mut bytes in result.stdout.chunks(7) {
        while !bytes.is_empty() {
            let (used, event) = parser.push(bytes).unwrap();
            assert!(used > 0);
            match event {
                Some(FetchEvent::Pack(data)) => pack.extend_from_slice(data),
                Some(FetchEvent::Progress(_)) | None => (),
                Some(FetchEvent::Complete) => complete = true,
                Some(FetchEvent::RemoteError(data)) => {
                    panic!("Git error: {}", String::from_utf8_lossy(data))
                }
            }
            bytes = &bytes[used..];
        }
    }
    assert!(complete);
    assert_eq!(parser.finish(), Ok(()));
    assert_eq!(&pack[..4], b"PACK");
    git(
        &destination,
        &[
            "init",
            "--bare",
            "-q",
            "--template=",
            &format!("--object-format={object_format}"),
            ".",
        ],
    );
    let mut indexer = Command::new("git")
        .args(["--git-dir=.", "index-pack", "--stdin", "--strict"])
        .current_dir(&destination)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    indexer.stdin.take().unwrap().write_all(&pack).unwrap();
    let indexed = indexer.wait_with_output().unwrap();
    assert!(
        indexed.status.success(),
        "{}",
        String::from_utf8_lossy(&indexed.stderr)
    );
    let content = git(
        &destination,
        &["--git-dir=.", "show", &format!("{oid}:file.txt")],
    );
    assert_eq!(content, b"content for the Git fetch test\n");
}

#[test]
fn rejects_invalid_fetch_request_and_response_sequences() {
    let mut output = [0xaa; 128];
    for id in [
        &b"bad"[..],
        &b"0000000000000000000000000000000000000000"[..],
        &b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"[..],
    ] {
        assert_eq!(
            encode_fetch_request(id, &mut output),
            Err(Error::InvalidObjectId)
        );
        assert_eq!(output, [0xaa; 128]);
    }
    let mut short = [0xaa; 4];
    assert_eq!(
        encode_fetch_request(b"1111111111111111111111111111111111111111", &mut short),
        Err(Error::OutputTooSmall)
    );
    assert_eq!(short, [0xaa; 4]);
    let mut response = FetchResponse::new();
    assert_eq!(response.finish(), Err(Error::InvalidFetchResponse));
    assert_eq!(
        response.accept(Packet::Flush),
        Err(Error::InvalidFetchResponse)
    );
    assert_eq!(
        response.accept(Packet::Data(b"packfile\n")),
        Err(Error::InvalidFetchResponse)
    );
    let mut response = FetchResponse::new();
    assert_eq!(response.accept(Packet::Data(b"packfile\n")), Ok(None));
    assert_eq!(
        response.accept(Packet::Flush),
        Err(Error::InvalidFetchResponse)
    );
    let mut response = FetchResponse::new();
    response.accept(Packet::Data(b"packfile\n")).unwrap();
    response.accept(Packet::Data(b"\x01PACK")).unwrap();
    assert_eq!(response.finish(), Err(Error::InvalidFetchResponse));
    assert_eq!(
        response.accept(Packet::Flush),
        Ok(Some(FetchEvent::Complete))
    );
    assert_eq!(response.finish(), Ok(()));
    assert_eq!(
        response.accept(Packet::Flush),
        Err(Error::InvalidFetchResponse)
    );
    assert_eq!(response.finish(), Err(Error::InvalidFetchResponse));
    let mut response = FetchResponse::new();
    response.accept(Packet::Data(b"packfile\n")).unwrap();
    assert_eq!(
        response.accept(Packet::Data(b"\x03fatal")),
        Ok(Some(FetchEvent::RemoteError(b"fatal")))
    );
    assert_eq!(response.finish(), Err(Error::InvalidFetchResponse));
    assert_eq!(
        response.accept(Packet::Flush),
        Err(Error::InvalidFetchResponse)
    );
}

#[test]
fn stream_rejects_truncation_invalid_lengths_and_trailing_bytes() {
    let mut small = [0; 8];
    assert!(matches!(
        FetchStream::new(&mut small),
        Err(Error::OutputTooSmall)
    ));
    let mut buffer = vec![0; MAX_PACKET_LEN];
    let mut stream = FetchStream::new(&mut buffer).unwrap();
    assert!(stream.push(b"000").is_ok());
    assert_eq!(stream.finish(), Err(Error::InvalidFetchResponse));
    assert!(stream.push(b"3").is_err());
    assert!(stream.push(b"0000").is_err());
    assert_eq!(stream.finish(), Err(Error::InvalidFetchResponse));

    let mut stream = FetchStream::new(&mut buffer).unwrap();
    for packet in [&b"000dpackfile\n"[..], &b"0009\x01PACK"[..], &b"0000"[..]] {
        let (used, _) = stream.push(packet).unwrap();
        assert_eq!(used, packet.len());
    }
    assert_eq!(stream.finish(), Ok(()));
    assert!(stream.push(b"0").is_err());
    assert_eq!(stream.finish(), Err(Error::InvalidFetchResponse));

    let mut stream = FetchStream::new(&mut buffer).unwrap();
    assert!(stream.push(b"000dpackfile\n").is_ok());
    assert!(stream.push(b"0009\x01PA").is_ok());
    assert_eq!(stream.finish(), Err(Error::InvalidFetchResponse));

    let mut stream = FetchStream::new(&mut buffer).unwrap();
    assert!(stream.push(b"000dpackfile\n").is_ok());
    assert!(matches!(
        stream.push(b"000a\x03fatal"),
        Ok((10, Some(FetchEvent::RemoteError(b"fatal"))))
    ));
    assert_eq!(stream.finish(), Err(Error::InvalidFetchResponse));
    assert!(stream.push(b"0000").is_err());

    let mut stream = FetchStream::new(&mut buffer).unwrap();
    assert!(stream.push(b"000dpackfile\n").is_ok());
    let mut packet = vec![b'x'; MAX_PACKET_LEN];
    packet[..5].copy_from_slice(b"fff0\x01");
    let (used, event) = stream.push(&packet).unwrap();
    assert_eq!(used, MAX_PACKET_LEN);
    assert!(matches!(event, Some(FetchEvent::Pack(data)) if data.len() == MAX_PACKET_LEN - 5));
    assert!(stream.push(b"0000").is_ok());
    assert_eq!(stream.finish(), Ok(()));
}
