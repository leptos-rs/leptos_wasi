//! The adapter's `lean:mailbox` export: a request goes in and a ready
//! response comes out through guest memory, with no host calls.
//!
//! Layout (little-endian `u32`s): `version`, `state`, `method`,
//! `target_len`, `target_capacity`, `status`, `headers_ptr`, `headers_len`,
//! `body_ptr`, `body_len`, then `target_capacity` bytes of target.

use crate::imports::{Host, addr};
use wasmtime::{Instance, Memory, Result, Store};

const VERSION: u32 = 1;
const STATE: u32 = 4;
const METHOD: u32 = 8;
const TARGET_LEN: u32 = 12;
const TARGET_CAPACITY: u32 = 16;
const STATUS: u32 = 20;
const HEADERS: u32 = 24;
const BODY: u32 = 32;
const TARGET: u32 = 40;
const REQUEST: u32 = 1;
const REPLY: u32 = 2;

/// Where a guest's mailbox lives, if it has one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mailbox {
    at: u32,
    capacity: u32,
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
        if read(data, at, 0) != Some(VERSION) {
            return Ok(None);
        }
        Ok(read(data, at, TARGET_CAPACITY)
            .map(|capacity| Self { at, capacity }))
    }

    /// Writes the request. `false` means it does not fit and the guest
    /// must read it through `wasi:http`.
    pub(crate) fn put_request(
        self,
        data: &mut [u8],
        method: &[u8],
        target: &[u8],
    ) -> bool {
        let (Some(code), Ok(len)) =
            (method_code(method), u32::try_from(target.len()))
        else {
            return false;
        };
        if len > self.capacity {
            return false;
        }
        let Some(bytes) = range(data, self.at + TARGET, len) else {
            return false;
        };
        bytes.copy_from_slice(target);
        write(data, self.at, METHOD, code)
            && write(data, self.at, TARGET_LEN, len)
            && write(data, self.at, STATE, REQUEST)
    }

    /// Takes a reply the guest left, if any, into the host's response
    /// fields. A malformed reply is an error.
    pub(crate) fn take_reply(
        self,
        data: &mut [u8],
        host: &mut Host,
    ) -> Result<bool> {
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
        let mut encoded = std::mem::take(&mut host.response_headers);
        host.declared_length = headers_into(headers, &mut encoded)?;
        host.response_headers = encoded;
        let body = get(data, body_at, body_len).ok_or_else(out_of_bounds)?;
        host.response_body.clear();
        host.response_body.extend_from_slice(body);
        host.status = status;
        host.responded = true;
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
fn headers_into(block: &[u8], out: &mut Vec<u8>) -> Result<Option<u64>> {
    out.clear();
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
    fn a_request_round_trips_and_overlong_targets_do_not_fit() {
        let mut data = vec![0; 200];
        let mailbox = Mailbox {
            at: 8,
            capacity: 16,
        };
        assert!(mailbox.put_request(&mut data, b"POST", b"/a?b=1"));
        assert_eq!(read(&data, 8, STATE), Some(REQUEST));
        assert_eq!(read(&data, 8, METHOD), Some(2));
        assert_eq!(get(&data, 8 + TARGET, 6), Some(&b"/a?b=1"[..]));
        assert!(!mailbox.put_request(&mut data, b"GET", &[b'a'; 17]));
        assert!(!mailbox.put_request(&mut data, b"BREW", b"/"));
        let edge = Mailbox {
            at: 190,
            capacity: 16,
        };
        assert!(!edge.put_request(&mut data, b"GET", b"/"));
    }
}
