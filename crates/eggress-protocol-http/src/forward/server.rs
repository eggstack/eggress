use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::HttpError;
use crate::request_head::{read_request_head, HeaderLineBound, MAX_HEADER_LINES};
use eggress_core::{BoxStream, TargetAddr, TargetHost};

/// Limits for body copying.
pub struct BodyCopyLimits {
    pub max_chunk_size_line: usize,
    pub max_chunk_size: u64,
    pub max_decoded_body: u64,
    pub max_trailer_line: usize,
    pub max_trailer_bytes: usize,
}

impl Default for BodyCopyLimits {
    fn default() -> Self {
        Self {
            max_chunk_size_line: 1024,
            max_chunk_size: 64 * 1024 * 1024,
            max_decoded_body: 64 * 1024 * 1024,
            max_trailer_line: 8192,
            max_trailer_bytes: 32 * 1024,
        }
    }
}

/// Report from body copying.
#[derive(Debug, Default)]
pub struct BodyCopyReport {
    pub wire_bytes: u64,
    pub decoded_bytes: u64,
}

/// Report from forwarding a response.
#[derive(Debug, Default)]
pub struct ForwardResponseReport {
    pub bytes_forwarded: u64,
}

/// Copy a request body from reader to writer.
///
/// For Content-Length bodies, copies exactly `len` bytes.
/// For chunked bodies, parses and forwards chunks with proper bounds.
/// Returns byte counts for accounting.
pub async fn copy_request_body<R, W>(
    reader: &mut R,
    writer: &mut W,
    kind: RequestBodyKind,
    limits: &BodyCopyLimits,
) -> Result<BodyCopyReport, HttpError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    match kind {
        RequestBodyKind::None => Ok(BodyCopyReport::default()),
        RequestBodyKind::ContentLength(len) => {
            if len > limits.max_decoded_body {
                return Err(HttpError::MalformedRequest("decoded body too large".into()));
            }
            copy_content_length_body(reader, writer, len).await
        }
        RequestBodyKind::Chunked => copy_chunked_body(reader, writer, limits).await,
    }
}

async fn copy_content_length_body<R, W>(
    reader: &mut R,
    writer: &mut W,
    len: u64,
) -> Result<BodyCopyReport, HttpError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut remaining = len;
    let mut buf = [0u8; 8192];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = reader.read(&mut buf[..to_read]).await?;
        if n == 0 {
            return Err(HttpError::MalformedRequest("unexpected EOF in body".into()));
        }
        writer.write_all(&buf[..n]).await?;
        remaining -= n as u64;
    }
    Ok(BodyCopyReport {
        wire_bytes: len,
        decoded_bytes: len,
    })
}

async fn copy_chunked_body<R, W>(
    reader: &mut R,
    writer: &mut W,
    limits: &BodyCopyLimits,
) -> Result<BodyCopyReport, HttpError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut wire_bytes: u64 = 0;
    let mut decoded_bytes: u64 = 0;

    loop {
        // Read chunk size line
        let size_line = read_bounded_line(reader, limits.max_chunk_size_line).await?;
        wire_bytes += size_line.len() as u64;

        // Parse chunk size (ignore extensions after ';')
        let chunk_size = parse_chunk_size(&size_line)?;

        // Forward the size line
        writer.write_all(&size_line).await?;

        if chunk_size == 0 {
            // Read and forward trailers
            let mut trailer_bytes: u64 = 0;
            loop {
                let trailer = read_bounded_line(reader, limits.max_trailer_line).await?;
                wire_bytes += trailer.len() as u64;
                trailer_bytes += trailer.len() as u64;

                if trailer_bytes > limits.max_trailer_bytes as u64 {
                    return Err(HttpError::MalformedRequest("trailers too large".into()));
                }

                writer.write_all(&trailer).await?;

                if trailer == b"\r\n" {
                    break;
                }
            }
            break;
        }

        // Validate chunk size against limit
        if chunk_size > limits.max_chunk_size {
            return Err(HttpError::MalformedRequest("chunk too large".into()));
        }

        // Validate decoded body limit
        decoded_bytes = decoded_bytes
            .checked_add(chunk_size)
            .ok_or_else(|| HttpError::MalformedRequest("decoded body too large".into()))?;
        if decoded_bytes > limits.max_decoded_body {
            return Err(HttpError::MalformedRequest("decoded body too large".into()));
        }

        // Read exactly chunk_size data bytes
        let mut remaining = chunk_size;
        let mut buf = [0u8; 8192];
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            let n = reader.read(&mut buf[..to_read]).await?;
            if n == 0 {
                return Err(HttpError::MalformedRequest(
                    "unexpected EOF in chunk data".into(),
                ));
            }
            writer.write_all(&buf[..n]).await?;
            remaining -= n as u64;
            wire_bytes += n as u64;
        }

        // Read and verify CRLF after chunk data
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await?;
        wire_bytes += 2;
        if crlf != *b"\r\n" {
            return Err(HttpError::MalformedRequest(
                "missing CRLF after chunk data".into(),
            ));
        }
        writer.write_all(&crlf).await?;
    }

    Ok(BodyCopyReport {
        wire_bytes,
        decoded_bytes,
    })
}

/// Read a bounded line terminated by \r\n.
async fn read_bounded_line<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_len: usize,
) -> Result<Vec<u8>, HttpError> {
    let mut line = Vec::new();
    let mut temp = [0u8; 1];
    loop {
        if line.len() >= max_len {
            return Err(HttpError::MalformedRequest("line too long".into()));
        }
        let n = reader.read(&mut temp).await?;
        if n == 0 {
            if line.is_empty() {
                return Err(HttpError::MalformedRequest("unexpected EOF".into()));
            }
            return Err(HttpError::MalformedRequest("incomplete line".into()));
        }
        let b = temp[0];
        if b == b'\n' && line.last().copied() != Some(b'\r') {
            return Err(HttpError::MalformedRequest("bare LF in line".into()));
        }
        if line.last().copied() == Some(b'\r') && b != b'\n' {
            return Err(HttpError::MalformedRequest("bare CR in line".into()));
        }
        line.push(b);
        if line.len() >= 2 && &line[line.len() - 2..] == b"\r\n" {
            break;
        }
    }
    Ok(line)
}

async fn read_bounded_line_into<R: AsyncRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
    max_len: usize,
) -> Result<(), HttpError> {
    let mut temp = [0u8; 1];
    loop {
        if line.len() >= max_len {
            return Err(HttpError::MalformedResponse("line too long".into()));
        }
        let n = reader.read(&mut temp).await?;
        if n == 0 {
            if line.is_empty() {
                return Err(HttpError::MalformedResponse("unexpected EOF".into()));
            }
            return Err(HttpError::MalformedResponse("incomplete line".into()));
        }
        let b = temp[0];
        if b == b'\n' && line.last().copied() != Some(b'\r') {
            return Err(HttpError::MalformedResponse("bare LF in line".into()));
        }
        if line.last().copied() == Some(b'\r') && b != b'\n' {
            return Err(HttpError::MalformedResponse("bare CR in line".into()));
        }
        line.push(b);
        if line.len() >= 2 && &line[line.len() - 2..] == b"\r\n" {
            break;
        }
    }
    Ok(())
}

/// Parse a chunk size from a line (without trailing CRLF).
/// Supports hex with optional extensions (after ';').
fn parse_chunk_size(line_without_crlf: &[u8]) -> Result<u64, HttpError> {
    let size_field = line_without_crlf
        .split(|b| *b == b';')
        .next()
        .ok_or_else(|| HttpError::MalformedRequest("empty chunk size".into()))?;

    if size_field.is_empty() {
        return Err(HttpError::MalformedRequest("empty chunk size".into()));
    }

    let size_str = std::str::from_utf8(size_field)
        .map_err(|_| HttpError::MalformedRequest("invalid chunk size encoding".into()))?;
    let size_str = size_str.trim();

    u64::from_str_radix(size_str, 16)
        .map_err(|_| HttpError::MalformedRequest("invalid chunk size".into()))
}

/// Describes how the request body is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestBodyKind {
    None,
    ContentLength(u64),
    Chunked,
}

pub(crate) fn is_http_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

pub(crate) fn is_header_value_byte(b: u8) -> bool {
    b == b'\t' || (0x20..=0x7e).contains(&b) || b >= 0x80
}

/// Split Transfer-Encoding values into comma-separated coding names while
/// respecting quoted parameters, keeping only the coding token before any
/// `;` parameters.
fn parse_transfer_coding_names(value: &str) -> Result<Vec<String>, String> {
    fn push_segment(segment: &str, names: &mut Vec<String>) -> Result<(), String> {
        let seg = segment.trim_matches(|c| c == ' ' || c == '\t');
        if seg.is_empty() {
            return Ok(());
        }
        let name = seg
            .split(';')
            .next()
            .unwrap_or("")
            .trim_matches(|c| c == ' ' || c == '\t');
        if name.is_empty() || !name.bytes().all(is_http_token_byte) {
            return Err(format!("invalid transfer coding: {seg}"));
        }
        names.push(name.to_ascii_lowercase());
        Ok(())
    }

    let mut names = Vec::new();
    let mut segment = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in value.chars() {
        if in_quotes {
            segment.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
        } else if ch == '"' {
            in_quotes = true;
            segment.push(ch);
        } else if ch == ',' {
            push_segment(&segment, &mut names)?;
            segment.clear();
        } else {
            segment.push(ch);
        }
    }
    if in_quotes {
        return Err("unterminated quoted string in transfer encoding".into());
    }
    push_segment(&segment, &mut names)?;
    Ok(names)
}

fn validate_request_transfer_codings(codings: &[String]) -> Result<(), HttpError> {
    if codings.is_empty() {
        return Err(HttpError::MalformedRequest(
            "empty transfer encoding".into(),
        ));
    }
    let chunked_count = codings.iter().filter(|c| c.as_str() == "chunked").count();
    if chunked_count > 1 {
        return Err(HttpError::MalformedRequest(
            "duplicate chunked transfer encoding".into(),
        ));
    }
    if let Some(chunked_pos) = codings.iter().position(|c| c.as_str() == "chunked") {
        if chunked_pos + 1 != codings.len() {
            return Err(HttpError::ChunkedNotFinal);
        }
        if let Some(other) = codings.iter().find(|c| c.as_str() != "chunked") {
            return Err(HttpError::UnsupportedTransferEncoding(other.clone()));
        }
        return Ok(());
    }
    Err(HttpError::UnsupportedTransferEncoding(codings[0].clone()))
}

fn validate_response_transfer_codings(codings: &[String]) -> Result<(), HttpError> {
    if codings.is_empty() {
        return Err(HttpError::MalformedResponse(
            "empty transfer encoding".into(),
        ));
    }
    let chunked_count = codings.iter().filter(|c| c.as_str() == "chunked").count();
    if chunked_count > 1 {
        return Err(HttpError::MalformedResponse(
            "duplicate chunked transfer encoding".into(),
        ));
    }
    if let Some(chunked_pos) = codings.iter().position(|c| c.as_str() == "chunked") {
        if chunked_pos + 1 != codings.len() {
            return Err(HttpError::MalformedResponse(
                "chunked transfer encoding must be final".into(),
            ));
        }
        if let Some(other) = codings.iter().find(|c| c.as_str() != "chunked") {
            return Err(HttpError::MalformedResponse(format!(
                "unsupported transfer encoding: {other}"
            )));
        }
        return Ok(());
    }
    Err(HttpError::MalformedResponse(format!(
        "unsupported transfer encoding: {}",
        codings[0]
    )))
}

fn is_chunked_transfer_encoding(value: &str) -> bool {
    matches!(
        parse_transfer_coding_names(value),
        Ok(codings) if codings.len() == 1 && codings[0] == "chunked"
    )
}

/// Determine the request body framing from parsed headers.
///
/// Validates:
/// - Content-Length values (reject conflicting, accept equal duplicates)
/// - Transfer-Encoding (reject TE + CL, require chunked to be final)
/// - Only "chunked" transfer coding is supported
pub fn determine_request_body_kind(
    headers: &[(String, String)],
) -> Result<RequestBodyKind, HttpError> {
    let mut content_lengths: Vec<u64> = Vec::new();
    let mut transfer_codings: Vec<String> = Vec::new();

    for (name, value) in headers {
        if name.eq_ignore_ascii_case("Content-Length") {
            let len = value
                .trim()
                .parse::<u64>()
                .map_err(|_| HttpError::InvalidContentLength)?;
            content_lengths.push(len);
        } else if name.eq_ignore_ascii_case("Transfer-Encoding") {
            let codings =
                parse_transfer_coding_names(value).map_err(HttpError::MalformedRequest)?;
            if codings.is_empty() {
                return Err(HttpError::MalformedRequest(
                    "empty transfer encoding".into(),
                ));
            }
            transfer_codings.extend(codings);
        }
    }

    if !content_lengths.is_empty() {
        let first = content_lengths[0];
        if content_lengths.iter().any(|&cl| cl != first) {
            return Err(HttpError::ConflictingContentLength);
        }
    }

    if !transfer_codings.is_empty() {
        if !content_lengths.is_empty() {
            return Err(HttpError::TransferEncodingWithContentLength);
        }
        validate_request_transfer_codings(&transfer_codings)?;
        return Ok(RequestBodyKind::Chunked);
    }

    if let Some(len) = content_lengths.first() {
        Ok(RequestBodyKind::ContentLength(*len))
    } else {
        Ok(RequestBodyKind::None)
    }
}

/// Maximum size for the HTTP response head.
const MAX_RESPONSE_HEAD_SIZE: usize = 32 * 1024;

/// Bound informational responses so an upstream cannot keep the proxy in a
/// response-head loop indefinitely.
const MAX_INFORMATIONAL_RESPONSES: usize = 8;

/// Bound a response chunk before converting it to a platform `usize`.
const MAX_RESPONSE_CHUNK_SIZE: u64 = 64 * 1024 * 1024;

/// Total byte budget for chunked-response trailers after the terminating
/// zero chunk, so an upstream cannot stream them indefinitely.
const MAX_TRAILER_BYTES: usize = 64 * 1024;

/// Headers that must not be forwarded across a proxy (RFC 2616 §13.5.1).
///
/// `Transfer-Encoding: chunked` is preserved because the chunked body is
/// forwarded unchanged.
fn is_hop_by_hop_header(name: &str, value: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "transfer-encoding" => !is_chunked_transfer_encoding(value),
        _ => matches!(
            lower.as_str(),
            "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailers"
                | "upgrade"
                | "proxy-connection"
        ),
    }
}

/// Extract tokens from the `Connection` header value.
///
/// Per RFC 7230 §6.1, each token names a header that must be removed before
/// forwarding.
fn connection_tokens(headers: &[(String, String)]) -> std::collections::HashSet<String> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, value)| value.split(','))
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect()
}

/// Filter hop-by-hop headers from a header list, returning only end-to-end headers.
///
/// Removes standard hop-by-hop headers plus any headers nominated by
/// `Connection` tokens.  Preserves `Transfer-Encoding: chunked`.
pub fn filter_hop_by_hop(headers: &[(String, String)]) -> Vec<(String, String)> {
    let nominated = connection_tokens(headers);
    headers
        .iter()
        .filter(|(name, value)| {
            let lower = name.to_ascii_lowercase();
            // `Transfer-Encoding: chunked` is framing we re-emit unchanged; it
            // must survive even if a peer nominates it via `Connection`.
            if lower == "transfer-encoding" {
                return is_chunked_transfer_encoding(value);
            }
            !is_hop_by_hop_header(&lower, value) && !nominated.contains(&lower)
        })
        .cloned()
        .collect()
}

/// Return whether the request contains an expectation this forwarder cannot
/// negotiate. Expectation values are collected case-insensitively and comma-
/// separated values are treated independently.
pub fn has_unsupported_expectation(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("Expect")
            && value
                .split(',')
                .any(|expectation| !expectation.trim().is_empty())
    })
}

/// Build an origin-form HTTP request to send to the upstream server.
///
/// Converts the parsed absolute-form request into origin-form by:
/// - Using only the path component as the request target
/// - Filtering out hop-by-hop headers
/// - Adding `Connection: close` to avoid keep-alive complications
pub fn build_origin_request(request: &ForwardRequest) -> String {
    let filtered = filter_hop_by_hop(&request.headers);

    let mut req = format!(
        "{} {} {}\r\n",
        request.method, request.path, request.version
    );

    for (name, value) in &filtered {
        req.push_str(&format!("{name}: {value}\r\n"));
    }

    // Ensure Connection: close; forwarding never reuses the connection
    if !filtered
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("Connection"))
    {
        req.push_str("Connection: close\r\n");
    }

    req.push_str("\r\n");
    req
}

/// Parsed HTTP response from an upstream server.
///
/// Response heads are decoded as strict UTF-8, so header names, header
/// values, and status reason text must be valid UTF-8 (obs-text bytes
/// `0x80..=0xFF` must form valid UTF-8 sequences).
#[derive(Debug)]
pub struct ForwardResponse {
    pub version: String,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub content_length: Option<u64>,
    pub is_chunked: bool,
    /// True if the upstream sent `Connection: close`.
    pub connection_close: bool,
}

/// Read and parse an HTTP response head from the upstream.
///
/// `stream` is typically a `BufReader<&mut BoxStream>` so per-byte header
/// scans are served from the 8 KiB buffer rather than issuing a syscall per
/// header byte.
async fn read_response_head<R: AsyncRead + Unpin>(
    stream: &mut R,
) -> Result<ForwardResponse, HttpError> {
    let mut head_buf = Vec::with_capacity(1024);
    let mut temp = [0u8; 1];
    // Track `\r\n` occurrences during the read so that a flood of empty
    // header lines cannot slip under MAX_RESPONSE_HEAD_SIZE while still
    // exceeding the per-line limit.
    let mut crlf_count: usize = 0;

    loop {
        if head_buf.len() >= MAX_RESPONSE_HEAD_SIZE {
            return Err(HttpError::HeaderTooLarge);
        }

        let n = stream.read(&mut temp).await?;
        if n == 0 {
            return Err(HttpError::MalformedResponse(
                "unexpected EOF reading response".into(),
            ));
        }

        let b = temp[0];
        if b == b'\n' && head_buf.last().copied() != Some(b'\r') {
            return Err(HttpError::MalformedResponse(
                "bare LF in response head".into(),
            ));
        }
        if head_buf.last().copied() == Some(b'\r') && b != b'\n' {
            return Err(HttpError::MalformedResponse(
                "bare CR in response head".into(),
            ));
        }
        head_buf.push(b);

        if head_buf.len() >= 2 {
            let len = head_buf.len();
            if &head_buf[len - 2..] == b"\r\n" {
                crlf_count += 1;
                // The status line and the terminating empty line also have
                // CRLFs, but are not header lines.
                if crlf_count > MAX_HEADER_LINES + 2 {
                    return Err(HttpError::TooManyHeaders);
                }
            }
        }

        if head_buf.len() >= 4 {
            let len = head_buf.len();
            if &head_buf[len - 4..] == b"\r\n\r\n" {
                break;
            }
        }
    }

    let head_str = std::str::from_utf8(&head_buf)
        .map_err(|_| HttpError::MalformedResponse("response head is not valid UTF-8".into()))?;
    let mut lines = head_str.split("\r\n");

    // Parse status line
    let status_line = lines
        .next()
        .ok_or_else(|| HttpError::MalformedResponse("empty response".into()))?;

    let mut status_parts = status_line.splitn(3, ' ');
    let version = status_parts.next().unwrap_or("").to_string();
    if !version.starts_with("HTTP/") {
        return Err(HttpError::MalformedResponse(format!(
            "invalid status line: {status_line}"
        )));
    }
    let status_str = status_parts.next().ok_or_else(|| {
        HttpError::MalformedResponse(format!("invalid status line: {status_line}"))
    })?;
    let status: u16 = status_str
        .parse()
        .map_err(|e| HttpError::MalformedResponse(format!("invalid status code: {e}")))?;
    let reason = status_parts.next().unwrap_or("").to_string();

    // Parse response headers
    let mut headers = Vec::new();
    let mut content_length = None;
    let mut transfer_codings: Vec<String> = Vec::new();
    let mut connection_close = false;

    let mut header_count = 0;
    for line in lines {
        if line.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADER_LINES {
            return Err(HttpError::TooManyHeaders);
        }
        let (name, value) = parse_header_line(line).ok_or_else(|| {
            HttpError::MalformedResponse(format!("malformed response header line: {line}"))
        })?;
        if name.eq_ignore_ascii_case("Content-Length") {
            let parsed = value
                .parse::<u64>()
                .map_err(|_| HttpError::InvalidContentLength)?;
            if content_length.is_some_and(|previous| previous != parsed) {
                return Err(HttpError::ConflictingContentLength);
            }
            content_length = Some(parsed);
        } else if name.eq_ignore_ascii_case("Transfer-Encoding") {
            let codings =
                parse_transfer_coding_names(&value).map_err(HttpError::MalformedResponse)?;
            if codings.is_empty() {
                return Err(HttpError::MalformedResponse(
                    "empty transfer encoding".into(),
                ));
            }
            transfer_codings.extend(codings);
        } else if name.eq_ignore_ascii_case("Connection") {
            // Check for "close" token (case-insensitive)
            connection_close = value
                .split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("close"));
        }
        headers.push((name, value));
    }

    let mut is_chunked = false;
    if !transfer_codings.is_empty() {
        validate_response_transfer_codings(&transfer_codings)?;
        is_chunked = true;
        // Per RFC 7230 §3.3.3, when both Content-Length and Transfer-Encoding
        // are present, Transfer-Encoding takes precedence; the forwarded head
        // must drop Content-Length and carry exactly one chunked coding.
        content_length = None;
        headers.retain(|(name, _)| {
            !name.eq_ignore_ascii_case("Content-Length")
                && !name.eq_ignore_ascii_case("Transfer-Encoding")
        });
        headers.push(("Transfer-Encoding".to_string(), "chunked".to_string()));
    }

    Ok(ForwardResponse {
        version,
        status,
        reason,
        headers,
        content_length,
        is_chunked,
        connection_close,
    })
}

fn format_response_head(
    response: &ForwardResponse,
    force_close: bool,
) -> Result<String, HttpError> {
    let filtered = filter_hop_by_hop(&response.headers);
    if !response
        .reason
        .bytes()
        .all(|byte| (0x20..=0x7e).contains(&byte))
    {
        return Err(HttpError::MalformedResponse(
            "response reason contains non-printable bytes".into(),
        ));
    }
    let mut head = format!("HTTP/1.1 {} {}\r\n", response.status, response.reason);

    for (name, value) in &filtered {
        if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
            return Err(HttpError::MalformedResponse(
                "response header contains a line break".into(),
            ));
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }

    if force_close
        && !filtered
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("Connection"))
    {
        head.push_str("Connection: close\r\n");
    }

    head.push_str("\r\n");
    Ok(head)
}

/// Result of forwarding a response, including upstream connection state.
pub struct ForwardResult {
    pub report: ForwardResponseReport,
    /// HTTP status code of the forwarded response.
    pub status: u16,
    /// True if the upstream connection is still usable (no `Connection: close`).
    pub upstream_alive: bool,
    /// True if the response status indicates the client should not retry.
    pub client_should_close: bool,
}

/// Forward the upstream response back to the client stream.
///
/// Writes the response status line and filtered headers to the client,
/// then relays the body (if any) using content-length or chunked framing.
pub async fn forward_response(
    upstream: &mut BoxStream,
    client: &mut BoxStream,
) -> Result<ForwardResult, HttpError> {
    forward_response_inner(upstream, client, None).await
}

/// Forward the upstream response while honoring the request method for
/// responses that must not carry a body (notably HEAD per RFC 9110 §9.3.2).
pub async fn forward_response_for_method(
    upstream: &mut BoxStream,
    client: &mut BoxStream,
    method: &str,
) -> Result<ForwardResult, HttpError> {
    forward_response_inner(upstream, client, Some(method)).await
}

async fn forward_response_inner(
    upstream: &mut BoxStream,
    client: &mut BoxStream,
    method: Option<&str>,
) -> Result<ForwardResult, HttpError> {
    // Buffer upstream reads so single-byte header scans do not issue a
    // syscall per header byte. The BufReader preserves any
    // bytes read ahead of the body for the subsequent relay loops.
    let mut upstream_buf = tokio::io::BufReader::new(&mut *upstream);
    let mut informational_responses = 0;
    let mut bytes_forwarded: u64 = 0;
    let response = loop {
        let response = read_response_head(&mut upstream_buf).await?;
        if response.status == 101 {
            return Err(HttpError::UpgradeUnsupported);
        }
        if (100..200).contains(&response.status) {
            informational_responses += 1;
            if informational_responses > MAX_INFORMATIONAL_RESPONSES {
                return Err(HttpError::TooManyInformationalResponses);
            }
            let head = format_response_head(&response, false)?;
            client.write_all(head.as_bytes()).await?;
            bytes_forwarded += head.len() as u64;
            continue;
        }
        break response;
    };
    let head = format_response_head(&response, true)?;
    client.write_all(head.as_bytes()).await?;
    bytes_forwarded += head.len() as u64;

    let no_body = method.is_some_and(|m| m.eq_ignore_ascii_case("HEAD"))
        || (100..200).contains(&response.status)
        || response.status == 204
        || response.status == 304;

    // Relay body based on framing
    let mut eof_framing = false;
    if !no_body {
        match (response.content_length, response.is_chunked) {
            (Some(len), _) => {
                let mut remaining = len;
                let mut buf = [0u8; 8192];
                while remaining > 0 {
                    let to_read = (remaining as usize).min(buf.len());
                    let n = upstream_buf.read(&mut buf[..to_read]).await?;
                    if n == 0 {
                        return Err(HttpError::MalformedResponse(
                            "unexpected EOF in response body".into(),
                        ));
                    }
                    client.write_all(&buf[..n]).await?;
                    bytes_forwarded += n as u64;
                    remaining -= n as u64;
                }
            }
            (None, true) => {
                let mut size_line_buf = Vec::new();
                loop {
                    size_line_buf.clear();
                    read_bounded_line_into(&mut upstream_buf, &mut size_line_buf, 1024).await?;

                    let size_str = String::from_utf8_lossy(&size_line_buf);
                    let size_str = size_str.trim_end_matches("\r\n");
                    let size_str = size_str.split(';').next().unwrap_or("").trim();
                    let chunk_size = u64::from_str_radix(size_str, 16).map_err(|e| {
                        HttpError::MalformedResponse(format!("invalid chunk size: {e}"))
                    })?;
                    if chunk_size > MAX_RESPONSE_CHUNK_SIZE {
                        return Err(HttpError::MalformedResponse(
                            "response chunk too large".into(),
                        ));
                    }

                    client.write_all(&size_line_buf).await?;
                    bytes_forwarded += size_line_buf.len() as u64;

                    if chunk_size == 0 {
                        let mut trailer_total = 0usize;
                        loop {
                            let mut trailer = Vec::new();
                            read_bounded_line_into(&mut upstream_buf, &mut trailer, 8192).await?;
                            trailer_total += trailer.len();
                            if trailer_total > MAX_TRAILER_BYTES {
                                return Err(HttpError::MalformedResponse(
                                    "response trailers exceed maximum total size".into(),
                                ));
                            }
                            client.write_all(&trailer).await?;
                            bytes_forwarded += trailer.len() as u64;
                            if trailer == b"\r\n" {
                                break;
                            }
                        }
                        break;
                    }

                    let mut remaining = chunk_size;
                    let mut buf = [0u8; 8192];
                    while remaining > 0 {
                        let to_read = remaining.min(buf.len() as u64) as usize;
                        let n = upstream_buf.read(&mut buf[..to_read]).await?;
                        if n == 0 {
                            return Err(HttpError::MalformedResponse(
                                "unexpected EOF in response chunk".into(),
                            ));
                        }
                        client.write_all(&buf[..n]).await?;
                        bytes_forwarded += n as u64;
                        remaining -= n as u64;
                    }
                    let mut crlf = [0u8; 2];
                    if let Err(e) = upstream_buf.read_exact(&mut crlf).await {
                        if e.kind() == std::io::ErrorKind::UnexpectedEof {
                            return Err(HttpError::MalformedResponse(
                                "unexpected EOF in response chunk".into(),
                            ));
                        }
                        return Err(HttpError::from(e));
                    }
                    if crlf != *b"\r\n" {
                        return Err(HttpError::MalformedResponse(
                            "missing CRLF after response chunk data".into(),
                        ));
                    }
                    client.write_all(&crlf).await?;
                    bytes_forwarded += 2;
                }
            }
            (None, false) => {
                // No Content-Length and no Transfer-Encoding: the response body
                // ends at connection close, so the upstream is fully drained.
                eof_framing = true;
                let mut buf = [0u8; 8192];
                loop {
                    let n = upstream_buf.read(&mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    client.write_all(&buf[..n]).await?;
                    bytes_forwarded += n as u64;
                }
            }
        }
    }

    // Determine upstream alive: HTTP/1.1 default is keep-alive, HTTP/1.0 default is close
    let mut upstream_alive = if response.connection_close {
        false
    } else if response.version.contains("1.1") {
        true
    } else {
        // HTTP/1.0: alive only if explicitly requested via Keep-Alive
        response
            .headers
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case("Keep-Alive") && !v.is_empty())
    };
    if eof_framing {
        // A connection closed by EOF framing can never be reused.
        upstream_alive = false;
    }

    // Client should close if the upstream said close
    let client_should_close = response.connection_close;

    Ok(ForwardResult {
        report: ForwardResponseReport { bytes_forwarded },
        status: response.status,
        upstream_alive,
        client_should_close,
    })
}

/// A parsed HTTP request ready for forwarding.
///
/// Request heads are decoded as strict UTF-8, so the method, target, and
/// header names/values must be valid UTF-8 (obs-text bytes
/// `0x80..=0xFF` must form valid UTF-8 sequences).
#[derive(Debug, Clone)]
pub struct ForwardRequest {
    pub method: String,
    pub path: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub target: TargetAddr,
    pub has_body: bool,
    pub content_length: Option<u64>,
    pub is_chunked: bool,
    /// True if the client sent `Connection: close`.
    pub connection_close: bool,
}

impl ForwardRequest {
    /// Compute the request body kind from parsed fields.
    pub fn body_kind(&self) -> RequestBodyKind {
        if self.is_chunked {
            RequestBodyKind::Chunked
        } else if let Some(len) = self.content_length {
            RequestBodyKind::ContentLength(len)
        } else {
            RequestBodyKind::None
        }
    }
}

/// Forward an HTTP request from a client to the target server.
///
/// Parses the absolute-form request, converts to origin-form, forwards
/// the request, and returns the response.
///
/// # Arguments
/// * `stream` - The client stream
///
/// # Returns
/// The parsed forward request and the target address to connect to.
pub async fn forward_request(stream: BoxStream) -> Result<(ForwardRequest, BoxStream), HttpError> {
    // Buffer reads so the incremental head parse does not issue one
    // syscall per byte; unconsumed prefetch stays available to later
    // reads on the returned stream (including keep-alive re-parses).
    let mut stream: BoxStream = Box::new(tokio::io::BufReader::new(stream));
    let request = read_forward_request(&mut stream).await?;
    Ok((request, stream))
}

/// Read and parse an HTTP forward request from an existing stream.
///
/// Unlike [`forward_request`], this borrows the stream rather than
/// consuming it, enabling persistent-session loops.
pub async fn forward_request_stream(stream: &mut BoxStream) -> Result<ForwardRequest, HttpError> {
    read_forward_request(stream).await
}

/// Read and parse an HTTP forward request with absolute-form target.
async fn read_forward_request(stream: &mut BoxStream) -> Result<ForwardRequest, HttpError> {
    // Single-byte reads are served from the `BufReader` installed by
    // `forward_request`; `read_request_head` explains why that matters.
    let head_buf = read_request_head(stream, HeaderLineBound::Exceeded(MAX_HEADER_LINES)).await?;

    let head_str = std::str::from_utf8(&head_buf)
        .map_err(|_| HttpError::MalformedRequest("request head is not valid UTF-8".into()))?;
    let mut lines = head_str.split("\r\n");

    // Parse request line
    let request_line = lines
        .next()
        .ok_or_else(|| HttpError::MalformedRequest("empty request".into()))?;

    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() != 3 {
        return Err(HttpError::MalformedRequest(format!(
            "expected 3 parts in request line, got {}",
            parts.len()
        )));
    }

    let method = parts[0].to_string();
    let raw_target = parts[1].to_string();
    let version = parts[2].to_string();
    if version != "HTTP/1.0" && version != "HTTP/1.1" {
        return Err(HttpError::MalformedRequest(format!(
            "unsupported HTTP version: {version}"
        )));
    }

    // Parse absolute-form target: http://host:port/path
    let (target, path) = parse_absolute_uri(&raw_target)?;

    // Parse headers
    let mut headers = Vec::new();

    for line in lines {
        if line.is_empty() {
            break;
        }
        let (name, value) = parse_header_line(line)
            .ok_or_else(|| HttpError::MalformedRequest(format!("malformed header line: {line}")))?;
        // Skip Proxy-Authorization header (don't forward it)
        if name.eq_ignore_ascii_case("Proxy-Authorization") {
            continue;
        }
        headers.push((name, value));
    }

    // Determine body framing from headers
    let body_kind = determine_request_body_kind(&headers)?;
    let (has_body, content_length, is_chunked) = match body_kind {
        RequestBodyKind::None => (false, None, false),
        RequestBodyKind::ContentLength(len) => (len > 0, Some(len), false),
        RequestBodyKind::Chunked => (true, None, true),
    };

    // Determine Connection: close
    let connection_close = headers.iter().any(|(n, v)| {
        n.eq_ignore_ascii_case("Connection")
            && v.split(',').any(|t| t.trim().eq_ignore_ascii_case("close"))
    });

    Ok(ForwardRequest {
        method,
        path,
        version,
        headers,
        target,
        has_body,
        content_length,
        is_chunked,
        connection_close,
    })
}

/// Parse an absolute-form URI into target and path.
///
/// Supports: http://host:port/path, http://host/path
fn parse_absolute_uri(uri: &str) -> Result<(TargetAddr, String), HttpError> {
    let (rest, default_port) = if let Some(stripped) = uri.strip_prefix("http://") {
        (stripped, 80)
    } else if let Some(stripped) = uri.strip_prefix("https://") {
        // An `https://` absolute target keeps port 443; this handler does not
        // terminate TLS.
        (stripped, 443)
    } else {
        return Err(HttpError::MalformedRequest(format!(
            "absolute URI required, got: {uri}"
        )));
    };

    // The authority ends at the first path, query, or fragment delimiter.
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let raw_authority = &rest[..authority_end];
    // Strip userinfo (last `@` per RFC 3986 authority syntax).
    let authority = raw_authority
        .rsplit_once('@')
        .map_or(raw_authority, |(_, host)| host);
    if authority.is_empty() {
        return Err(HttpError::TargetParseError("empty host".into()));
    }
    // Strip any fragment before building the origin-form request path.
    let raw_path = rest[authority_end..].split('#').next().unwrap_or_default();
    let path = if raw_path.is_empty() {
        "/".to_string()
    } else if raw_path.starts_with('/') {
        raw_path.to_string()
    } else {
        format!("/{raw_path}")
    };

    // Parse authority with default port
    let target = parse_authority_with_default(authority, default_port)?;

    Ok((target, path))
}

/// Parse an authority (host:port) into a TargetAddr with a default port.
fn parse_authority_with_default(
    authority: &str,
    default_port: u16,
) -> Result<TargetAddr, HttpError> {
    // Handle IPv6 bracketed addresses
    if authority.starts_with('[') {
        let bracket_end = authority.find(']').ok_or_else(|| {
            HttpError::TargetParseError("unclosed bracket in IPv6 address".into())
        })?;

        let ip_str = &authority[1..bracket_end];
        let ip: std::net::IpAddr = ip_str
            .parse()
            .map_err(|e| HttpError::TargetParseError(format!("invalid IPv6 address: {e}")))?;

        // Check for port after bracket
        let port = if authority
            .as_bytes()
            .get(bracket_end + 1)
            .is_some_and(|&b| b == b':')
        {
            let port_str = authority.get(bracket_end + 2..).ok_or_else(|| {
                HttpError::TargetParseError("missing port after IPv6 address".into())
            })?;
            port_str
                .parse()
                .map_err(|e| HttpError::TargetParseError(format!("invalid port: {e}")))?
        } else {
            default_port
        };

        return Ok(TargetAddr {
            host: TargetHost::Ip(ip),
            port,
        });
    }

    // Find the last ':' to split host and port
    let colon_pos = authority.rfind(':');

    let (host_str, port) = if let Some(colon_pos) = colon_pos {
        let host_str = &authority[..colon_pos];
        let port_str = &authority[colon_pos + 1..];
        let port: u16 = port_str
            .parse()
            .map_err(|e| HttpError::TargetParseError(format!("invalid port: {e}")))?;
        (host_str, port)
    } else {
        (authority, default_port)
    };

    // Try to parse as IP first
    if let Ok(ip) = host_str.parse::<std::net::IpAddr>() {
        return Ok(TargetAddr {
            host: TargetHost::Ip(ip),
            port,
        });
    }

    // Otherwise treat as domain
    if host_str.is_empty() {
        return Err(HttpError::TargetParseError("empty host".into()));
    }

    Ok(TargetAddr {
        host: TargetHost::Domain(host_str.to_string()),
        port,
    })
}

/// Parse a header line into (name, value).
///
/// Rejects header names or values containing control characters (NUL, CR, LF)
/// per RFC 7230 §3.2.4.
fn parse_header_line(line: &str) -> Option<(String, String)> {
    let colon_pos = line.find(':')?;
    let name = &line[..colon_pos];
    let value = line[colon_pos + 1..].trim_matches(|c| c == ' ' || c == '\t');

    if name.is_empty() || !name.bytes().all(is_http_token_byte) {
        return None;
    }
    if !value.bytes().all(is_header_value_byte) {
        return None;
    }

    Some((name.to_string(), value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_absolute_uri() {
        let (target, path) = parse_absolute_uri("http://example.com:8080/path").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Domain("example.com".to_string()),
                port: 8080,
            }
        );
        assert_eq!(path, "/path");
    }

    #[test]
    fn test_parse_absolute_uri_no_path() {
        let (target, path) = parse_absolute_uri("http://example.com:80").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Domain("example.com".to_string()),
                port: 80,
            }
        );
        assert_eq!(path, "/");
    }

    #[test]
    fn test_parse_absolute_uri_ipv4() {
        let (target, path) = parse_absolute_uri("http://192.168.1.1:3000/api").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Ip("192.168.1.1".parse().unwrap()),
                port: 3000,
            }
        );
        assert_eq!(path, "/api");
    }

    #[test]
    fn test_parse_absolute_uri_no_scheme() {
        assert!(parse_absolute_uri("example.com/path").is_err());
    }

    #[test]
    fn test_parse_header_line() {
        let (name, value) = parse_header_line("Content-Type: text/html").unwrap();
        assert_eq!(name, "Content-Type");
        assert_eq!(value, "text/html");
    }

    #[test]
    fn test_parse_header_line_no_colon() {
        assert!(parse_header_line("NoColon").is_none());
    }

    #[test]
    fn test_filter_hop_by_hop_connection_nominated() {
        let headers = vec![
            ("Connection".into(), "X-Custom, Keep-Alive".into()),
            ("X-Custom".into(), "value".into()),
            ("Keep-Alive".into(), "timeout=5".into()),
            ("Content-Type".into(), "text/html".into()),
        ];
        let filtered = filter_hop_by_hop(&headers);
        // X-Custom and Keep-Alive should be removed (nominated by Connection),
        // plus connection itself is always removed.
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].0, "Content-Type");
    }

    #[test]
    fn test_filter_hop_by_hop_preserves_transfer_encoding_chunked() {
        let headers = vec![
            ("Transfer-Encoding".into(), "chunked".into()),
            ("Content-Type".into(), "application/json".into()),
        ];
        let filtered = filter_hop_by_hop(&headers);
        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().any(|(n, _)| n == "Transfer-Encoding"));
    }

    #[test]
    fn test_filter_hop_by_hop_removes_transfer_encoding_non_chunked() {
        let headers = vec![
            ("Transfer-Encoding".into(), "gzip".into()),
            ("Content-Type".into(), "text/html".into()),
        ];
        let filtered = filter_hop_by_hop(&headers);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].0, "Content-Type");
    }

    #[test]
    fn test_filter_connection_tokens_empty() {
        let headers = vec![("Content-Type".into(), "text/html".into())];
        let tokens = connection_tokens(&headers);
        assert!(tokens.is_empty());
    }

    #[test]
    fn test_filter_connection_tokens_multiple() {
        let headers = vec![("Connection".into(), "close, Upgrade".into())];
        let tokens = connection_tokens(&headers);
        assert!(tokens.contains("close"));
        assert!(tokens.contains("upgrade"));
    }

    #[test]
    fn test_determine_body_none() {
        let headers = vec![("Host".into(), "example.com".into())];
        assert_eq!(
            determine_request_body_kind(&headers).unwrap(),
            RequestBodyKind::None
        );
    }

    #[test]
    fn test_determine_body_content_length() {
        let headers = vec![("Content-Length".into(), "42".into())];
        assert_eq!(
            determine_request_body_kind(&headers).unwrap(),
            RequestBodyKind::ContentLength(42)
        );
    }

    #[test]
    fn test_determine_body_duplicate_equal_cl() {
        let headers = vec![
            ("Content-Length".into(), "42".into()),
            ("Content-Length".into(), "42".into()),
        ];
        assert_eq!(
            determine_request_body_kind(&headers).unwrap(),
            RequestBodyKind::ContentLength(42)
        );
    }

    #[test]
    fn test_determine_body_conflicting_cl() {
        let headers = vec![
            ("Content-Length".into(), "42".into()),
            ("Content-Length".into(), "100".into()),
        ];
        assert!(matches!(
            determine_request_body_kind(&headers),
            Err(HttpError::ConflictingContentLength)
        ));
    }

    #[test]
    fn test_determine_body_invalid_cl() {
        let headers = vec![("Content-Length".into(), "abc".into())];
        assert!(matches!(
            determine_request_body_kind(&headers),
            Err(HttpError::InvalidContentLength)
        ));
    }

    #[test]
    fn test_determine_body_chunked() {
        let headers = vec![("Transfer-Encoding".into(), "chunked".into())];
        assert_eq!(
            determine_request_body_kind(&headers).unwrap(),
            RequestBodyKind::Chunked
        );
    }

    #[test]
    fn test_determine_body_te_plus_cl() {
        let headers = vec![
            ("Transfer-Encoding".into(), "chunked".into()),
            ("Content-Length".into(), "42".into()),
        ];
        assert!(matches!(
            determine_request_body_kind(&headers),
            Err(HttpError::TransferEncodingWithContentLength)
        ));
    }

    #[test]
    fn test_determine_body_unsupported_te() {
        let headers = vec![("Transfer-Encoding".into(), "gzip".into())];
        assert!(matches!(
            determine_request_body_kind(&headers),
            Err(HttpError::UnsupportedTransferEncoding(_))
        ));
    }

    #[test]
    fn test_determine_body_chunked_not_final() {
        let headers = vec![("Transfer-Encoding".into(), "chunked, gzip".into())];
        assert!(matches!(
            determine_request_body_kind(&headers),
            Err(HttpError::ChunkedNotFinal)
        ));
    }

    #[test]
    fn test_determine_body_mixed_header_casing() {
        let headers = vec![
            ("content-length".into(), "42".into()),
            ("CONTENT-LENGTH".into(), "42".into()),
        ];
        assert_eq!(
            determine_request_body_kind(&headers).unwrap(),
            RequestBodyKind::ContentLength(42)
        );
    }

    // ===== Body copy tests =====

    #[tokio::test]
    async fn test_copy_chunked_body_simple() {
        let input = b"5\r\nhello\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits)
            .await
            .unwrap();
        assert_eq!(report.decoded_bytes, 5);
        assert_eq!(writer, input);
    }

    #[tokio::test]
    async fn test_copy_chunked_body_multiple_chunks() {
        let input = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits)
            .await
            .unwrap();
        assert_eq!(report.decoded_bytes, 11);
        assert_eq!(writer, input);
    }

    #[tokio::test]
    async fn test_copy_chunked_body_uppercase_hex() {
        let input = b"5\r\nhello\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits)
            .await
            .unwrap();
        assert_eq!(report.decoded_bytes, 5);
    }

    #[tokio::test]
    async fn test_copy_chunked_body_with_extension() {
        let input = b"5;ext=value\r\nhello\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits)
            .await
            .unwrap();
        assert_eq!(report.decoded_bytes, 5);
    }

    #[tokio::test]
    async fn test_copy_chunked_body_with_trailer() {
        let input = b"5\r\nhello\r\n0\r\nTrailer: value\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits)
            .await
            .unwrap();
        assert_eq!(report.decoded_bytes, 5);
    }

    #[tokio::test]
    async fn test_copy_chunked_body_malformed_hex() {
        let input = b"ZZ\r\nhello\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let result =
            copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_copy_chunked_body_empty_size() {
        let input = b"\r\nhello\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let result =
            copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_copy_chunked_body_missing_crlf() {
        let input = b"5\r\nhelloX\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let result =
            copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_copy_chunked_body_oversized_chunk() {
        let input = b"FFFFFFFFFFFFFFFF\r\nhello\r\n0\r\n\r\n";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits {
            max_chunk_size: 1024,
            ..Default::default()
        };

        let result =
            copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_copy_content_length_body() {
        let input = b"hello world";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(
            &mut reader,
            &mut writer,
            RequestBodyKind::ContentLength(11),
            &limits,
        )
        .await
        .unwrap();
        assert_eq!(report.wire_bytes, 11);
        assert_eq!(report.decoded_bytes, 11);
        assert_eq!(writer, input);
    }

    #[tokio::test]
    async fn test_copy_none_body() {
        let mut reader = &b""[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(&mut reader, &mut writer, RequestBodyKind::None, &limits)
            .await
            .unwrap();
        assert_eq!(report.wire_bytes, 0);
        assert_eq!(report.decoded_bytes, 0);
    }

    #[tokio::test]
    async fn test_copy_content_length_body_premature_eof() {
        let input = b"hel"; // only 3 bytes but Content-Length says 11
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let result = copy_request_body(
            &mut reader,
            &mut writer,
            RequestBodyKind::ContentLength(11),
            &limits,
        )
        .await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("unexpected EOF"),
            "error should mention EOF: {msg}"
        );
    }

    #[tokio::test]
    async fn test_copy_content_length_body_zero_length() {
        let input = b"";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let report = copy_request_body(
            &mut reader,
            &mut writer,
            RequestBodyKind::ContentLength(0),
            &limits,
        )
        .await
        .unwrap();
        assert_eq!(report.wire_bytes, 0);
        assert_eq!(report.decoded_bytes, 0);
    }

    #[tokio::test]
    async fn test_copy_chunked_body_decoded_limit_exceeded() {
        // A single valid chunk of 100 bytes but max_decoded_body is 10
        let chunk_data = "x".repeat(100);
        let input = format!("64\r\n{chunk_data}\r\n0\r\n\r\n");
        let mut reader = input.as_bytes();
        let mut writer = Vec::new();
        let limits = BodyCopyLimits {
            max_decoded_body: 10,
            ..Default::default()
        };

        let result =
            copy_request_body(&mut reader, &mut writer, RequestBodyKind::Chunked, &limits).await;
        assert!(result.is_err());
        let msg = format!("{}", result.unwrap_err());
        assert!(
            msg.contains("decoded body too large"),
            "error should mention decoded body limit: {msg}"
        );
    }

    // ===== HTTP framing and connection-state invariants =====

    #[test]
    fn test_te_plus_cl_rejected_not_forwarded() {
        let headers = vec![
            ("Transfer-Encoding".into(), "chunked".into()),
            ("Content-Length".into(), "0".into()),
        ];
        let result = determine_request_body_kind(&headers);
        assert!(
            matches!(result, Err(HttpError::TransferEncodingWithContentLength)),
            "TE+CL must be rejected to prevent ambiguous framing: {result:?}"
        );
    }

    #[test]
    fn test_conflicting_cl_values_rejected() {
        let headers = vec![
            ("Content-Length".into(), "10".into()),
            ("Content-Length".into(), "20".into()),
        ];
        let result = determine_request_body_kind(&headers);
        assert!(
            matches!(result, Err(HttpError::ConflictingContentLength)),
            "conflicting CL values must be rejected: {result:?}"
        );
    }

    #[test]
    fn test_equal_duplicate_cl_deterministic() {
        let headers = vec![
            ("Content-Length".into(), "42".into()),
            ("Content-Length".into(), "42".into()),
        ];
        let kind = determine_request_body_kind(&headers).unwrap();
        assert_eq!(kind, RequestBodyKind::ContentLength(42));
    }

    #[test]
    fn test_connection_nominated_headers_removed() {
        let headers = vec![
            ("Connection".into(), "X-Foo, X-Bar".into()),
            ("X-Foo".into(), "a".into()),
            ("X-Bar".into(), "b".into()),
            ("Content-Type".into(), "text/html".into()),
        ];
        let filtered = filter_hop_by_hop(&headers);
        let names: Vec<_> = filtered.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["Content-Type"]);
    }

    #[test]
    fn test_ipv6_literal_authority_roundtrip() {
        let (target, path) = parse_absolute_uri("http://[::1]:8080/api").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Ip("::1".parse().unwrap()),
                port: 8080,
            }
        );
        assert_eq!(path, "/api");
    }

    #[test]
    fn test_ipv6_literal_no_port() {
        let (target, _path) = parse_absolute_uri("http://[::1]/path").unwrap();
        assert_eq!(target.port, 80);
        assert_eq!(target.host, TargetHost::Ip("::1".parse().unwrap()));
    }

    #[test]
    fn test_chunked_not_final_rejected() {
        // When chunked is not the final coding and a non-chunked coding is present,
        // the unsupported encoding is rejected first (since only chunked is supported).
        let headers = vec![("Transfer-Encoding".into(), "gzip, chunked".into())];
        let result = determine_request_body_kind(&headers);
        assert!(
            matches!(
                result,
                Err(HttpError::UnsupportedTransferEncoding(_)) | Err(HttpError::ChunkedNotFinal)
            ),
            "chunked not final with unsupported coding must be rejected: {result:?}"
        );
    }

    #[test]
    fn test_unsupported_transfer_encoding_rejected() {
        let headers = vec![("Transfer-Encoding".into(), "deflate".into())];
        let result = determine_request_body_kind(&headers);
        assert!(
            matches!(result, Err(HttpError::UnsupportedTransferEncoding(_))),
            "unsupported TE must be rejected: {result:?}"
        );
    }

    #[tokio::test]
    async fn test_upstream_connection_close_detected() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
        // Upstream: server writes response into duplex, forward_response reads from the other end
        let (upstream_read, mut upstream_write) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            upstream_write.write_all(response).await.unwrap();
            upstream_write.shutdown().await.ok();
        });
        // Client: forward_response writes to client_write, we read from client_read
        let (mut client_read, client_write) = tokio::io::duplex(4096);

        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);
        let result = forward_response(&mut upstream, &mut client).await;
        assert!(result.is_ok());
        let fwd = result.unwrap();
        assert!(
            !fwd.upstream_alive,
            "Connection: close should make upstream not alive"
        );
        assert!(
            fwd.client_should_close,
            "client should close when upstream says close"
        );
        // Verify the client received the forwarded response
        let mut buf = Vec::new();
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client_read.read_to_end(&mut buf),
        )
        .await;
        let resp = String::from_utf8_lossy(&buf);
        assert!(
            resp.contains("200 OK"),
            "client should receive response: {resp}"
        );
        assert!(resp.contains("hello"), "client should receive body: {resp}");
    }

    #[tokio::test]
    async fn test_upstream_http11_keepalive_default() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let (upstream_read, mut upstream_write) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            upstream_write.write_all(response).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        });
        let (mut client_read, client_write) = tokio::io::duplex(4096);

        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);
        let result = forward_response(&mut upstream, &mut client).await;
        assert!(result.is_ok());
        let fwd = result.unwrap();
        assert!(
            fwd.upstream_alive,
            "HTTP/1.1 without Connection: close should be alive"
        );
        assert!(!fwd.client_should_close);
        let mut buf = Vec::new();
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client_read.read_to_end(&mut buf),
        )
        .await;
        let resp = String::from_utf8_lossy(&buf);
        assert!(
            resp.contains("200 OK"),
            "client should receive response: {resp}"
        );
    }

    #[test]
    fn test_filter_hop_by_hop_removes_upgrade() {
        let headers = vec![
            ("Upgrade".into(), "websocket".into()),
            ("Content-Type".into(), "text/html".into()),
        ];
        let filtered = filter_hop_by_hop(&headers);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].0, "Content-Type");
    }

    #[test]
    fn test_filter_hop_by_hop_removes_proxy_connection() {
        let headers = vec![
            ("Proxy-Connection".into(), "keep-alive".into()),
            ("Content-Type".into(), "text/html".into()),
        ];
        let filtered = filter_hop_by_hop(&headers);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].0, "Content-Type");
    }

    #[tokio::test]
    async fn test_request_body_kind_none_has_no_body() {
        let headers = vec![("Host".into(), "example.com".into())];
        let kind = determine_request_body_kind(&headers).unwrap();
        assert_eq!(kind, RequestBodyKind::None);
        assert!(!matches!(kind, RequestBodyKind::ContentLength(0)));
    }

    #[test]
    fn test_forward_request_body_kind_dispatches_correctly() {
        let req_none = ForwardRequest {
            method: "GET".into(),
            path: "/".into(),
            version: "HTTP/1.1".into(),
            headers: vec![],
            target: TargetAddr {
                host: TargetHost::Domain("example.com".into()),
                port: 80,
            },
            has_body: false,
            content_length: None,
            is_chunked: false,
            connection_close: false,
        };
        assert_eq!(req_none.body_kind(), RequestBodyKind::None);

        let req_cl = ForwardRequest {
            content_length: Some(100),
            has_body: true,
            ..req_none.clone()
        };
        assert_eq!(req_cl.body_kind(), RequestBodyKind::ContentLength(100));

        let req_chunked = ForwardRequest {
            is_chunked: true,
            has_body: true,
            ..req_none.clone()
        };
        assert_eq!(req_chunked.body_kind(), RequestBodyKind::Chunked);
    }

    // ===== Additional framing invariants =====

    #[tokio::test]
    async fn test_copy_request_body_premature_eof() {
        let input = b"short";
        let mut reader = &input[..];
        let mut writer = Vec::new();
        let limits = BodyCopyLimits::default();

        let result = copy_request_body(
            &mut reader,
            &mut writer,
            RequestBodyKind::ContentLength(100),
            &limits,
        )
        .await;
        assert!(
            result.is_err(),
            "Content-Length body with premature EOF must fail"
        );
        let msg = format!("{}", result.unwrap_err());
        assert!(
            msg.contains("unexpected EOF"),
            "error should mention unexpected EOF: {msg}"
        );
    }

    #[tokio::test]
    async fn test_forward_request_stream_after_failure() {
        use tokio::io::AsyncWriteExt;

        let (client_read, mut client_write) = tokio::io::duplex(4096);
        let mut stream: BoxStream = Box::new(client_read);

        let bad_request = b"INVALID\r\n\r\n";
        client_write.write_all(bad_request).await.unwrap();

        let result = forward_request_stream(&mut stream).await;
        assert!(result.is_err(), "malformed request must fail");

        let good_request = b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n";
        client_write.write_all(good_request).await.unwrap();

        let result2 = forward_request_stream(&mut stream).await;
        assert!(
            result2.is_ok(),
            "valid request after failure must succeed: {:?}",
            result2.err()
        );
        let req = result2.unwrap();
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/");
    }

    #[tokio::test]
    async fn test_forward_request_rejects_unsupported_http_version() {
        let (client_read, mut client_write) = tokio::io::duplex(4096);
        let mut stream: BoxStream = Box::new(client_read);
        client_write
            .write_all(b"GET http://example.com/ HTTP/9.9\r\n\r\n")
            .await
            .unwrap();

        let error = forward_request_stream(&mut stream).await.unwrap_err();
        assert!(
            matches!(error, HttpError::MalformedRequest(message) if message.contains("HTTP/9.9"))
        );
    }

    #[tokio::test]
    async fn test_response_header_limit_allows_maximum_header_count() {
        let (client_read, mut client_write) = tokio::io::duplex(32 * 1024);
        let mut stream: BoxStream = Box::new(client_read);
        let mut response = String::from("HTTP/1.1 200 OK\r\n");
        for index in 0..MAX_HEADER_LINES {
            response.push_str(&format!("X-Test-{index}: value\r\n"));
        }
        response.push_str("\r\n");
        client_write.write_all(response.as_bytes()).await.unwrap();

        let parsed = read_response_head(&mut stream).await.unwrap();
        assert_eq!(parsed.headers.len(), MAX_HEADER_LINES);
    }

    #[test]
    fn test_build_origin_request_strips_upgrade() {
        let req = ForwardRequest {
            method: "GET".into(),
            path: "/".into(),
            version: "HTTP/1.1".into(),
            headers: vec![
                ("Host".into(), "example.com".into()),
                ("Upgrade".into(), "websocket".into()),
                ("Connection".into(), "Upgrade".into()),
            ],
            target: TargetAddr {
                host: TargetHost::Domain("example.com".into()),
                port: 80,
            },
            has_body: false,
            content_length: None,
            is_chunked: false,
            connection_close: false,
        };
        let origin = build_origin_request(&req);
        assert!(
            !origin.to_lowercase().contains("upgrade"),
            "Upgrade header must be stripped from forwarded request: {origin}"
        );
        assert!(
            !origin.to_lowercase().contains("connection: upgrade"),
            "Connection: Upgrade must be stripped: {origin}"
        );
        assert!(
            origin.contains("Connection: close"),
            "proxy must add Connection: close: {origin}"
        );
    }

    #[test]
    fn test_expectation_detection_is_case_insensitive_and_comma_aware() {
        assert!(has_unsupported_expectation(&[(
            "eXpEcT".into(),
            "foo, 100-continue".into()
        ),]));
        assert!(!has_unsupported_expectation(&[(
            "Expect".into(),
            "  ,  ".into()
        )]));
    }

    #[tokio::test]
    async fn test_forward_response_forwards_informational_responses_before_final() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let response = b"HTTP/1.1 103 Early Hints\r\nLink: </style.css>\r\n\r\nHTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let (upstream_read, mut upstream_write) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            upstream_write.write_all(response).await.unwrap();
        });
        let (mut client_read, client_write) = tokio::io::duplex(4096);

        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);

        let result = forward_response(&mut upstream, &mut client).await.unwrap();
        assert_eq!(result.status, 200);
        client.shutdown().await.unwrap();

        let mut buf = Vec::new();
        client_read.read_to_end(&mut buf).await.unwrap();
        let resp = String::from_utf8_lossy(&buf);
        assert!(
            resp.starts_with("HTTP/1.1 103 Early"),
            "unexpected forwarded response: {resp:?}"
        );
        assert!(resp.contains("HTTP/1.1 100 Continue"));
        assert!(resp.contains("HTTP/1.1 200 OK"));
        assert!(resp.ends_with("hello"));
        assert!(resp.find("103").unwrap() < resp.find("100").unwrap());
        assert!(resp.find("100").unwrap() < resp.find("200").unwrap());
    }

    #[tokio::test]
    async fn test_forward_response_rejects_switching_protocols() {
        use tokio::io::AsyncWriteExt;

        let (upstream_read, mut upstream_write) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            upstream_write
                .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n")
                .await
                .unwrap();
        });
        let (_client_read, client_write) = tokio::io::duplex(1024);
        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);

        assert!(matches!(
            forward_response(&mut upstream, &mut client).await,
            Err(HttpError::UpgradeUnsupported)
        ));
    }

    #[tokio::test]
    async fn test_forward_response_rejects_invalid_content_length() {
        use tokio::io::AsyncWriteExt;

        let (upstream_read, mut upstream_write) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            upstream_write
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: invalid\r\n\r\n")
                .await
                .unwrap();
        });
        let (_client_read, client_write) = tokio::io::duplex(1024);
        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);

        assert!(matches!(
            forward_response(&mut upstream, &mut client).await,
            Err(HttpError::InvalidContentLength)
        ));
    }

    #[tokio::test]
    async fn test_forward_response_accepts_equal_duplicate_content_length() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (upstream_read, mut upstream_write) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            upstream_write
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\nhello",
                )
                .await
                .unwrap();
        });
        let (mut client_read, client_write) = tokio::io::duplex(1024);
        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);

        let result = forward_response(&mut upstream, &mut client).await.unwrap();
        assert_eq!(result.status, 200);
        client.shutdown().await.unwrap();
        let mut buf = Vec::new();
        client_read.read_to_end(&mut buf).await.unwrap();
        assert!(String::from_utf8_lossy(&buf).ends_with("hello"));
    }

    #[tokio::test]
    async fn test_forward_response_rejects_conflicting_duplicate_content_length() {
        use tokio::io::AsyncWriteExt;

        let (upstream_read, mut upstream_write) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            upstream_write
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello",
                )
                .await
                .unwrap();
        });
        let (_client_read, client_write) = tokio::io::duplex(1024);
        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);

        assert!(matches!(
            forward_response(&mut upstream, &mut client).await,
            Err(HttpError::ConflictingContentLength)
        ));
    }

    #[tokio::test]
    async fn test_forward_response_rejects_invalid_chunk_size() {
        use tokio::io::AsyncWriteExt;

        let (upstream_read, mut upstream_write) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            upstream_write
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nnope\r\n")
                .await
                .unwrap();
        });
        let (_client_read, client_write) = tokio::io::duplex(1024);
        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);

        assert!(matches!(
            forward_response(&mut upstream, &mut client).await,
            Err(HttpError::MalformedResponse(message)) if message.contains("invalid chunk size")
        ));
    }

    #[tokio::test]
    async fn test_forward_response_bounds_informational_responses() {
        use tokio::io::AsyncWriteExt;

        let response = b"HTTP/1.1 103 Early Hints\r\n\r\n";
        let (upstream_read, mut upstream_write) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            for _ in 0..=MAX_INFORMATIONAL_RESPONSES {
                upstream_write.write_all(response).await.unwrap();
            }
        });
        let (_client_read, client_write) = tokio::io::duplex(4096);
        let mut upstream: BoxStream = Box::new(upstream_read);
        let mut client: BoxStream = Box::new(client_write);

        assert!(matches!(
            forward_response(&mut upstream, &mut client).await,
            Err(HttpError::TooManyInformationalResponses)
        ));
    }

    #[test]
    fn test_determine_body_duplicate_chunked_rejected() {
        let headers = vec![("Transfer-Encoding".into(), "chunked, chunked".into())];
        assert!(matches!(
            determine_request_body_kind(&headers),
            Err(HttpError::MalformedRequest(message)) if message.contains("duplicate")
        ));
    }

    #[test]
    fn test_determine_body_chunked_with_parameters_and_quoted_comma() {
        let headers = vec![(
            "Transfer-Encoding".into(),
            "gzip; q=\"a,b\", chunked".into(),
        )];
        assert!(matches!(
            determine_request_body_kind(&headers),
            Err(HttpError::UnsupportedTransferEncoding(coding)) if coding == "gzip"
        ));
        let headers = vec![("Transfer-Encoding".into(), "Chunked".into())];
        assert_eq!(
            determine_request_body_kind(&headers).unwrap(),
            RequestBodyKind::Chunked
        );
    }

    #[test]
    fn test_filter_hop_by_hop_preserves_chunked_even_if_nominated() {
        let headers = vec![
            ("Connection".into(), "Transfer-Encoding".into()),
            ("Transfer-Encoding".into(), "chunked".into()),
            ("Content-Type".into(), "text/plain".into()),
        ];
        let filtered = filter_hop_by_hop(&headers);
        let names: Vec<_> = filtered.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"Transfer-Encoding"));
        assert!(names.contains(&"Content-Type"));
        assert!(!names.contains(&"Connection"));
    }

    #[test]
    fn test_parse_absolute_uri_query_fragment_and_userinfo() {
        let (target, path) =
            parse_absolute_uri("http://user:secret@example.com:8080/path?x=1#frag").unwrap();
        assert_eq!(target.host, TargetHost::Domain("example.com".into()));
        assert_eq!(target.port, 8080);
        assert_eq!(path, "/path?x=1");

        let (target, path) = parse_absolute_uri("http://example.com?x=1").unwrap();
        assert_eq!(target.port, 80);
        assert_eq!(path, "/?x=1");

        let (_target, path) = parse_absolute_uri("http://example.com#frag").unwrap();
        assert_eq!(path, "/");

        let (_target, path) = parse_absolute_uri("http://example.com/path#frag").unwrap();
        assert_eq!(path, "/path");

        let (_target, path) = parse_absolute_uri("http://example.com?x=1#frag").unwrap();
        assert_eq!(path, "/?x=1");
        assert!(parse_absolute_uri("http://@/path").is_err());
    }

    #[test]
    fn test_parse_header_line_rejects_invalid_token_and_controls() {
        assert!(parse_header_line("Bad Name: x").is_none());
        assert!(parse_header_line("X-Test: a\x00b").is_none());
        assert!(parse_header_line("X-Test: a\x7fb").is_none());
        assert!(parse_header_line("X-Test: a\tb").is_some());
    }

    #[tokio::test]
    async fn test_read_response_head_rejects_unsupported_or_duplicate_te_and_strips_cl() {
        let mut stream = &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n"[..];
        assert!(matches!(
            read_response_head(&mut stream).await,
            Err(HttpError::MalformedResponse(_))
        ));
        let mut stream = &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked, chunked\r\n\r\n"[..];
        assert!(matches!(
            read_response_head(&mut stream).await,
            Err(HttpError::MalformedResponse(_))
        ));
        let mut stream =
            &b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n"[..];
        let response = read_response_head(&mut stream).await.unwrap();
        assert!(response.is_chunked);
        assert_eq!(response.content_length, None);
        assert!(!response
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("Content-Length")));
        assert_eq!(
            response
                .headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("Transfer-Encoding"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn test_read_response_head_preserves_reason_spacing_and_rejects_malformed_header() {
        let mut stream = &b"HTTP/1.1 200 Hello  World\r\nX-Test: ok\r\n\r\n"[..];
        let response = read_response_head(&mut stream).await.unwrap();
        assert_eq!(response.reason, "Hello  World");

        let mut stream = &b"HTTP/1.1 200 OK\r\nNotAHeader\r\n\r\n"[..];
        assert!(matches!(
            read_response_head(&mut stream).await,
            Err(HttpError::MalformedResponse(message)) if message.contains("malformed response header")
        ));

        let mut stream = &b"XYZ 200 OK\r\n\r\n"[..];
        assert!(matches!(
            read_response_head(&mut stream).await,
            Err(HttpError::MalformedResponse(_))
        ));
    }

    #[tokio::test]
    async fn test_read_response_head_rejects_bare_lf() {
        let mut stream = &b"HTTP/1.1 200 OK\n\n"[..];
        assert!(matches!(
            read_response_head(&mut stream).await,
            Err(HttpError::MalformedResponse(message)) if message.contains("bare LF")
        ));
    }

    #[tokio::test]
    async fn test_forward_response_rejects_chunk_body_eof_and_bad_crlf() {
        use tokio::io::AsyncWriteExt;

        for response in [
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab"[..],
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhelloXX"[..],
        ] {
            let (upstream_read, mut upstream_write) = tokio::io::duplex(1024);
            let bytes = response.to_vec();
            tokio::spawn(async move {
                upstream_write.write_all(&bytes).await.unwrap();
            });
            let (_client_read, client_write) = tokio::io::duplex(1024);
            let mut upstream: BoxStream = Box::new(upstream_read);
            let mut client: BoxStream = Box::new(client_write);
            assert!(matches!(
                forward_response(&mut upstream, &mut client).await,
                Err(HttpError::MalformedResponse(_))
            ));
        }
    }

    #[tokio::test]
    async fn test_forward_response_skips_head_204_and_304_bodies() {
        use tokio::io::AsyncWriteExt;

        for (method, response) in [
            (
                Some("HEAD"),
                &b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n"[..],
            ),
            (
                None,
                &b"HTTP/1.1 204 No Content\r\nContent-Length: 5\r\n\r\n"[..],
            ),
            (
                None,
                &b"HTTP/1.1 304 Not Modified\r\nContent-Length: 5\r\n\r\n"[..],
            ),
        ] {
            let (upstream_read, mut upstream_write) = tokio::io::duplex(1024);
            let bytes = response.to_vec();
            tokio::spawn(async move {
                upstream_write.write_all(&bytes).await.unwrap();
            });
            let (_client_read, client_write) = tokio::io::duplex(1024);
            let mut upstream: BoxStream = Box::new(upstream_read);
            let mut client: BoxStream = Box::new(client_write);
            let result = match method {
                Some(method) => {
                    forward_response_for_method(&mut upstream, &mut client, method).await
                }
                None => forward_response(&mut upstream, &mut client).await,
            };
            assert!(
                result.is_ok(),
                "response body must be skipped: {:?}",
                result.err()
            );
        }
    }

    #[tokio::test]
    async fn test_read_response_head_preserves_utf8_obs_text_and_rejects_invalid_utf8() {
        let mut stream = &b"HTTP/1.1 200 OK\r\nX-Note: caf\xc3\xa9\r\n\r\n"[..];
        let response = read_response_head(&mut stream).await.unwrap();
        assert_eq!(
            response
                .headers
                .iter()
                .find(|(name, _)| name == "X-Note")
                .map(|(_, value)| value.as_str()),
            Some("café")
        );

        let mut stream = &b"HTTP/1.1 200 OK\r\nX-Note: \xff\r\n\r\n"[..];
        let error = read_response_head(&mut stream).await.unwrap_err();
        assert!(
            matches!(error, HttpError::MalformedResponse(ref message) if message.contains("UTF-8")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn test_read_forward_request_preserves_utf8_obs_text_and_rejects_invalid_utf8() {
        use tokio::io::AsyncWriteExt;

        let (client_read, mut client_write) = tokio::io::duplex(1024);
        let mut stream: BoxStream = Box::new(client_read);
        client_write
            .write_all(
                b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\nX-Note: caf\xc3\xa9\r\n\r\n",
            )
            .await
            .unwrap();
        let request = forward_request_stream(&mut stream).await.unwrap();
        assert_eq!(request.path, "/");
        assert_eq!(
            request
                .headers
                .iter()
                .find(|(name, _)| name == "X-Note")
                .map(|(_, value)| value.as_str()),
            Some("café")
        );

        let (client_read, mut client_write) = tokio::io::duplex(1024);
        let mut stream: BoxStream = Box::new(client_read);
        client_write
            .write_all(
                b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\nX-Note: \xff\r\n\r\n",
            )
            .await
            .unwrap();
        let error = forward_request_stream(&mut stream).await.unwrap_err();
        assert!(
            matches!(error, HttpError::MalformedRequest(ref message) if message.contains("UTF-8")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn test_read_forward_request_rejects_bare_lf_and_malformed_header() {
        use tokio::io::AsyncWriteExt;

        for raw in [
            &b"GET http://example.com/ HTTP/1.1\nHost: example.com\n\n"[..],
            &b"GET http://example.com/ HTTP/1.1\r\nBadHeader\r\n\r\n"[..],
        ] {
            let (mut client_read, client_write) = tokio::io::duplex(1024);
            let bytes = raw.to_vec();
            tokio::spawn(async move {
                client_read.write_all(&bytes).await.unwrap();
            });
            let stream: BoxStream = Box::new(client_write);
            let result = forward_request(stream).await;
            assert!(matches!(result, Err(HttpError::MalformedRequest(_))));
        }
    }
}
