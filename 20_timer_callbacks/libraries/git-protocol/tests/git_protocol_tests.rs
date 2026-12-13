// SPDX-License-Identifier: MIT OR Apache-2.0

use git_protocol::{
    decode, encode, encode_branch_list_request, encode_info_refs_request,
    encode_upload_pack_request, parse_branch_ref, parse_https_endpoint, Error, GitContentType,
    HttpEvent, HttpFraming, HttpResponse, Packet, MAX_PACKET_LEN, MAX_PAYLOAD_LEN,
};

#[test]
fn decodes_incremental_and_concatenated_packets() {
    let input = b"0009hello0001000000020004";
    for size in 0..9 {
        assert_eq!(decode(&input[..size]), Ok(None));
    }
    let (packet, used) = decode(input).unwrap().unwrap();
    assert_eq!(packet, Packet::Data(b"hello"));
    let (packet, delimiter) = decode(&input[used..]).unwrap().unwrap();
    assert_eq!(packet, Packet::Delimiter);
    let (packet, flush) = decode(&input[used + delimiter..]).unwrap().unwrap();
    assert_eq!(packet, Packet::Flush);
    let (packet, end) = decode(&input[used + delimiter + flush..]).unwrap().unwrap();
    assert_eq!(packet, Packet::ResponseEnd);
    assert_eq!(
        decode(&input[used + delimiter + flush + end..]),
        Ok(Some((Packet::Data(b""), 4)))
    );
}

#[test]
fn rejects_invalid_and_oversized_lengths() {
    for header in [&b"0003"[..], b"zzzz", b"fff1", b"ffff"] {
        assert_eq!(decode(header), Err(Error::InvalidLength));
    }
    assert_eq!(
        decode(b"000A123456"),
        Ok(Some((Packet::Data(b"123456"), 10)))
    );
    let mut packet = vec![b'x'; MAX_PACKET_LEN];
    packet[..4].copy_from_slice(b"fff0");
    assert_eq!(decode(&packet).unwrap().unwrap().1, MAX_PACKET_LEN);
}

#[test]
fn encodes_packets_and_preserves_output_on_error() {
    let mut output = [0xaa; 16];
    assert_eq!(encode(Packet::Data(b"hello"), &mut output), Ok(9));
    assert_eq!(&output[..9], b"0009hello");
    assert_eq!(encode(Packet::Flush, &mut output), Ok(4));
    assert_eq!(&output[..4], b"0000");
    assert_eq!(encode(Packet::Delimiter, &mut output), Ok(4));
    assert_eq!(&output[..4], b"0001");
    assert_eq!(encode(Packet::ResponseEnd, &mut output), Ok(4));
    assert_eq!(&output[..4], b"0002");
    let mut short = [0xaa; 5];
    assert_eq!(
        encode(Packet::Data(b"xx"), &mut short),
        Err(Error::OutputTooSmall)
    );
    assert_eq!(short, [0xaa; 5]);
    let payload = vec![0; MAX_PAYLOAD_LEN + 1];
    assert_eq!(
        encode(Packet::Data(&payload), &mut output),
        Err(Error::PayloadTooLarge)
    );
    let payload = vec![b'x'; MAX_PAYLOAD_LEN];
    let mut full = vec![0; MAX_PACKET_LEN];
    assert_eq!(
        encode(Packet::Data(&payload), &mut full),
        Ok(MAX_PACKET_LEN)
    );
    assert_eq!(&full[..4], b"fff0");
    assert_eq!(
        decode(&full),
        Ok(Some((Packet::Data(&payload), MAX_PACKET_LEN)))
    );
}

#[test]
fn branch_listing_request_is_complete_and_bounded() {
    let mut output = [0xaa; 128];
    let length = encode_branch_list_request(&mut output).unwrap();
    let mut remaining = &output[..length];
    for expected in [
        Packet::Data(&b"command=ls-refs\n"[..]),
        Packet::Delimiter,
        Packet::Data(&b"ref-prefix refs/heads/\n"[..]),
        Packet::Flush,
    ] {
        let (actual, used) = decode(remaining).unwrap().unwrap();
        assert_eq!(actual, expected);
        remaining = &remaining[used..];
    }
    assert!(remaining.is_empty());
    let mut short = [0xaa; 4];
    assert_eq!(
        encode_branch_list_request(&mut short),
        Err(Error::OutputTooSmall)
    );
    assert_eq!(short, [0xaa; 4]);
}

#[test]
fn smart_http_builders_validate_endpoint_and_preserve_full_request_bounds() {
    for url in [
        "http://github.com/wokevin/RustyPi5.git",
        "https://user@github.com/repo.git",
        "https://github.com:443/repo.git",
        "https://127.0.0.1/repo.git",
        "https://github.com/repo.git?redirect=elsewhere",
        "https://github.com/repo.git#fragment",
        "https://github.com/../../etc/passwd",
        "https://github.com/line%0d%0aHost:evil",
    ] {
        assert_eq!(parse_https_endpoint(url), Err(Error::InvalidHttp), "{url}");
    }
    let endpoint = parse_https_endpoint("https://github.com/wokevin/RustyPi5.git").unwrap();
    assert_eq!(endpoint.host, "github.com");
    let mut get = [0; 512];
    let get_len = encode_info_refs_request(&endpoint, &mut get).unwrap();
    assert_eq!(
        &get[..get_len],
        b"GET /wokevin/RustyPi5.git/info/refs?service=git-upload-pack HTTP/1.1\r\nHost: github.com\r\nUser-Agent: RustyPi5\r\nAccept: application/x-git-upload-pack-advertisement\r\nGit-Protocol: version=2\r\nConnection: close\r\n\r\n"
    );
    let body = b"0014command=ls-refs\n0001\0";
    let mut post = [0; 1024];
    let post_len = encode_upload_pack_request(&endpoint, body, &mut post).unwrap();
    let request = &post[..post_len];
    assert!(request.starts_with(b"POST /wokevin/RustyPi5.git/git-upload-pack HTTP/1.1\r\n"));
    assert!(request
        .windows(b"Git-Protocol: version=2\r\n".len())
        .any(|part| part == b"Git-Protocol: version=2\r\n"));
    assert!(request
        .windows(b"Content-Length: 25\r\n".len())
        .any(|part| part == b"Content-Length: 25\r\n"));
    assert!(request.ends_with(body));
    let mut short = [0xaa; 20];
    assert_eq!(
        encode_upload_pack_request(&endpoint, body, &mut short),
        Err(Error::OutputTooSmall)
    );
    assert_eq!(short, [0xaa; 20]);
}

#[test]
fn http_response_decodes_fragmented_content_length_and_chunked_bodies() {
    for (response, chunk_size, expected_framing) in [
        (
            &b"HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: 4\r\n\r\n0000"[..],
            1,
            HttpFraming::ContentLength(4),
        ),
        (
            &b"HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-result; charset=binary\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n00\r\n2\r\n00\r\n0\r\nX-Trailer: ok\r\n\r\n"[..],
            3,
            HttpFraming::Chunked,
        ),
    ] {
        let mut parser = HttpResponse::new();
        let mut framing = None;
        let mut content_type = None;
        let mut body = Vec::new();
        let mut complete = false;
        for fragment in response.chunks(chunk_size) {
            let mut remaining = fragment;
            while !remaining.is_empty() {
                let (used, event) = parser.push(remaining).unwrap();
                assert!(used > 0);
                match event {
                    Some(HttpEvent::Headers { content_type: actual_type, framing: actual_framing }) => {
                        content_type = Some(actual_type);
                        framing = Some(actual_framing);
                    }
                    Some(HttpEvent::Body(bytes)) => body.extend_from_slice(bytes),
                    Some(HttpEvent::Complete) => complete = true,
                    None => (),
                }
                remaining = &remaining[used..];
            }
        }
        if let (_, Some(HttpEvent::Complete)) = parser.push(&[]).unwrap() { complete = true; }
        assert_eq!(framing, Some(expected_framing));
        assert_eq!(content_type, Some(match expected_framing {
            HttpFraming::ContentLength(_) => GitContentType::Advertisement,
            HttpFraming::Chunked => GitContentType::UploadPackResult,
        }));
        assert_eq!(body, b"0000");
        assert!(complete);
        assert_eq!(parser.finish(), Ok(()));
    }
}

#[test]
fn http_response_rejects_redirects_ambiguous_lengths_bad_chunks_and_truncation() {
    for response in [
        &b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\n\r\n"[..],
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1x\r\n\r\nx",
    ] {
        let mut parser = HttpResponse::new();
        let result = parser.push(response);
        assert!(result.is_err(), "{response:?}");
    }
    let mut bad_chunk = HttpResponse::new();
    let response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nz\r\n";
    let (header_bytes, event) = bad_chunk.push(response).unwrap();
    assert!(matches!(event, Some(HttpEvent::Headers { .. })));
    assert!(bad_chunk.push(&response[header_bytes..]).is_err());
    let mut truncated = HttpResponse::new();
    truncated
        .push(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nx")
        .unwrap();
    assert_eq!(truncated.finish(), Err(Error::InvalidHttp));
}

#[test]
fn branch_advertisements_reject_invalid_or_protected_syntax() {
    for oid in ["1".repeat(40), "a".repeat(64)] {
        let line = format!("{oid} refs/heads/feature/example\n");
        let branch = parse_branch_ref(line.as_bytes()).unwrap();
        assert_eq!(branch.object_id, oid.as_bytes());
        assert_eq!(branch.name, b"refs/heads/feature/example");
    }
    for name in [
        "",
        "/x",
        "x/",
        ".x",
        "x/.hidden",
        "x.lock",
        "a..b",
        "a@{b",
        "x.",
        "x y",
        "x\\y",
        "x~y",
        "x\ny",
    ] {
        let line = format!("{} refs/heads/{name}\n", "1".repeat(40));
        assert_eq!(
            parse_branch_ref(line.as_bytes()),
            Err(Error::InvalidBranchAdvertisement),
            "{name:?}"
        );
    }
    for line in [
        format!("{} refs/tags/v1\n", "1".repeat(40)),
        format!("{} refs/heads/main", "1".repeat(40)),
        format!("{} refs/heads/main\n", "G".repeat(40)),
        format!("{} refs/heads/main symref-target:HEAD\n", "1".repeat(40)),
    ] {
        assert_eq!(
            parse_branch_ref(line.as_bytes()),
            Err(Error::InvalidBranchAdvertisement)
        );
    }
}
