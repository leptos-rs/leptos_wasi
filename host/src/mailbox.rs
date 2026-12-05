//! The adapter's `lean:mailbox` export: a request goes in and a ready
//! response comes out through guest memory, with no host calls.
//!
//! Layout v1 (little-endian `u32`s): `version`, `state`, `method`,
//! `target_len`, `target_capacity`, `status`, `headers_ptr`, `headers_len`,
//! `body_ptr`, `body_len`, then `target_capacity` bytes of target.
//!
//! Layout v2 appends `req_flags`, `req_headers_len`,
//! `req_headers_capacity`, `req_body_len`, `req_body_capacity` at offsets
//! 40..60, followed by `target`, `req_headers`, and `req_body` buffers.

use crate::imports::{Host, addr};
use wasmtime::{Instance, Memory, Result, Store};

const VERSION_V1: u32 = 1;
const VERSION_V2: u32 = 2;
const STATE: u32 = 4;
const METHOD: u32 = 8;
const TARGET_LEN: u32 = 12;
const TARGET_CAPACITY: u32 = 16;
const STATUS: u32 = 20;
const HEADERS: u32 = 24;
const BODY: u32 = 32;
const TARGET_V1: u32 = 40;
const REQ_FLAGS: u32 = 40;
const REQ_HEADERS_LEN: u32 = 44;
const REQ_HEADERS_CAPACITY: u32 = 48;
const REQ_BODY_LEN: u32 = 52;
const REQ_BODY_CAPACITY: u32 = 56;
const TARGET_V2: u32 = 60;
const REQUEST: u32 = 1;
const REPLY: u32 = 2;
const FLAG_HEADERS: u32 = 1;
const FLAG_BODY: u32 = 2;

/// Which parts of a request fit into the mailbox.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) direct: bool,
    pub(crate) headers: bool,
    pub(crate) body: bool,
}

/// Where a guest's mailbox lives, if it has one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mailbox {
    at: u32,
    version: u32,
    target_offset: u32,
    target_capacity: u32,
    req_headers_offset: u32,
    req_headers_capacity: u32,
    req_body_offset: u32,
    req_body_capacity: u32,
}

impl Mailbox {
    /// Looks up the export and checks its layout version.
    pub(crate) async fn find(
        instance: &Instance,
        store: &mut Store<Host>,
        memory: Memory,
    ) -> Result<Option<Self>> {
        let Ok(export) =
            instance.get_typed_func::<(), u32>(&mut *store, "lean:mailbox")
        else {
            return Ok(None);
        };
        let at = export.call_async(&mut *store, ()).await?;
        let data = memory.data(&*store);
        Ok(Self::from_memory(data, at))
    }

    fn from_memory(data: &[u8], at: u32) -> Option<Self> {
        let version = read(data, at, 0)?;
        let target_capacity = read(data, at, TARGET_CAPACITY)?;
        match version {
            VERSION_V1 => Some(Self {
                at,
                version,
                target_offset: TARGET_V1,
                target_capacity,
                req_headers_offset: 0,
                req_headers_capacity: 0,
                req_body_offset: 0,
                req_body_capacity: 0,
            }),
            VERSION_V2 => {
                let req_headers_capacity =
                    read(data, at, REQ_HEADERS_CAPACITY)?;
                let req_body_capacity = read(data, at, REQ_BODY_CAPACITY)?;
                let req_headers_offset =
                    TARGET_V2.checked_add(target_capacity)?;
                let req_body_offset =
                    req_headers_offset.checked_add(req_headers_capacity)?;
                Some(Self {
                    at,
                    version,
                    target_offset: TARGET_V2,
                    target_capacity,
                    req_headers_offset,
                    req_headers_capacity,
                    req_body_offset,
                    req_body_capacity,
                })
            }
            _ => None,
        }
    }

    /// Writes the request. `Placed::direct == false` means the target or
    /// method did not fit and the guest must read via `wasi:http`.
    /// On v2, `headers` and `body` fit independently; either may fall back
    /// to `wasi:http` while the rest uses the mailbox.
    pub(crate) fn put_request(
        self,
        data: &mut [u8],
        method: &[u8],
        target: &[u8],
        headers: &[u8],
        body: &[u8],
    ) -> Placed {
        let (Some(code), Ok(len)) =
            (method_code(method), u32::try_from(target.len()))
        else {
            return Placed::default();
        };
        if len > self.target_capacity {
            return Placed::default();
        }
        let Some(target_at) = self.at.checked_add(self.target_offset) else {
            return Placed::default();
        };
        let Some(bytes) = range(data, target_at, len) else {
            return Placed::default();
        };
        bytes.copy_from_slice(target);

        let mut placed = Placed {
            direct: true,
            headers: false,
            body: false,
        };
        if self.version >= VERSION_V2 {
            let mut flags = 0_u32;
            if let Ok(hlen) = u32::try_from(headers.len())
                && hlen <= self.req_headers_capacity
                && let Some(at) = self.at.checked_add(self.req_headers_offset)
                && let Some(dst) = range(data, at, hlen)
            {
                dst.copy_from_slice(headers);
                if write(data, self.at, REQ_HEADERS_LEN, hlen) {
                    flags |= FLAG_HEADERS;
                    placed.headers = true;
                }
            }
            if !placed.headers {
                let _ = write(data, self.at, REQ_HEADERS_LEN, 0);
            }

            if let Ok(blen) = u32::try_from(body.len())
                && blen <= self.req_body_capacity
                && let Some(at) = self.at.checked_add(self.req_body_offset)
                && let Some(dst) = range(data, at, blen)
            {
                dst.copy_from_slice(body);
                if write(data, self.at, REQ_BODY_LEN, blen) {
                    flags |= FLAG_BODY;
                    placed.body = true;
                }
            }
            if !placed.body {
                let _ = write(data, self.at, REQ_BODY_LEN, 0);
            }

            if !write(data, self.at, REQ_FLAGS, flags) {
                return Placed::default();
            }
        }

        if write(data, self.at, METHOD, code)
            && write(data, self.at, TARGET_LEN, len)
            && write(data, self.at, STATE, REQUEST)
        {
            placed
        } else {
            Placed::default()
        }
    }

    /// Writes a reply the guest left directly into the wire buffer `out`,
    /// avoiding intermediate copies into `Host`. Returns `Ok(true)` if a
    /// mailbox reply was present and written.
    pub(crate) fn write_reply(
        self,
        data: &mut [u8],
        method: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<bool> {
        use std::io::Write;
        if read(data, self.at, STATE) != Some(REPLY) {
            return Ok(false);
        }
        write(data, self.at, STATE, 0);
        let field = |offset| {
            read(data, self.at, offset)
                .ok_or_else(|| wasmtime::format_err!("mailbox out of bounds"))
        };
        let status = u16::try_from(field(STATUS)?)
            .ok()
            .filter(|status| (100..=999).contains(status))
            .ok_or_else(|| wasmtime::format_err!("invalid status"))?;
        let (headers_at, headers_len) = (field(HEADERS)?, field(HEADERS + 4)?);
        let (body_at, body_len) = (field(BODY)?, field(BODY + 4)?);
        let out_of_bounds =
            || wasmtime::format_err!("guest pointer out of bounds");
        let headers =
            get(data, headers_at, headers_len).ok_or_else(out_of_bounds)?;
        let body = get(data, body_at, body_len).ok_or_else(out_of_bounds)?;

        out.clear();
        let _ = write!(
            out,
            "HTTP/1.1 {status} {}\r\n",
            crate::imports::reason(status)
        );
        let declared = match append_headers(headers, out) {
            Ok(declared) => declared,
            Err(error) => {
                out.clear();
                return Err(error);
            }
        };
        if method == b"HEAD" {
            if let Some(length) = declared {
                let _ = write!(out, "content-length: {length}\r\n");
            }
            out.extend_from_slice(b"\r\n");
        } else {
            let _ = write!(out, "content-length: {}\r\n\r\n", body.len());
            out.extend_from_slice(body);
        }
        Ok(true)
    }
}

fn method_code(method: &[u8]) -> Option<u32> {
    Some(match method {
        b"GET" => 0,
        b"HEAD" => 1,
        b"POST" => 2,
        b"PUT" => 3,
        b"DELETE" => 4,
        b"CONNECT" => 5,
        b"OPTIONS" => 6,
        b"TRACE" => 7,
        b"PATCH" => 8,
        _ => return None,
    })
}

fn get(data: &[u8], at: u32, len: u32) -> Option<&[u8]> {
    let start = addr(at);
    data.get(start..start.checked_add(addr(len))?)
}

fn range(data: &mut [u8], at: u32, len: u32) -> Option<&mut [u8]> {
    let start = addr(at);
    data.get_mut(start..start.checked_add(addr(len))?)
}

fn read(data: &[u8], at: u32, offset: u32) -> Option<u32> {
    let bytes = get(data, at.checked_add(offset)?, 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn write(data: &mut [u8], at: u32, offset: u32, value: u32) -> bool {
    at.checked_add(offset)
        .and_then(|at| range(data, at, 4))
        .map(|bytes| bytes.copy_from_slice(&value.to_le_bytes()))
        .is_some()
}

/// Checks `name: value\r\n` lines and copies them to `out`, minus the
/// framing headers the host owns. Returns the guest's `content-length`.
#[cfg(test)]
fn headers_into(block: &[u8], out: &mut Vec<u8>) -> Result<Option<u64>> {
    out.clear();
    append_headers(block, out)
}

fn append_headers(block: &[u8], out: &mut Vec<u8>) -> Result<Option<u64>> {
    let mut declared = None;
    let mut rest = block;
    while !rest.is_empty() {
        let end = rest
            .windows(2)
            .position(|pair| pair == b"\r\n")
            .ok_or_else(|| wasmtime::format_err!("unterminated header"))?;
        let line = &rest[..end];
        rest = &rest[end + 2..];
        let colon = line
            .iter()
            .position(|byte| *byte == b':')
            .ok_or_else(|| wasmtime::format_err!("header without a name"))?;
        let (name, value) =
            (&line[..colon], line[colon + 1..].trim_ascii_start());
        if name.is_empty() || !name.iter().all(|byte| is_token(*byte)) {
            return Err(wasmtime::format_err!("invalid header name"));
        }
        if value
            .iter()
            .any(|byte| matches!(byte, b'\r' | b'\n' | b'\0'))
        {
            return Err(wasmtime::format_err!("invalid header value"));
        }
        if name.eq_ignore_ascii_case(b"content-length") {
            declared = std::str::from_utf8(value)
                .ok()
                .and_then(|value| value.trim().parse().ok());
            continue;
        }
        if name.eq_ignore_ascii_case(b"transfer-encoding") {
            continue;
        }
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(value);
        out.extend_from_slice(b"\r\n");
    }
    Ok(declared)
}

fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_keep_repeats_and_drop_framing() {
        let mut out = Vec::new();
        let declared = headers_into(
            b"set-cookie: a=1\r\nset-cookie: b=2\r\ncontent-length: 7\r\ntransfer-encoding: chunked\r\n",
            &mut out,
        )
        .unwrap();
        assert_eq!(declared, Some(7));
        assert_eq!(out, b"set-cookie: a=1\r\nset-cookie: b=2\r\n");
    }

    #[test]
    fn malformed_headers_are_refused() {
        let mut out = Vec::new();
        for block in [
            &b"no-end: x"[..],
            b"no colon\r\n",
            b": empty\r\n",
            b"bad name: x\r\n",
            b"x: a\rb\r\n",
        ] {
            assert!(headers_into(block, &mut out).is_err(), "{block:?}");
        }
    }

    #[test]
    fn v1_request_round_trips_and_overlong_targets_do_not_fit() {
        let mut data = vec![0; 200];
        assert!(write(&mut data, 8, 0, VERSION_V1));
        assert!(write(&mut data, 8, TARGET_CAPACITY, 16));
        let mailbox = Mailbox::from_memory(&data, 8).unwrap();
        let placed = mailbox.put_request(
            &mut data,
            b"POST",
            b"/a?b=1",
            b"x: 1\r\n",
            b"hi",
        );
        assert_eq!(
            placed,
            Placed {
                direct: true,
                headers: false,
                body: false,
            }
        );
        assert_eq!(read(&data, 8, STATE), Some(REQUEST));
        assert_eq!(read(&data, 8, METHOD), Some(2));
        assert_eq!(get(&data, 8 + TARGET_V1, 6), Some(&b"/a?b=1"[..]));
        assert!(
            !mailbox
                .put_request(&mut data, b"GET", &[b'a'; 17], b"", b"")
                .direct
        );
        assert!(
            !mailbox
                .put_request(&mut data, b"BREW", b"/", b"", b"")
                .direct
        );
        let edge = Mailbox {
            at: 190,
            version: VERSION_V1,
            target_offset: TARGET_V1,
            target_capacity: 16,
            req_headers_offset: 0,
            req_headers_capacity: 0,
            req_body_offset: 0,
            req_body_capacity: 0,
        };
        assert!(!edge.put_request(&mut data, b"GET", b"/", b"", b"").direct);
    }

    #[test]
    fn v2_inlines_headers_and_body_with_independent_overflow() {
        let mut data = vec![0; 256];
        let at = 8;
        assert!(write(&mut data, at, 0, VERSION_V2));
        assert!(write(&mut data, at, TARGET_CAPACITY, 16));
        assert!(write(&mut data, at, REQ_HEADERS_CAPACITY, 24));
        assert!(write(&mut data, at, REQ_BODY_CAPACITY, 12));
        let mailbox = Mailbox::from_memory(&data, at).unwrap();

        // Everything fits.
        let placed = mailbox.put_request(
            &mut data,
            b"POST",
            b"/api/inc",
            b"content-length: 4\r\n",
            b"n=42",
        );
        assert_eq!(
            placed,
            Placed {
                direct: true,
                headers: true,
                body: true,
            }
        );
        assert_eq!(read(&data, at, STATE), Some(REQUEST));
        assert_eq!(read(&data, at, REQ_FLAGS), Some(FLAG_HEADERS | FLAG_BODY));
        assert_eq!(get(&data, at + TARGET_V2, 8), Some(&b"/api/inc"[..]));
        assert_eq!(
            get(&data, at + TARGET_V2 + 16, 19),
            Some(&b"content-length: 4\r\n"[..])
        );
        assert_eq!(get(&data, at + TARGET_V2 + 16 + 24, 4), Some(&b"n=42"[..]));

        // Oversized body falls back while headers still inline.
        let placed = mailbox.put_request(
            &mut data,
            b"POST",
            b"/upload",
            b"x: 1\r\n",
            &[b'z'; 13],
        );
        assert_eq!(
            placed,
            Placed {
                direct: true,
                headers: true,
                body: false,
            }
        );
        assert_eq!(read(&data, at, REQ_FLAGS), Some(FLAG_HEADERS));
        assert_eq!(read(&data, at, REQ_BODY_LEN), Some(0));

        // Oversized headers fall back while body still inlines.
        let placed = mailbox.put_request(
            &mut data,
            b"POST",
            b"/big-hdr",
            &[b'h'; 25],
            b"ok",
        );
        assert_eq!(
            placed,
            Placed {
                direct: true,
                headers: false,
                body: true,
            }
        );
        assert_eq!(read(&data, at, REQ_FLAGS), Some(FLAG_BODY));
        assert_eq!(read(&data, at, REQ_HEADERS_LEN), Some(0));
    }

    #[test]
    fn write_reply_formats_get_head_and_rejects_bad_headers() {
        let mut data = vec![0; 512];
        let at = 8u32;
        assert!(write(&mut data, at, 0, VERSION_V2));
        assert!(write(&mut data, at, TARGET_CAPACITY, 16));
        assert!(write(&mut data, at, REQ_HEADERS_CAPACITY, 16));
        assert!(write(&mut data, at, REQ_BODY_CAPACITY, 16));
        let mailbox = Mailbox::from_memory(&data, at).unwrap();

        let headers = b"content-type: text/plain\r\ncontent-length: 99\r\n";
        let body = b"hello";
        let h_at = 256usize;
        let b_at = 384usize;
        data[h_at..h_at + headers.len()].copy_from_slice(headers);
        data[b_at..b_at + body.len()].copy_from_slice(body);

        let seed_reply = |data: &mut [u8], h_len: usize| {
            write(data, at, STATE, REPLY);
            write(data, at, STATUS, 200);
            write(data, at, HEADERS, u32::try_from(h_at).unwrap());
            write(data, at, HEADERS + 4, u32::try_from(h_len).unwrap());
            write(data, at, BODY, u32::try_from(b_at).unwrap());
            write(data, at, BODY + 4, u32::try_from(body.len()).unwrap());
        };

        // GET writes body and replaces declared content-length with body.len().
        seed_reply(&mut data, headers.len());
        let mut out = Vec::new();
        assert!(mailbox.write_reply(&mut data, b"GET", &mut out).unwrap());
        assert_eq!(
            out,
            b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 5\r\n\r\nhello"
        );
        assert_eq!(read(&data, at, STATE), Some(0));

        // HEAD omits body and preserves declared content-length.
        seed_reply(&mut data, headers.len());
        assert!(mailbox.write_reply(&mut data, b"HEAD", &mut out).unwrap());
        assert_eq!(
            out,
            b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 99\r\n\r\n"
        );

        // Malformed header errors and clears `out`.
        let bad = b"bad header: x\r\n";
        data[h_at..h_at + bad.len()].copy_from_slice(bad);
        seed_reply(&mut data, bad.len());
        assert!(mailbox.write_reply(&mut data, b"GET", &mut out).is_err());
        assert_eq!(out, b"");
    }
}
