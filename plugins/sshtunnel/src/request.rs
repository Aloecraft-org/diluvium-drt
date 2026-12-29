//! The first request on a connection, with its length said up front.
//!
//! ## surface block
//!
//! - Entry point: [`first`].
//! - Configurable values: [`MAX_HEAD`] and [`MAX_BODY`], what is held in
//!   memory for one request.
//!
//! Pinggy passes a POST with no body on as `Transfer-Encoding: chunked`,
//! whatever the caller sent. drt's listener refuses chunked requests and
//! leaves buffering them to what stands in front of it, which is this. Only
//! the first request on a connection is looked at: drt's listener answers
//! one and closes.

use std::io::{Error, ErrorKind, Result};

use tokio::io::{AsyncRead, AsyncReadExt};

/// The longest head that is looked at. A longer one is passed on as it is.
pub const MAX_HEAD: usize = 64 * 1024;
/// The largest chunked body that is put together.
pub const MAX_BODY: usize = 16 * 1024 * 1024;

/// Reads up to the end of the first request's head and answers what to
/// send on. When the body is chunked, that is the whole request with a
/// `Content-Length` instead. What `from` has left follows it unchanged.
pub async fn first(from: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>> {
    let mut held = Held {
        from,
        bytes: Vec::new(),
        at: 0,
    };
    let mut looked = 0;
    let head_end = loop {
        // Three bytes back, for an end that came in two reads.
        let start = looked;
        if let Some(i) = find(&held.bytes[start..], b"\r\n\r\n") {
            break start + i;
        }
        looked = held.bytes.len().saturating_sub(3);
        if held.bytes.len() > MAX_HEAD || !held.more().await? {
            return Ok(held.bytes);
        }
    };
    let Some(mut request) = without_chunked(&held.bytes[..head_end]) else {
        return Ok(held.bytes);
    };
    held.at = head_end + 4;
    let body = held.chunks().await?;
    request.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    request.extend_from_slice(&body);
    request.extend_from_slice(&held.bytes[held.at..]);
    Ok(request)
}

// depth: the head

/// The head without its `Transfer-Encoding: chunked`, or nothing when it is
/// to be left alone. A head that also has a `Content-Length` is, because
/// two answers to where a body ends is for the listener to refuse.
fn without_chunked(head: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(head.len() + 32);
    let mut chunked = 0;
    for line in std::str::from_utf8(head).ok()?.split("\r\n") {
        let (name, value) = line.split_once(':').unwrap_or((line, ""));
        if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.trim().eq_ignore_ascii_case("chunked") {
                return None;
            }
            chunked += 1;
            continue;
        }
        if name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("expect") {
            return None;
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    (chunked == 1).then_some(out)
}

// depth: the chunks

struct Held<'a, R> {
    from: &'a mut R,
    bytes: Vec<u8>,
    /// How much of `bytes` has been taken.
    at: usize,
}

impl<R: AsyncRead + Unpin> Held<'_, R> {
    /// Reads once. False at the end of the stream.
    async fn more(&mut self) -> Result<bool> {
        Ok(self.from.read_buf(&mut self.bytes).await? > 0)
    }

    async fn need(&mut self) -> Result<()> {
        if self.more().await? {
            Ok(())
        } else {
            Err(ErrorKind::UnexpectedEof.into())
        }
    }

    async fn line(&mut self) -> Result<String> {
        loop {
            if let Some(i) = find(&self.bytes[self.at..], b"\r\n") {
                let line = &self.bytes[self.at..self.at + i];
                let line = String::from_utf8(line.to_vec()).map_err(|_| bad("a chunk's size"))?;
                self.at += i + 2;
                return Ok(line);
            }
            if self.bytes.len() - self.at > MAX_HEAD {
                return Err(bad("a chunk's size"));
            }
            self.need().await?;
        }
    }

    async fn chunks(&mut self) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let line = self.line().await?;
            let size = line.split(';').next().unwrap_or("").trim();
            if size.is_empty() || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad("a chunk's size"));
            }
            let size = usize::from_str_radix(size, 16).map_err(|_| bad("a chunk's size"))?;
            if size > MAX_BODY - body.len() {
                return Err(bad("a body this large"));
            }
            if size == 0 {
                break;
            }
            while self.bytes.len() - self.at < size + 2 {
                self.need().await?;
            }
            let end = self.at + size;
            if &self.bytes[end..end + 2] != b"\r\n" {
                return Err(bad("a chunk's end"));
            }
            body.extend_from_slice(&self.bytes[self.at..end]);
            self.bytes.drain(..end + 2);
            self.at = 0;
        }
        // Trailers, which nothing here reads.
        while !self.line().await?.is_empty() {}
        Ok(body)
    }
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|w| w == what)
}

fn bad(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("not understood: {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is sent on, and what is left, with the bytes arriving `step` at
    /// a time.
    fn passed_on(sent: &[u8], step: usize) -> Result<Vec<u8>> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let (mut a, mut b) = tokio::io::duplex(step);
                let sent = sent.to_vec();
                tokio::spawn(async move {
                    let _ = tokio::io::AsyncWriteExt::write_all(&mut a, &sent).await;
                });
                let mut got = first(&mut b).await?;
                b.read_to_end(&mut got).await?;
                Ok(got)
            })
    }

    fn becomes(sent: &str, want: &str) {
        for step in [1, 7, 4096] {
            let got = passed_on(sent.as_bytes(), step).unwrap();
            assert_eq!(String::from_utf8(got).unwrap(), want, "{step} at a time");
        }
    }

    #[test]
    fn a_chunked_request_gets_a_length() {
        // As Pinggy sends a POST with no body.
        becomes(
            "POST /x HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\nAccept: */*\r\n\r\n0\r\n\r\n",
            "POST /x HTTP/1.1\r\nHost: a\r\nAccept: */*\r\nContent-Length: 0\r\n\r\n",
        );
        becomes(
            "POST /x HTTP/1.1\r\ntransfer-encoding: Chunked\r\n\r\n\
             3\r\nabc\r\nA;note=1\r\n0123456789\r\n0\r\nTrailer: 1\r\n\r\n",
            "POST /x HTTP/1.1\r\nContent-Length: 13\r\n\r\nabc0123456789",
        );
    }

    #[test]
    fn any_other_is_left_alone() {
        for same in [
            "GET /x HTTP/1.1\r\nHost: a\r\n\r\n",
            "POST /x HTTP/1.1\r\nContent-Length: 2\r\n\r\nhi",
            "POST /x HTTP/1.1\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "POST /x HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
            "not a request",
            "",
        ] {
            becomes(same, same);
        }
    }

    #[test]
    fn broken_chunks_end_the_connection() {
        let head = "POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        for broken in [
            "-1\r\n\r\n",
            "+3\r\nabc\r\n0\r\n\r\n",
            "3\r\nabcd\r\n0\r\n\r\n",
            "3\r\nab",
            "FFFFFFFF\r\n",
            "FFFFFFFFFFFFFFFFFF\r\n",
        ] {
            assert!(
                passed_on(format!("{head}{broken}").as_bytes(), 4096).is_err(),
                "{broken:?}"
            );
        }
    }
}
