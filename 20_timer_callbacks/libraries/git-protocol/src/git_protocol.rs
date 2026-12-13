// SPDX-License-Identifier: MIT OR Apache-2.0

#![no_std]

//! Allocation-free Git packet-line framing, branch discovery, and pack transfer.
//!
//! This module does not provide repository storage, authentication, networking,
//! object validation, or access control. Callers must negotiate protocol v2.

/// The largest permitted packet-line, including its four-byte length header.
pub const MAX_PACKET_LEN: usize = 65_520;
/// The largest permitted packet-line payload.
pub const MAX_PAYLOAD_LEN: usize = MAX_PACKET_LEN - 4;

/// Maximum accepted HTTP header size for smart-Git responses.
pub const MAX_HTTP_HEADER: usize = 4096;

/// Validated HTTPS smart-Git endpoint.
#[derive(Debug, PartialEq, Eq)]
pub struct HttpEndpoint<'a> {
    /// DNS name used for TLS certificate verification and HTTP Host.
    pub host: &'a str,
    /// Repository path, without query or fragment.
    pub path: &'a str,
}

/// Validate a restricted HTTPS smart-Git URL; credentials and IP literals are rejected.
pub fn parse_https_endpoint(url: &str) -> Result<HttpEndpoint<'_>, Error> {
    let rest = url.strip_prefix("https://").ok_or(Error::InvalidHttp)?;
    if rest.contains('#') || rest.contains('?') || rest.contains('@') {
        return Err(Error::InvalidHttp);
    }
    let boundary = rest.find('/').ok_or(Error::InvalidHttp)?;
    let host = &rest[..boundary];
    let path = &rest[boundary..];
    if host.is_empty()
        || host.len() > 253
        || !host.contains('.')
        || host.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        || path.len() > 1024
        || !path.starts_with('/')
        || path.split('/').any(|part| part == "." || part == "..")
        || path.bytes().any(|byte| !matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b'+' | b'=' | b'&' | b'!' | b'$' | b'\'' | b'(' | b')' | b'*' | b',' | b';' | b':' | b'@' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z'))
    {
        return Err(Error::InvalidHttp);
    }
    Ok(HttpEndpoint { host, path })
}

/// Encode an unauthenticated initial smart-HTTP `info/refs` request.
///
/// Credentials and redirects are intentionally unsupported. TLS hostname and
/// certificate verification must be completed before sending these bytes.
pub fn encode_info_refs_request(
    endpoint: &HttpEndpoint<'_>,
    output: &mut [u8],
) -> Result<usize, Error> {
    encode_http_request(
        endpoint,
        b"GET ",
        b"/info/refs?service=git-upload-pack",
        b"Accept: application/x-git-upload-pack-advertisement\r\nGit-Protocol: version=2\r\n",
        output,
    )
}

/// Encode a protocol-v2 smart-HTTP POST carrying packet-line request bytes.
///
/// `body` must contain a complete Git request. It is copied only after the
/// complete output capacity is verified; TLS verification is the caller's job.
pub fn encode_upload_pack_request(
    endpoint: &HttpEndpoint<'_>,
    body: &[u8],
    output: &mut [u8],
) -> Result<usize, Error> {
    let mut content_length = [0; 20];
    let digits = decimal(body.len(), &mut content_length);
    let mut headers = [0; 256];
    let prefix = b"Content-Type: application/x-git-upload-pack-request\r\nAccept: application/x-git-upload-pack-result\r\nGit-Protocol: version=2\r\nContent-Length: ";
    let header_len = prefix.len() + digits.len() + 2;
    headers[..prefix.len()].copy_from_slice(prefix);
    headers[prefix.len()..prefix.len() + digits.len()].copy_from_slice(digits);
    headers[prefix.len() + digits.len()..header_len].copy_from_slice(b"\r\n");
    let mut request_header = [0; 1536];
    let written = encode_http_request(
        endpoint,
        b"POST ",
        b"/git-upload-pack",
        &headers[..header_len],
        &mut request_header,
    )?;
    let total = written.checked_add(body.len()).ok_or(Error::InvalidHttp)?;
    if output.len() < total {
        return Err(Error::OutputTooSmall);
    }
    output[..written].copy_from_slice(&request_header[..written]);
    output[written..total].copy_from_slice(body);
    Ok(total)
}

fn decimal(mut value: usize, output: &mut [u8; 20]) -> &[u8] {
    let mut start = output.len();
    loop {
        start -= 1;
        output[start] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    &output[start..]
}

fn encode_http_request(
    endpoint: &HttpEndpoint<'_>,
    method: &[u8],
    suffix: &[u8],
    headers: &[u8],
    output: &mut [u8],
) -> Result<usize, Error> {
    let parts: [&[u8]; 6] = [
        method,
        endpoint.path.as_bytes(),
        suffix,
        b" HTTP/1.1\r\nHost: ",
        endpoint.host.as_bytes(),
        b"\r\nUser-Agent: RustyPi5\r\n",
    ];
    let length = parts
        .iter()
        .try_fold(0usize, |total, part| {
            total.checked_add(part.len()).ok_or(Error::InvalidHttp)
        })?
        .checked_add(headers.len())
        .and_then(|length| length.checked_add(b"Connection: close\r\n\r\n".len()))
        .ok_or(Error::InvalidHttp)?;
    if output.len() < length {
        return Err(Error::OutputTooSmall);
    }
    let mut offset = 0;
    for part in parts {
        output[offset..offset + part.len()].copy_from_slice(part);
        offset += part.len();
    }
    output[offset..offset + headers.len()].copy_from_slice(headers);
    offset += headers.len();
    let ending = b"Connection: close\r\n\r\n";
    output[offset..offset + ending.len()].copy_from_slice(ending);
    Ok(length)
}

/// Smart-Git HTTP content types accepted by the response parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitContentType {
    /// `application/x-git-upload-pack-advertisement`.
    Advertisement,
    /// `application/x-git-upload-pack-result`.
    UploadPackResult,
    /// Any other content type.
    Other,
}

/// HTTP body framing discovered from a response header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpFraming {
    /// The body has exactly this many bytes.
    ContentLength(usize),
    /// The body uses HTTP/1.1 chunked transfer encoding.
    Chunked,
}

/// A portion of an incremental HTTP response.
#[derive(Debug, PartialEq, Eq)]
pub enum HttpEvent<'a> {
    /// Validated response headers; only status 200 is accepted.
    Headers {
        /// The Git smart-HTTP media type reported by the server.
        content_type: GitContentType,
        /// The response body framing declared by the server.
        framing: HttpFraming,
    },
    /// Decoded HTTP entity bytes, suitable for Git packet-line parsing.
    Body(&'a [u8]),
    /// The declared HTTP entity ended cleanly.
    Complete,
}

/// Bounded, incremental HTTP/1.x response decoder for smart-Git requests.
///
/// Supports a single `Content-Length` or `Transfer-Encoding: chunked`, rejects
/// redirects and ambiguous framing, and never treats HTTP chunk markers as Git
/// body bytes. The caller must still validate Git protocol contents and TLS.
pub struct HttpResponse {
    header: [u8; MAX_HTTP_HEADER],
    header_len: usize,
    line: [u8; 256],
    line_len: usize,
    state: u8,
    body_remaining: usize,
    chunk_remaining: usize,
    chunk_crlf: u8,
}

impl Default for HttpResponse {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpResponse {
    /// Create a response parser awaiting the HTTP status line and headers.
    pub const fn new() -> Self {
        Self {
            header: [0; MAX_HTTP_HEADER],
            header_len: 0,
            line: [0; 256],
            line_len: 0,
            state: 0,
            body_remaining: 0,
            chunk_remaining: 0,
            chunk_crlf: 0,
        }
    }

    /// Consume at most one body segment or header block from an arbitrary byte stream.
    /// Re-submit any input suffix after the returned byte count.
    pub fn push<'a>(&mut self, input: &'a [u8]) -> Result<(usize, Option<HttpEvent<'a>>), Error> {
        if self.state == 7 {
            return Err(Error::InvalidHttp);
        }
        if self.state == 5 {
            return if input.is_empty() {
                Ok((0, Some(HttpEvent::Complete)))
            } else {
                self.fail()
            };
        }
        let mut used = 0;
        loop {
            match self.state {
                0 => {
                    while used < input.len() {
                        if self.header_len == self.header.len() {
                            return self.fail();
                        }
                        self.header[self.header_len] = input[used];
                        self.header_len += 1;
                        used += 1;
                        if self.header_len >= 4
                            && self.header[self.header_len - 4..self.header_len] == *b"\r\n\r\n"
                        {
                            let (content_type, framing) =
                                match parse_http_headers(&self.header[..self.header_len]) {
                                    Ok(headers) => headers,
                                    Err(error) => {
                                        self.state = 7;
                                        return Err(error);
                                    }
                                };
                            self.state = match framing {
                                HttpFraming::ContentLength(0) => 5,
                                HttpFraming::ContentLength(length) => {
                                    self.body_remaining = length;
                                    1
                                }
                                HttpFraming::Chunked => 2,
                            };
                            return Ok((
                                used,
                                Some(HttpEvent::Headers {
                                    content_type,
                                    framing,
                                }),
                            ));
                        }
                    }
                    return Ok((used, None));
                }
                1 => {
                    if used == input.len() {
                        return Ok((used, None));
                    }
                    let count = core::cmp::min(self.body_remaining, input.len() - used);
                    let body = &input[used..used + count];
                    used += count;
                    self.body_remaining -= count;
                    if self.body_remaining == 0 {
                        self.state = 5;
                    }
                    return Ok((used, Some(HttpEvent::Body(body))));
                }
                2 | 4 => {
                    if used == input.len() {
                        return Ok((used, None));
                    }
                    if self.line_len == self.line.len() {
                        return self.fail();
                    }
                    self.line[self.line_len] = input[used];
                    self.line_len += 1;
                    used += 1;
                    if self.line_len >= 2 && self.line[self.line_len - 2..self.line_len] == *b"\r\n"
                    {
                        if self.state == 2 {
                            let length = match parse_chunk_size(&self.line[..self.line_len - 2]) {
                                Some(value) => value,
                                None => return self.fail(),
                            };
                            self.line_len = 0;
                            if length == 0 {
                                self.state = 4;
                            } else {
                                self.chunk_remaining = length;
                                self.state = 3;
                            }
                        } else if self.line_len == 2 {
                            self.line_len = 0;
                            self.state = 5;
                            return Ok((used, Some(HttpEvent::Complete)));
                        } else {
                            if !self.line[..self.line_len - 2].contains(&b':') {
                                return self.fail();
                            }
                            self.line_len = 0;
                        }
                    }
                }
                3 => {
                    if used == input.len() {
                        return Ok((used, None));
                    }
                    let count = core::cmp::min(self.chunk_remaining, input.len() - used);
                    let body = &input[used..used + count];
                    used += count;
                    self.chunk_remaining -= count;
                    if self.chunk_remaining == 0 {
                        self.state = 6;
                        self.chunk_crlf = 0;
                    }
                    return Ok((used, Some(HttpEvent::Body(body))));
                }
                6 => {
                    if used == input.len() {
                        return Ok((used, None));
                    }
                    let expected = if self.chunk_crlf == 0 { b'\r' } else { b'\n' };
                    if input[used] != expected {
                        return self.fail();
                    }
                    used += 1;
                    self.chunk_crlf += 1;
                    if self.chunk_crlf == 2 {
                        self.state = 2;
                    }
                }
                _ => return self.fail(),
            }
        }
    }

    /// Confirm the HTTP response ended exactly at its declared boundary.
    pub fn finish(&self) -> Result<(), Error> {
        if self.state == 5 {
            Ok(())
        } else {
            Err(Error::InvalidHttp)
        }
    }

    fn fail<T>(&mut self) -> Result<T, Error> {
        self.state = 7;
        Err(Error::InvalidHttp)
    }
}

fn parse_http_headers(bytes: &[u8]) -> Result<(GitContentType, HttpFraming), Error> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut response = httparse::Response::new(&mut headers);
    match response.parse(bytes) {
        Ok(httparse::Status::Complete(length)) if length == bytes.len() => {}
        _ => return Err(Error::InvalidHttp),
    }
    if !matches!(response.version, Some(0) | Some(1)) || response.code != Some(200) {
        return Err(Error::InvalidHttp);
    }

    let mut content_length = None;
    let mut chunked = false;
    let mut content_type = GitContentType::Other;
    for header in response.headers {
        let value = trim_ascii(header.value);
        if header.name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(Error::InvalidHttp);
            }
            content_length = Some(parse_decimal(value).ok_or(Error::InvalidHttp)?);
        } else if header.name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case(b"chunked") {
                return Err(Error::InvalidHttp);
            }
            chunked = true;
        } else if header.name.eq_ignore_ascii_case("content-type") {
            let media_type = value
                .split(|&byte| byte == b';')
                .next()
                .ok_or(Error::InvalidHttp)?;
            let media_type = trim_ascii(media_type);
            content_type = if media_type
                .eq_ignore_ascii_case(b"application/x-git-upload-pack-advertisement")
            {
                GitContentType::Advertisement
            } else if media_type.eq_ignore_ascii_case(b"application/x-git-upload-pack-result") {
                GitContentType::UploadPackResult
            } else {
                GitContentType::Other
            };
        }
    }
    if chunked == content_length.is_some() {
        return Err(Error::InvalidHttp);
    }
    let framing = if chunked {
        HttpFraming::Chunked
    } else {
        HttpFraming::ContentLength(content_length.ok_or(Error::InvalidHttp)?)
    };
    Ok((content_type, framing))
}

fn trim_ascii(mut bytes: &[u8]) -> &[u8] {
    while bytes
        .first()
        .map_or(false, |byte| byte.is_ascii_whitespace())
    {
        bytes = &bytes[1..];
    }
    while bytes
        .last()
        .map_or(false, |byte| byte.is_ascii_whitespace())
    {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes
}

fn parse_decimal(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() {
        return None;
    }
    bytes.iter().try_fold(0usize, |value, byte| {
        if !byte.is_ascii_digit() {
            return None;
        }
        value.checked_mul(10)?.checked_add((byte - b'0') as usize)
    })
}

fn parse_chunk_size(bytes: &[u8]) -> Option<usize> {
    let digits = bytes.split(|&byte| byte == b';').next()?;
    if digits.is_empty() {
        return None;
    }
    digits.iter().try_fold(0usize, |value, byte| {
        let digit = match byte {
            b'0'..=b'9' => (byte - b'0') as usize,
            b'a'..=b'f' => (byte - b'a' + 10) as usize,
            b'A'..=b'F' => (byte - b'A' + 10) as usize,
            _ => return None,
        };
        value.checked_mul(16)?.checked_add(digit)
    })
}

/// A decoded Git packet-line.
#[derive(Debug, PartialEq, Eq)]
pub enum Packet<'a> {
    /// A data packet; the payload can be empty.
    Data(&'a [u8]),
    /// The flush packet, `0000`.
    Flush,
    /// The protocol-v2 delimiter packet, `0001`.
    Delimiter,
    /// The protocol-v2 response-end packet, `0002`.
    ResponseEnd,
}

/// Framing or output-buffer failure.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// A header is not hexadecimal, uses a reserved length, or is too large.
    InvalidLength,
    /// A data payload exceeds the protocol maximum.
    PayloadTooLarge,
    /// The provided output buffer cannot hold the entire encoded packet.
    OutputTooSmall,
    /// A branch advertisement is malformed or contains an unsupported reference.
    InvalidBranchAdvertisement,
    /// A requested object ID is not a nonzero lowercase SHA-1 or SHA-256 ID.
    InvalidObjectId,
    /// A fetch response is malformed, out of order, or incomplete.
    InvalidFetchResponse,
    /// An HTTP URL, response header, or content length is invalid.
    InvalidHttp,
}

fn hex_digit(value: u8) -> Option<usize> {
    match value {
        b'0'..=b'9' => Some(usize::from(value - b'0')),
        b'a'..=b'f' => Some(usize::from(value - b'a') + 10),
        b'A'..=b'F' => Some(usize::from(value - b'A') + 10),
        _ => None,
    }
}

/// Decode one packet from the beginning of `input`.
///
/// Returns `Ok(None)` when a valid header or its payload is incomplete. A
/// complete packet is returned with the number of input bytes consumed, leaving
/// any subsequent packets for the caller. Invalid complete headers are errors.
pub fn decode(input: &[u8]) -> Result<Option<(Packet<'_>, usize)>, Error> {
    if input.len() < 4 {
        return Ok(None);
    }
    let mut length = 0;
    for &byte in &input[..4] {
        length = length * 16 + hex_digit(byte).ok_or(Error::InvalidLength)?;
    }
    match length {
        0 => Ok(Some((Packet::Flush, 4))),
        1 => Ok(Some((Packet::Delimiter, 4))),
        2 => Ok(Some((Packet::ResponseEnd, 4))),
        3 => Err(Error::InvalidLength),
        4..=MAX_PACKET_LEN => {
            if input.len() < length {
                Ok(None)
            } else {
                Ok(Some((Packet::Data(&input[4..length]), length)))
            }
        }
        _ => Err(Error::InvalidLength),
    }
}

/// Encode one packet into `output`, returning the number of bytes written.
///
/// Errors leave the output unchanged. The caller must handle partial writes by
/// its transport; a successful encoding does not imply network delivery.
pub fn encode(packet: Packet<'_>, output: &mut [u8]) -> Result<usize, Error> {
    let (length, payload) = match packet {
        Packet::Flush => (0, &[][..]),
        Packet::Delimiter => (1, &[][..]),
        Packet::ResponseEnd => (2, &[][..]),
        Packet::Data(data) => {
            if data.len() > MAX_PAYLOAD_LEN {
                return Err(Error::PayloadTooLarge);
            }
            (data.len() + 4, data)
        }
    };
    let written = payload.len() + 4;
    if output.len() < written {
        return Err(Error::OutputTooSmall);
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    output[0] = HEX[(length >> 12) & 15];
    output[1] = HEX[(length >> 8) & 15];
    output[2] = HEX[(length >> 4) & 15];
    output[3] = HEX[length & 15];
    output[4..written].copy_from_slice(payload);
    Ok(written)
}

/// Encode a protocol-v2 `ls-refs` request for `refs/heads/`.
///
/// Call only after negotiating protocol v2 and the `ls-refs` capability. A
/// server may ignore the prefix, so callers must still validate each response.
/// An undersized buffer is left unchanged.
pub fn encode_branch_list_request(output: &mut [u8]) -> Result<usize, Error> {
    const REQUEST: &[u8] = b"0014command=ls-refs\n0001001bref-prefix refs/heads/\n0000";
    if output.len() < REQUEST.len() {
        return Err(Error::OutputTooSmall);
    }
    output[..REQUEST.len()].copy_from_slice(REQUEST);
    Ok(REQUEST.len())
}

/// Encode a protocol-v2 fetch request for one previously advertised commit.
///
/// The server must advertise the `fetch` capability and its object format must
/// match `object_id`. This requests the complete reachable history, not a shallow
/// or filtered clone. The caller must validate the received pack and its objects.
/// Invalid IDs and undersized buffers leave `output` unchanged.
pub fn encode_fetch_request(object_id: &[u8], output: &mut [u8]) -> Result<usize, Error> {
    if !matches!(object_id.len(), 40 | 64)
        || !object_id
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || object_id.iter().all(|&byte| byte == b'0')
    {
        return Err(Error::InvalidObjectId);
    }
    let mut want = [0; 70];
    want[..5].copy_from_slice(b"want ");
    want[5..5 + object_id.len()].copy_from_slice(object_id);
    want[5 + object_id.len()] = b'\n';
    let want_len = 6 + object_id.len();
    let format = b"object-format=sha256\n";
    let required = 4
        + b"command=fetch\n".len()
        + 4
        + 4
        + want_len
        + 4
        + b"done\n".len()
        + 4
        + if object_id.len() == 64 {
            4 + format.len()
        } else {
            0
        };
    if output.len() < required {
        return Err(Error::OutputTooSmall);
    }
    let mut offset = encode(Packet::Data(b"command=fetch\n"), output)?;
    if object_id.len() == 64 {
        offset += encode(Packet::Data(format), &mut output[offset..])?;
    }
    for packet in [
        Packet::Delimiter,
        Packet::Data(&want[..want_len]),
        Packet::Data(b"done\n"),
        Packet::Flush,
    ] {
        offset += encode(packet, &mut output[offset..])?;
    }
    Ok(offset)
}

/// A sideband event from a protocol-v2 fetch response.
#[derive(Debug, PartialEq, Eq)]
pub enum FetchEvent<'a> {
    /// Bytes of the Git pack stream; these must be validated before use.
    Pack(&'a [u8]),
    /// Informational text from the server; it is untrusted.
    Progress(&'a [u8]),
    /// The server reported a fatal error and the transfer must be discarded.
    RemoteError(&'a [u8]),
    /// The response was terminated by a flush packet.
    Complete,
}

/// Stateful decoder for a no-negotiation protocol-v2 fetch response.
///
/// The caller supplies complete packet-lines decoded with [`decode`]. Pack data
/// delivered before completion must be discarded after any error, missing flush,
/// remote error, failed transport, or failed pack/object validation.
pub struct FetchResponse {
    state: u8,
    saw_pack: bool,
}

impl Default for FetchResponse {
    fn default() -> Self {
        Self::new()
    }
}

impl FetchResponse {
    /// Create a decoder expecting the `packfile` response section.
    pub const fn new() -> Self {
        Self {
            state: 0,
            saw_pack: false,
        }
    }

    /// Consume one response packet. Returns `None` for the section header.
    ///
    /// Once an error or completion occurs, the decoder rejects further packets.
    pub fn accept<'a>(&mut self, packet: Packet<'a>) -> Result<Option<FetchEvent<'a>>, Error> {
        match (self.state, packet) {
            (0, Packet::Data(b"packfile\n")) => {
                self.state = 1;
                Ok(None)
            }
            (1, Packet::Data([1, data @ ..])) if !data.is_empty() => {
                self.saw_pack = true;
                Ok(Some(FetchEvent::Pack(data)))
            }
            (1, Packet::Data([2, data @ ..])) => Ok(Some(FetchEvent::Progress(data))),
            (1, Packet::Data([3, data @ ..])) => {
                self.state = 3;
                Ok(Some(FetchEvent::RemoteError(data)))
            }
            (1, Packet::Flush) if self.saw_pack => {
                self.state = 2;
                Ok(Some(FetchEvent::Complete))
            }
            _ => {
                self.state = 3;
                Err(Error::InvalidFetchResponse)
            }
        }
    }

    /// Check that a successful flush was received before the transport ended.
    pub fn finish(&self) -> Result<(), Error> {
        if self.state == 2 {
            Ok(())
        } else {
            Err(Error::InvalidFetchResponse)
        }
    }
}

/// Incremental fetch response decoder for an arbitrarily fragmented byte stream.
///
/// The caller supplies a packet buffer of at least [`MAX_PACKET_LEN`] bytes and
/// must discard pack data on any transport, protocol, storage or validation
/// error. `finish` verifies framing only, not pack integrity or authentication.
pub struct FetchStream<'a> {
    buffer: &'a mut [u8],
    buffered: usize,
    response: FetchResponse,
    failed: bool,
}

impl<'a> FetchStream<'a> {
    /// Create a decoder using caller-owned packet storage.
    pub fn new(buffer: &'a mut [u8]) -> Result<Self, Error> {
        if buffer.len() < MAX_PACKET_LEN {
            return Err(Error::OutputTooSmall);
        }
        Ok(Self {
            buffer,
            buffered: 0,
            response: FetchResponse::new(),
            failed: false,
        })
    }

    /// Consume at most one packet. The event borrows the packet buffer until the next call.
    ///
    /// Retry with the unconsumed suffix until all input is consumed. Bytes after
    /// a completion or remote error are rejected rather than ignored.
    pub fn push(&mut self, input: &[u8]) -> Result<(usize, Option<FetchEvent<'_>>), Error> {
        if self.failed || (self.response.state >= 2 && !input.is_empty()) {
            self.failed = true;
            return Err(Error::InvalidFetchResponse);
        }
        let mut consumed = 0;
        if self.buffered < 4 {
            let count = core::cmp::min(4 - self.buffered, input.len());
            self.buffer[self.buffered..self.buffered + count].copy_from_slice(&input[..count]);
            self.buffered += count;
            consumed += count;
            if self.buffered < 4 {
                return Ok((consumed, None));
            }
        }
        let mut length = 0;
        for &byte in &self.buffer[..4] {
            match hex_digit(byte) {
                Some(digit) => length = length * 16 + digit,
                None => {
                    self.failed = true;
                    return Err(Error::InvalidLength);
                }
            }
        }
        let needed = match length {
            0..=2 => 4,
            4..=MAX_PACKET_LEN => length,
            _ => {
                self.failed = true;
                return Err(Error::InvalidLength);
            }
        };
        let count = core::cmp::min(needed - self.buffered, input.len() - consumed);
        self.buffer[self.buffered..self.buffered + count]
            .copy_from_slice(&input[consumed..consumed + count]);
        self.buffered += count;
        consumed += count;
        if self.buffered < needed {
            return Ok((consumed, None));
        }
        self.buffered = 0;
        let packet = match decode(&self.buffer[..needed]) {
            Ok(Some((packet, _))) => packet,
            _ => {
                self.failed = true;
                return Err(Error::InvalidLength);
            }
        };
        match self.response.accept(packet) {
            Ok(event) => Ok((consumed, event)),
            Err(error) => {
                self.failed = true;
                Err(error)
            }
        }
    }

    /// Verify that the entire response, including its final flush, was received.
    pub fn finish(&self) -> Result<(), Error> {
        if self.failed || self.buffered != 0 {
            return Err(Error::InvalidFetchResponse);
        }
        self.response.finish()
    }
}

/// A branch name and its advertised Git object ID, borrowed from the response.
#[derive(Debug, PartialEq, Eq)]
pub struct BranchRef<'a> {
    /// The lowercase hexadecimal SHA-1 or SHA-256 object ID.
    pub object_id: &'a [u8],
    /// The complete validated `refs/heads/` name.
    pub name: &'a [u8],
}

/// Parse a single data packet from a branch-list response without attributes.
///
/// This checks syntax, not the authenticity of the remote, existence of the
/// object, completeness of the response, or safety of checking it out. A flush
/// packet must still be received before the caller accepts the listing.
pub fn parse_branch_ref(payload: &[u8]) -> Result<BranchRef<'_>, Error> {
    let line = payload
        .strip_suffix(b"\n")
        .ok_or(Error::InvalidBranchAdvertisement)?;
    let separator = line
        .iter()
        .position(|&byte| byte == b' ')
        .ok_or(Error::InvalidBranchAdvertisement)?;
    let (object_id, with_space) = line.split_at(separator);
    let name = &with_space[1..];
    if !matches!(object_id.len(), 40 | 64)
        || !object_id
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(Error::InvalidBranchAdvertisement);
    }
    let branch = name
        .strip_prefix(b"refs/heads/")
        .ok_or(Error::InvalidBranchAdvertisement)?;
    if branch.is_empty()
        || branch.ends_with(b".")
        || branch.windows(2).any(|pair| pair == b".." || pair == b"@{")
        || branch
            .split(|&byte| byte == b'/')
            .any(|part| part.is_empty() || part.starts_with(b".") || part.ends_with(b".lock"))
        || branch.iter().any(|byte| {
            *byte <= b' '
                || *byte == 0x7f
                || matches!(byte, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        })
    {
        return Err(Error::InvalidBranchAdvertisement);
    }
    Ok(BranchRef { object_id, name })
}
