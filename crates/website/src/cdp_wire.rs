//! Native CDP wire layer (wave 16): the byte-level protocol pieces
//! the one-browser driver stands on, with no external crates.
//!
//! - Entropy from the OS (`/dev/urandom`, Windows
//!   `BCryptGenRandom`) for the WebSocket handshake key, frame
//!   masks, and agent frame codes. RFC 6455 requires the client
//!   mask to be unpredictable; the previous fixed mask and fixed
//!   handshake key were neither. A time/pid/counter xorshift is
//!   only a last-resort fallback if the OS source is unavailable.
//! - SHA-1 + `Sec-WebSocket-Accept` verification, so a random
//!   local service answering `101` is never mistaken for the CDP
//!   endpoint of Ali's one browser.
//! - A strict RFC 6455 frame decoder: RSV bits, unknown opcodes,
//!   masked server frames, non-minimal length encodings,
//!   fragmented/oversized control frames, and broken
//!   fragmentation sequences all fail closed instead of being
//!   assembled into a "reply" the turn logic would trust.
//! - One strict HTTP/1.1 response parser shared by every CDP
//!   HTTP call (`/json/list`, `/json/version`, `/json/new`):
//!   byte-accurate chunked decoding (the old `&str` dechunker
//!   could panic on a chunk boundary inside a UTF-8 sequence and
//!   silently truncated on chunk extensions), duplicate
//!   conflicting `Content-Length` and `Transfer-Encoding` +
//!   `Content-Length` smuggling shapes refused, bounded head and
//!   body, strict UTF-8 payloads.
//!
//! Nothing here launches a browser, reads cookies, or touches a
//! page: it only frames bytes to/from the already-running
//! browser's loopback endpoint.

use std::io::Read;
use std::time::{Duration, Instant};

/// Largest CDP frame/message accepted (screenshots included).
pub const MAX_CDP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Largest CDP HTTP response (head + body) accepted.
pub const MAX_CDP_HTTP_BYTES: usize = 4 * 1024 * 1024;
const MAX_HTTP_HEAD_BYTES: usize = 64 * 1024;

// ---------------------------------------------------------------------
// Entropy
// ---------------------------------------------------------------------

/// `n` unpredictable bytes from the OS where available.
pub fn entropy_bytes(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    if n == 0 {
        return out;
    }
    #[cfg(unix)]
    {
        use std::io::Read as _;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            if f.read_exact(&mut out).is_ok() {
                return out;
            }
        }
    }
    #[cfg(windows)]
    {
        // BCRYPT_USE_SYSTEM_PREFERRED_RNG = 0x00000002; a null
        // algorithm handle with that flag is the documented
        // system-preferred RNG path.
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                algorithm: *mut std::ffi::c_void,
                buffer: *mut u8,
                length: u32,
                flags: u32,
            ) -> i32;
        }
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                out.as_mut_ptr(),
                out.len() as u32,
                0x0000_0002,
            )
        };
        if status >= 0 {
            return out;
        }
    }
    // Last-resort fallback (OS source unavailable): xorshift64*
    // seeded from time, pid and a process counter. Weaker than
    // the OS source; used only so the wire still functions.
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos
        ^ (u64::from(std::process::id()) << 32)
        ^ COUNTER.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed)
        ^ 0xa076_1d64_78bd_642f;
    if state == 0 {
        state = 0x2545_f491_4f6c_dd1d;
    }
    for byte in out.iter_mut() {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        *byte = (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 56) as u8;
    }
    out
}

/// Lowercase hex of `n` entropy bytes (frame codes, nonces).
pub fn entropy_hex(n: usize) -> String {
    entropy_bytes(n).iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------
// Base64 (canonical, strict decode)
// ---------------------------------------------------------------------

pub fn base64_encode(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        out.push(T[(b[0] >> 2) as usize] as char);
        out.push(T[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { T[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(b[2] & 63) as usize] as char } else { '=' });
    }
    out
}

/// Strict canonical base64 decode (screenshot payloads): exact
/// alphabet, length a multiple of 4, padding only as the final
/// one or two characters, no whitespace. Anything else is a
/// broken/hostile endpoint, not data to guess at.
pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err("base64 length is not a multiple of 4".into());
    }
    if bytes.len() / 4 * 3 > MAX_CDP_MESSAGE_BYTES {
        return Err("base64 payload exceeds the size bound".into());
    }
    fn val(c: u8) -> Result<u32, String> {
        match c {
            b'A'..=b'Z' => Ok(u32::from(c - b'A')),
            b'a'..=b'z' => Ok(u32::from(c - b'a' + 26)),
            b'0'..=b'9' => Ok(u32::from(c - b'0' + 52)),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 byte".into()),
        }
    }
    let pad = bytes.iter().rev().take_while(|&&c| c == b'=').count();
    if pad > 2 || bytes[..bytes.len().saturating_sub(pad)].contains(&b'=') {
        return Err("base64 padding is not canonical".into());
    }
    // Canonical form also zeroes the pad bits of the last data
    // character ("TR==" is not an encoding of "M").
    if pad > 0 {
        let last = val(bytes[bytes.len() - pad - 1])?;
        let mask = if pad == 1 { 0b11 } else { 0b1111 };
        if last & mask != 0 {
            return Err("base64 padding is not canonical".into());
        }
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let mut acc: u32 = 0;
        for &c in chunk {
            acc <<= 6;
            if c != b'=' {
                acc |= val(c)?;
            }
        }
        out.push((acc >> 16) as u8);
        out.push((acc >> 8) as u8);
        out.push(acc as u8);
    }
    out.truncate(out.len().saturating_sub(pad));
    Ok(out)
}

// ---------------------------------------------------------------------
// SHA-1 (handshake accept only; not a security MAC)
// ---------------------------------------------------------------------

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// RFC 6455 `Sec-WebSocket-Accept` value for a handshake key.
pub fn websocket_accept(key: &str) -> String {
    base64_encode(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()))
}

/// Verify a WebSocket upgrade response head: exact `101` status,
/// `Upgrade: websocket` and `Connection: Upgrade` tokens, and a
/// `Sec-WebSocket-Accept` matching our random key. A local
/// service that merely returns something containing "101" (the
/// old substring check even matched status `1010`) is refused.
pub fn validate_handshake(head: &str, key: &str) -> Result<(), String> {
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let status = parts.next().unwrap_or("");
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") || status != "101" {
        return Err(format!("cdp handshake failed: {status_line}"));
    }
    let mut upgrade_ok = false;
    let mut connection_ok = false;
    let mut accept_ok = false;
    let mut seen: Vec<String> = Vec::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            if line.is_empty() {
                continue;
            }
            return Err("cdp handshake header is malformed".into());
        };
        // A header name carries no surrounding whitespace, and a
        // duplicated handshake header is ambiguous framing: a
        // wrong-then-right accept must not pass last-wins.
        if name.is_empty()
            || name.trim() != name
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("cdp handshake header is malformed".into());
        }
        let name = name.to_ascii_lowercase();
        if matches!(name.as_str(), "upgrade" | "connection" | "sec-websocket-accept") {
            if seen.contains(&name) {
                return Err("cdp handshake header is duplicated".into());
            }
            seen.push(name.clone());
        }
        let value = value.trim();
        match name.as_str() {
            "upgrade" => {
                upgrade_ok = value
                    .split(',')
                    .any(|t| t.trim().eq_ignore_ascii_case("websocket"));
            }
            "connection" => {
                connection_ok = value
                    .split(',')
                    .any(|t| t.trim().eq_ignore_ascii_case("upgrade"));
            }
            "sec-websocket-accept" => {
                accept_ok = value == websocket_accept(key);
            }
            _ => {}
        }
    }
    if !upgrade_ok || !connection_ok {
        return Err("cdp handshake is missing upgrade tokens".into());
    }
    if !accept_ok {
        return Err(
            "cdp handshake accept key mismatch; endpoint is not the browser websocket".into(),
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------
// RFC 6455 frames
// ---------------------------------------------------------------------

/// One masked client frame (text/pong/close). The mask must come
/// from [`entropy_bytes`]; callers pass a fresh mask per frame.
pub fn encode_client_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0f));
    if payload.len() < 126 {
        frame.push(0x80 | payload.len() as u8);
    } else if payload.len() <= 65535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    frame
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsEvent {
    /// One complete (reassembled) text message.
    Text(String),
    /// Ping payload; the caller answers with a pong echoing it.
    Ping(Vec<u8>),
    Pong,
    Close,
}

/// Stateful strict server-frame decoder (fragmentation aware).
#[derive(Debug, Default)]
pub struct WsFrameDecoder {
    fragment: Option<Vec<u8>>,
}

impl WsFrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read frames until one event is complete. Control frames
    /// may legally interleave inside a fragmented message and
    /// are returned as their own events; the fragment survives.
    pub fn next_event<R: Read>(&mut self, reader: &mut R) -> Result<WsEvent, String> {
        loop {
            let mut hdr = [0u8; 2];
            reader
                .read_exact(&mut hdr)
                .map_err(|e| format!("cdp recv: {e}"))?;
            if hdr[0] & 0x70 != 0 {
                return Err("cdp frame has RSV bits set".into());
            }
            let fin = hdr[0] & 0x80 != 0;
            let opcode = hdr[0] & 0x0f;
            if !matches!(opcode, 0 | 1 | 2 | 8 | 9 | 10) {
                return Err(format!("cdp frame opcode {opcode} is not valid"));
            }
            if hdr[1] & 0x80 != 0 {
                // RFC 6455: a server MUST NOT mask its frames.
                return Err("cdp server frame is masked".into());
            }
            let mut len = u64::from(hdr[1] & 0x7f);
            if len == 126 {
                let mut b = [0u8; 2];
                reader.read_exact(&mut b).map_err(|e| format!("cdp recv: {e}"))?;
                len = u64::from(u16::from_be_bytes(b));
                if len < 126 {
                    return Err("cdp frame length is not minimally encoded".into());
                }
            } else if len == 127 {
                let mut b = [0u8; 8];
                reader.read_exact(&mut b).map_err(|e| format!("cdp recv: {e}"))?;
                len = u64::from_be_bytes(b);
                if len <= 65535 || len >> 63 != 0 {
                    return Err("cdp frame length is not minimally encoded".into());
                }
            }
            let is_control = opcode >= 8;
            if is_control && (!fin || len > 125) {
                return Err("cdp control frame is fragmented or oversized".into());
            }
            if len > MAX_CDP_MESSAGE_BYTES as u64
                || self.fragment.as_ref().map_or(0, Vec::len) as u64 + len
                    > MAX_CDP_MESSAGE_BYTES as u64
            {
                return Err("cdp frame exceeds the size bound".into());
            }
            let mut payload = vec![0u8; len as usize];
            reader
                .read_exact(&mut payload)
                .map_err(|e| format!("cdp recv: {e}"))?;
            match opcode {
                9 => return Ok(WsEvent::Ping(payload)),
                10 => return Ok(WsEvent::Pong),
                8 => {
                    if payload.len() == 1 {
                        return Err("cdp close frame payload is malformed".into());
                    }
                    return Ok(WsEvent::Close);
                }
                2 => {
                    // CDP speaks text; a binary message is a
                    // different protocol, never a reply.
                    return Err("cdp binary frame is not a CDP message".into());
                }
                1 => {
                    if self.fragment.is_some() {
                        return Err(
                            "cdp data frame inside a fragmented message".into()
                        );
                    }
                    if fin {
                        return String::from_utf8(payload)
                            .map(WsEvent::Text)
                            .map_err(|_| "cdp message is not UTF-8".to_string());
                    }
                    self.fragment = Some(payload);
                }
                _ => {
                    // Continuation.
                    let Some(mut message) = self.fragment.take() else {
                        return Err(
                            "cdp continuation frame without a fragmented message".into()
                        );
                    };
                    message.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(message)
                            .map(WsEvent::Text)
                            .map_err(|_| "cdp message is not UTF-8".to_string());
                    }
                    self.fragment = Some(message);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------
// HTTP/1.1 response framing (CDP HTTP endpoint)
// ---------------------------------------------------------------------

enum HttpParse {
    Complete(u16, String),
    Incomplete,
}

fn parse_http_response_inner(raw: &[u8]) -> Result<HttpParse, String> {
    if raw.len() > MAX_CDP_HTTP_BYTES {
        return Err("debugging endpoint response too large".into());
    }
    let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        if raw.len() > MAX_HTTP_HEAD_BYTES {
            return Err("debugging endpoint response head too large".into());
        }
        return Ok(HttpParse::Incomplete);
    };
    if head_end > MAX_HTTP_HEAD_BYTES {
        return Err("debugging endpoint response head too large".into());
    }
    let head = std::str::from_utf8(&raw[..head_end])
        .map_err(|_| "debugging endpoint response head is not UTF-8".to_string())?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let status: u16 = parts
        .next()
        .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("debugging endpoint status line is malformed: {status_line:?}"))?;
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(format!(
            "debugging endpoint status line is malformed: {status_line:?}"
        ));
    }
    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err("debugging endpoint response header is malformed".into());
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.chars().any(|c| c.is_control())
        {
            return Err("debugging endpoint response header is malformed".into());
        }
        match name.as_str() {
            "content-length" => {
                // HTTP Content-Length is 1*DIGIT: "+2" and "02"
                // are smuggling-shaped, not lengths CDP sends.
                if value.is_empty()
                    || !value.bytes().all(|b| b.is_ascii_digit())
                    || (value.len() > 1 && value.starts_with('0'))
                {
                    return Err(
                        "debugging endpoint Content-Length is malformed".into(),
                    );
                }
                let len: usize = value
                    .parse()
                    .map_err(|_| "debugging endpoint Content-Length is malformed".to_string())?;
                if content_length.is_some_and(|existing| existing != len) {
                    return Err(
                        "debugging endpoint sent conflicting Content-Length headers".into(),
                    );
                }
                content_length = Some(len);
            }
            "transfer-encoding" => {
                if !value.eq_ignore_ascii_case("chunked") {
                    return Err(
                        "debugging endpoint Transfer-Encoding is not plain chunked".into(),
                    );
                }
                chunked = true;
            }
            _ => {}
        }
    }
    let body = &raw[head_end + 4..];
    if chunked && content_length.is_some() {
        // Ambiguous framing is a smuggling shape; CDP never sends both.
        return Err(
            "debugging endpoint sent both Transfer-Encoding and Content-Length".into(),
        );
    }
    if chunked {
        // dechunk_bytes already judged UTF-8 strictly.
        return Ok(match dechunk_bytes(body)? {
            Some(bytes) => HttpParse::Complete(
                status,
                String::from_utf8(bytes)
                    .map_err(|_| "debugging endpoint body is not UTF-8".to_string())?,
            ),
            None => HttpParse::Incomplete,
        });
    }
    if let Some(len) = content_length {
        if body.len() < len {
            return Ok(HttpParse::Incomplete);
        }
        if body.len() > len {
            return Err("debugging endpoint sent bytes beyond Content-Length".into());
        }
        let text = std::str::from_utf8(body)
            .map_err(|_| "debugging endpoint body is not UTF-8".to_string())?;
        return Ok(HttpParse::Complete(status, text.to_string()));
    }
    // Close-delimited body: completeness is only known at EOF,
    // which the reader signals by calling parse_http_response.
    Ok(HttpParse::Incomplete)
}

/// Byte-accurate chunked decoding. `Ok(None)` = more bytes
/// needed; malformed framing is an error, never a silent
/// truncation. Chunk extensions and trailers are handled.
fn dechunk_bytes(body: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut out: Vec<u8> = Vec::new();
    let mut rest = body;
    loop {
        let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else {
            if rest.len() > 8192 {
                return Err("debugging endpoint chunk header too large".into());
            }
            return Ok(None);
        };
        let size_line = std::str::from_utf8(&rest[..nl])
            .map_err(|_| "debugging endpoint chunk header is not UTF-8".to_string())?;
        let size_text = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| "debugging endpoint chunk size is malformed".to_string())?;
        rest = &rest[nl + 2..];
        if size == 0 {
            // Trailers until an empty line.
            loop {
                let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else {
                    return Ok(None);
                };
                if nl == 0 {
                    if rest.len() > 2 {
                        return Err(
                            "debugging endpoint sent bytes beyond the chunked body".into(),
                        );
                    }
                    // Strict UTF-8 is judged by the caller via a
                    // sentinel: invalid UTF-8 yields an error here.
                    if std::str::from_utf8(&out).is_err() {
                        return Err("debugging endpoint body is not UTF-8".into());
                    }
                    return Ok(Some(out));
                }
                if nl > 8192 {
                    return Err("debugging endpoint trailer too large".into());
                }
                rest = &rest[nl + 2..];
            }
        }
        if out.len() + size > MAX_CDP_HTTP_BYTES {
            return Err("debugging endpoint response too large".into());
        }
        if rest.len() < size + 2 {
            return Ok(None);
        }
        if &rest[size..size + 2] != b"\r\n" {
            return Err("debugging endpoint chunk is missing its CRLF".into());
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

/// Parse a complete HTTP response (exact framing). Used by
/// fixture tests; the live reader is [`read_http_response`].
pub fn parse_http_response(raw: &[u8]) -> Result<(u16, String), String> {
    match parse_http_response_inner(raw)? {
        HttpParse::Complete(status, body) => Ok((status, body)),
        HttpParse::Incomplete => {
            // Close-delimited: head + whatever body arrived by EOF.
            let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                return Err("debugging endpoint response is incomplete".into());
            };
            let head = std::str::from_utf8(&raw[..head_end])
                .map_err(|_| "debugging endpoint response head is not UTF-8".to_string())?;
            if head.to_ascii_lowercase().contains("content-length:")
                || head.to_ascii_lowercase().contains("transfer-encoding:")
            {
                return Err("debugging endpoint response is incomplete".into());
            }
            let status: u16 = head
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .ok_or("debugging endpoint status line is malformed")?;
            let body = std::str::from_utf8(&raw[head_end + 4..])
                .map_err(|_| "debugging endpoint body is not UTF-8".to_string())?;
            Ok((status, body.to_string()))
        }
    }
}

/// Read one HTTP response from a stream that may stay open after
/// the body (Chromium's DevTools endpoint does): completion is
/// judged by framing, with an overall deadline so a drip-feeding
/// endpoint cannot wedge the caller. `set_read_timeout` is the
/// caller's per-read bound; this adds the total bound.
///
/// Only a clean EOF (`Ok(0)`) completes a close-delimited body.
/// A read error mid-body (reset, per-read timeout, …) is
/// propagated: the bytes so far are a truncated body, never a
/// complete one, however well-formed the partial body looks.
pub fn read_http_response<R: Read>(reader: &mut R) -> Result<(u16, String), String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut raw: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        match parse_http_response_inner(&raw)? {
            HttpParse::Complete(status, body) => return Ok((status, body)),
            HttpParse::Incomplete => {}
        }
        if Instant::now() >= deadline {
            return Err("debugging endpoint response timed out".into());
        }
        match reader.read(&mut tmp) {
            Ok(0) => return parse_http_response(&raw),
            Ok(n) => {
                raw.extend_from_slice(&tmp[..n]);
                if raw.len() > MAX_CDP_HTTP_BYTES {
                    return Err("debugging endpoint response too large".into());
                }
            }
            // Interrupted is not a failure; retry within the
            // overall deadline checked above.
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                return Err(format!(
                    "debugging endpoint read failed after {} bytes: {e}",
                    raw.len()
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn sha1_and_accept_vectors() {
        // FIPS 180-1 examples + RFC 6455 section 1.3 example.
        assert_eq!(
            entropy_hex(0),
            ""
        );
        let hex = |d: &[u8]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn handshake_requires_exact_101_tokens_and_accept() {
        let key = base64_encode(&entropy_bytes(16));
        let good = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n",
            websocket_accept(&key)
        );
        assert!(validate_handshake(&good, &key).is_ok());
        // Status 1010, missing accept, wrong accept, 200: refused.
        for bad in [
            good.replace("101 Switching", "1010 Switching"),
            good.replace(&websocket_accept(&key), "AAAAAAAAAAAAAAAAAAAAAAAAAAA="),
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n".into(),
            good.replace("101 Switching Protocols", "200 OK"),
            good.replace("Upgrade: websocket", "Upgrade: h2c"),
        ] {
            assert!(validate_handshake(&bad, &key).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn entropy_and_base64_strictness() {
        let a = entropy_bytes(32);
        let b = entropy_bytes(32);
        assert_eq!(a.len(), 32);
        assert_ne!(a, b, "two entropy draws must differ");
        assert_eq!(base64_decode(&base64_encode(&a)).unwrap(), a);
        assert_eq!(base64_decode("TWFu").unwrap(), b"Man");
        assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
        assert_eq!(base64_decode("TQ==").unwrap(), b"M");
        for bad in ["TWF", "TW=u", "T===", "TW Fu", "TWFu\n", "####"] {
            assert!(base64_decode(bad).is_err(), "{bad:?}");
        }
    }

    fn server_frame(opcode: u8, fin: bool, payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![(if fin { 0x80 } else { 0 }) | opcode];
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else if payload.len() <= 65535 {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn frame_decoder_reassembles_and_interleaves_ping() {
        let mut wire = server_frame(1, false, b"hel");
        wire.extend(server_frame(9, true, b"hb"));
        wire.extend(server_frame(0, true, b"lo"));
        let mut decoder = WsFrameDecoder::new();
        let mut cursor = Cursor::new(wire);
        assert_eq!(decoder.next_event(&mut cursor).unwrap(), WsEvent::Ping(b"hb".to_vec()));
        assert_eq!(
            decoder.next_event(&mut cursor).unwrap(),
            WsEvent::Text("hello".into())
        );
        // Client frame encoding is masked and round-trips the mask.
        let frame = encode_client_frame(1, b"hi", [1, 2, 3, 4]);
        assert_eq!(frame[0], 0x81);
        assert_eq!(frame[1], 0x80 | 2);
        assert_eq!(frame[6] ^ 1, b'h');
        assert_eq!(frame[7] ^ 2, b'i');
    }

    #[test]
    fn frame_decoder_fails_closed_on_protocol_violations() {
        let cases: Vec<Vec<u8>> = vec![
            vec![0xc1, 0x00],                    // RSV1 set
            vec![0x83, 0x00],                    // unknown opcode
            vec![0x81, 0x80, 1, 2, 3, 4],        // masked server frame
            vec![0x81, 126, 0, 5, b'a', b'b', b'c', b'd', b'e'], // non-minimal len
            vec![0x09, 0x00],                    // fragmented ping
            server_frame(9, true, &[0u8; 126]),  // oversized ping
            server_frame(0, true, b"orphan"),    // continuation, no fragment
            server_frame(2, true, b"\x00\x01"),  // binary is not CDP
            server_frame(1, true, &[0xff, 0xfe]), // non-UTF8 text
            server_frame(8, true, &[0x03]),      // malformed close payload
        ];
        for wire in cases {
            let mut decoder = WsFrameDecoder::new();
            let mut cursor = Cursor::new(wire);
            assert!(decoder.next_event(&mut cursor).is_err());
        }
        // Data frame inside a fragmented message.
        let mut wire = server_frame(1, false, b"a");
        wire.extend(server_frame(1, true, b"b"));
        let mut decoder = WsFrameDecoder::new();
        let mut cursor = Cursor::new(wire);
        assert!(decoder.next_event(&mut cursor).is_err());
    }

    #[test]
    fn http_framing_strict_and_byte_accurate() {
        // Content-Length, exact.
        let (status, body) =
            parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]").unwrap();
        assert_eq!((status, body.as_str()), (200, "[]"));
        // Chunked with extension, trailer, and a chunk boundary
        // inside a multi-byte UTF-8 sequence (the old &str
        // dechunker panicked here).
        let text = "caf\u{e9}"; // 5 bytes
        let bytes = text.as_bytes();
        let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        raw.extend(format!("{:x};ext=1\r\n", 4).bytes());
        raw.extend_from_slice(&bytes[..4]);
        raw.extend(b"\r\n1\r\n");
        raw.extend_from_slice(&bytes[4..]);
        raw.extend(b"\r\n0\r\nX-Trailer: 1\r\n\r\n");
        let (_, body) = parse_http_response(&raw).unwrap();
        assert_eq!(body, text);
        // Smuggling / malformed shapes refuse.
        for bad in [
            &b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n[]x"[..],
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]extra",
            b"HTTP/1.1 2000 OK\r\nContent-Length: 2\r\n\r\n[]",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n[]",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n[]\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n[]",
        ] {
            assert!(parse_http_response(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
        // Reader completes on framing without EOF.
        let mut cursor = Cursor::new(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]".to_vec(),
        );
        assert_eq!(read_http_response(&mut cursor).unwrap().1, "[]");
    }

    #[test]
    fn http_reader_propagates_mid_body_read_errors() {
        // A reader that yields its bytes, then fails instead of
        // reaching EOF (reset / per-read timeout mid-body).
        struct FailAfter {
            bytes: Cursor<Vec<u8>>,
            kind: std::io::ErrorKind,
            failures_left: usize,
        }
        impl Read for FailAfter {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.bytes.read(buf)?;
                if n == 0 && self.failures_left > 0 {
                    self.failures_left -= 1;
                    return Err(std::io::Error::from(self.kind));
                }
                Ok(n)
            }
        }
        let failing = |raw: &[u8], kind: std::io::ErrorKind, failures_left: usize| FailAfter {
            bytes: Cursor::new(raw.to_vec()),
            kind,
            failures_left,
        };
        // Close-delimited body cut by an error: the partial body
        // parses cleanly, but it is truncated, not complete.
        for kind in [
            std::io::ErrorKind::ConnectionReset,
            std::io::ErrorKind::TimedOut,
            std::io::ErrorKind::WouldBlock,
        ] {
            let mut reader = failing(b"HTTP/1.1 200 OK\r\n\r\n[]", kind, 1);
            let err = read_http_response(&mut reader).unwrap_err();
            assert!(err.contains("read failed"), "{kind:?}: {err}");
        }
        // Framed body cut short by an error also propagates
        // (instead of an "incomplete" parse of the partial bytes).
        let mut reader = failing(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n[]",
            std::io::ErrorKind::ConnectionReset,
            1,
        );
        assert!(read_http_response(&mut reader)
            .unwrap_err()
            .contains("read failed"));
        // Clean EOF still completes a close-delimited body, and a
        // framed body completes without ever reading past it.
        let mut cursor = Cursor::new(b"HTTP/1.1 200 OK\r\n\r\n[]".to_vec());
        assert_eq!(read_http_response(&mut cursor).unwrap(), (200, "[]".into()));
        let mut reader = failing(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]",
            std::io::ErrorKind::ConnectionReset,
            1,
        );
        assert_eq!(read_http_response(&mut reader).unwrap().1, "[]");
        // Interrupted is retried, then clean EOF completes.
        let mut reader = failing(
            b"HTTP/1.1 200 OK\r\n\r\n[]",
            std::io::ErrorKind::Interrupted,
            2,
        );
        assert_eq!(read_http_response(&mut reader).unwrap().1, "[]");
    }
}
