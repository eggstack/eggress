//! Shared HTTP/1.1 request-head reading for the CONNECT and forward handlers.
//!
//! Both request paths parse a request head the same way, so the loop lives
//! here instead of in each handler.

use tokio::io::AsyncReadExt;

use crate::error::HttpError;
use eggress_core::BoxStream;

/// Maximum size for the HTTP request head (request line + headers).
pub(crate) const MAX_HEAD_SIZE: usize = 32 * 1024;

/// Maximum number of header lines.
pub(crate) const MAX_HEADER_LINES: usize = 128;

/// Header-line bound applied while reading a request head.
///
/// The two request paths trip the same limit one header line apart, so the
/// bound is part of the shared contract instead of being duplicated at each
/// call site: [`HeaderLineBound::Reached`] fails on the limit-th header line
/// (CONNECT), [`HeaderLineBound::Exceeded`] fails only on the line after it
/// (forwarding).
#[derive(Debug, Clone, Copy)]
pub(crate) enum HeaderLineBound {
    /// Fail once the header count reaches the limit.
    Reached(usize),
    /// Fail once the header count exceeds the limit.
    Exceeded(usize),
}

impl HeaderLineBound {
    fn is_exceeded(self, header_count: usize) -> bool {
        match self {
            Self::Reached(limit) => header_count >= limit,
            Self::Exceeded(limit) => header_count > limit,
        }
    }
}

/// Read one HTTP/1.1 request head (request line + headers) byte by byte.
///
/// Returns the head bytes, including the terminating `\r\n\r\n`.
///
/// The single-byte `read` calls are deliberate: callers install a `BufReader`
/// around the connection (`handle_connect`, `forward_request`), so these reads
/// are served from that buffer while stopping exactly at `\r\n\r\n` preserves
/// pipelined post-head bytes. A `BufReader` cannot be shared with the
/// connection afterwards, so buffering has to stay inside the handler; a
/// chunked rewrite must use fill_buf/consume to avoid over-reading into the
/// tunneled body.
pub(crate) async fn read_request_head(
    stream: &mut BoxStream,
    header_line_bound: HeaderLineBound,
) -> Result<Vec<u8>, HttpError> {
    let mut head_buf = Vec::with_capacity(1024);
    let mut temp = [0u8; 1];
    let mut header_count = 0;
    let mut saw_request_line = false;

    loop {
        if head_buf.len() >= MAX_HEAD_SIZE {
            return Err(HttpError::HeaderTooLarge);
        }

        let n = stream.read(&mut temp).await?;
        if n == 0 {
            return Err(HttpError::MalformedRequest(
                "unexpected EOF reading request".into(),
            ));
        }

        let b = temp[0];
        if b == b'\n' && head_buf.last().copied() != Some(b'\r') {
            return Err(HttpError::MalformedRequest(
                "bare LF in request head".into(),
            ));
        }
        if head_buf.last().copied() == Some(b'\r') && b != b'\n' {
            return Err(HttpError::MalformedRequest(
                "bare CR in request head".into(),
            ));
        }
        head_buf.push(b);

        if head_buf.len() >= 4 {
            let len = head_buf.len();
            if &head_buf[len - 4..] == b"\r\n\r\n" {
                break;
            }
            // The first CRLF terminates the request line, not a header.
            if head_buf.len() >= 2 && &head_buf[len - 2..] == b"\r\n" {
                if saw_request_line {
                    header_count += 1;
                } else {
                    saw_request_line = true;
                }
                if header_line_bound.is_exceeded(header_count) {
                    return Err(HttpError::TooManyHeaders);
                }
            }
        }
    }

    Ok(head_buf)
}
