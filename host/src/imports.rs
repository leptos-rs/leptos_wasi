//! `wasi:http` imports for the lean adapter's core module.
//!
//! The per-request resources of the buffered path (request, headers,
//! response, body, streams, outparam) are fixed handles below
//! [`TABLE_BASE`], so the fast path never touches a table. Resources a guest
//! can create several of (timers, outbound requests and their responses)
//! live in [`Table`].

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use tokio::io::AsyncWriteExt;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::Notify;
use tokio::time::Instant;
use wasmtime::{Caller, Linker, Memory, Result, StoreLimits, TypedFunc};

const HTTP: &str = "wasi:http/types@0.2.12";
const STREAMS: &str = "wasi:io/streams@0.2.12";
const STREAMS_0: &str = "wasi:io/streams@0.2.0";
const POLL: &str = "wasi:io/poll@0.2.12";

pub(crate) const INCOMING_REQUEST: u32 = 1;
pub(crate) const RESPONSE_OUTPARAM: u32 = 10;
const REQUEST_HEADERS: u32 = 2;
const REQUEST_BODY: u32 = 3;
const REQUEST_BODY_STREAM: u32 = 4;
const RESPONSE_FIELDS: u32 = 5;
const OUTGOING_RESPONSE: u32 = 6;
const RESPONSE_BODY: u32 = 7;
const RESPONSE_BODY_STREAM: u32 = 8;
const STDERR: u32 = 9;
const TABLE_BASE: u32 = 100;

/// `error-code` discriminants from `wasi:http/types`.
const ERROR_DESTINATION_NOT_FOUND: u8 = 2;
const ERROR_CONNECTION_REFUSED: u8 = 6;
const ERROR_CONNECTION_TIMEOUT: u8 = 8;
const ERROR_TLS_CERTIFICATE: u8 = 13;
const ERROR_URI_INVALID: u8 = 19;
const ERROR_INTERNAL: u8 = 38;

type Outcome = std::result::Result<(u16, Bytes), u8>;

/// An outbound request in flight; the spawned task fills `outcome`.
#[derive(Default)]
pub(crate) struct Pending {
    outcome: Mutex<Option<Outcome>>,
}

impl Pending {
    fn is_done(&self) -> bool {
        self.outcome
            .lock()
            .map_or(true, |outcome| outcome.is_some())
    }
}

enum Resource {
    Fields,
    OutgoingRequest {
        scheme: Option<String>,
        authority: Option<String>,
        path: Option<String>,
    },
    Future {
        pending: Arc<Pending>,
        taken: bool,
    },
    IncomingResponse {
        status: u16,
        body: Option<Bytes>,
    },
    IncomingBody(Option<Bytes>),
    InputStream(Bytes),
    Timer(Instant),
    FutureReady(Arc<Pending>),
    AlwaysReady,
}

#[derive(Default)]
pub(crate) struct Table {
    slots: Vec<Option<Resource>>,
    free: Vec<usize>,
}

impl Table {
    fn push(&mut self, resource: Resource) -> u32 {
        let index = if let Some(index) = self.free.pop() {
            self.slots[index] = Some(resource);
            index
        } else {
            self.slots.push(Some(resource));
            self.slots.len() - 1
        };
        TABLE_BASE + u32::try_from(index).expect("fewer than 2^32 resources")
    }

    fn get_mut(&mut self, handle: u32) -> Option<&mut Resource> {
        let index = addr(handle.checked_sub(TABLE_BASE)?);
        self.slots.get_mut(index)?.as_mut()
    }

    fn remove(&mut self, handle: u32) -> Option<Resource> {
        let index = addr(handle.checked_sub(TABLE_BASE)?);
        let resource = self.slots.get_mut(index)?.take();
        if resource.is_some() {
            self.free.push(index);
        }
        resource
    }

    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.free.clear();
    }
}

pub(crate) struct Host {
    pub memory: Option<Memory>,
    pub realloc: Option<TypedFunc<(u32, u32, u32, u32), u32>>,
    pub limits: StoreLimits,
    pub client: reqwest::Client,
    pub notify: Arc<Notify>,
    pub table: Table,
    pub method: Vec<u8>,
    pub target: Vec<u8>,
    /// Guest copy of `target`, allocated before the call so the fast path
    /// makes no nested wasm call (and needs no second fiber stack).
    pub target_at: Option<u32>,
    pub headers: Vec<u8>,
    pub body: Vec<u8>,
    pub body_read: bool,
    pub responded: bool,
    pub status: u16,
    pub response_headers: Vec<u8>,
    /// The guest's `content-length`, sent only in answer to `HEAD`.
    pub declared_length: Option<u64>,
    pub response_body: Vec<u8>,
    /// Set once a response head with `transfer-encoding: chunked` was sent.
    pub streaming: bool,
    /// The connection, lent to the store for the duration of one request so
    /// a response can be streamed while the guest waits on host I/O.
    pub writer: Option<OwnedWriteHalf>,
    #[cfg(feature = "count-calls")]
    pub calls: u32,
}

impl Host {
    pub(crate) fn new(limits: StoreLimits, client: reqwest::Client) -> Self {
        Self {
            memory: None,
            realloc: None,
            limits,
            client,
            notify: Arc::default(),
            table: Table::default(),
            method: Vec::new(),
            target: Vec::new(),
            target_at: None,
            headers: Vec::new(),
            body: Vec::new(),
            body_read: false,
            responded: false,
            status: 500,
            response_headers: Vec::new(),
            declared_length: None,
            response_body: Vec::new(),
            streaming: false,
            writer: None,
            #[cfg(feature = "count-calls")]
            calls: 0,
        }
    }

    pub(crate) fn write_head(&self, out: &mut Vec<u8>, framing: Framing) {
        let _ =
            write!(out, "HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        out.extend_from_slice(&self.response_headers);
        if self.method == b"HEAD" {
            if let Some(length) = self.declared_length {
                let _ = write!(out, "content-length: {length}\r\n");
            }
            out.extend_from_slice(b"\r\n");
        } else if framing == Framing::Chunked {
            out.extend_from_slice(b"transfer-encoding: chunked\r\n\r\n");
        } else {
            let _ = write!(
                out,
                "content-length: {}\r\n\r\n",
                self.response_body.len()
            );
        }
    }
}

/// How a response body is delimited on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Framing {
    /// `content-length`, or no body.
    Length,
    /// `transfer-encoding: chunked`, for a body still being produced.
    Chunked,
}

pub(crate) fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        418 => "I'm a teapot",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

pub(crate) fn write_chunk(out: &mut Vec<u8>, bytes: &[u8]) {
    if !bytes.is_empty() {
        let _ = write!(out, "{:x}\r\n", bytes.len());
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
}

type Cx<'a> = Caller<'a, Host>;

fn memory<'a>(cx: &'a mut Cx<'_>) -> &'a mut [u8] {
    let memory = cx.data().memory.expect("memory export");
    memory.data_mut(cx)
}

/// Converts a guest address or length; Wasmtime only runs on 64-bit hosts.
pub(crate) fn addr(value: u32) -> usize {
    usize::try_from(value).expect("usize holds every u32")
}

/// Converts a host length to a guest length.
pub(crate) fn guest_len(len: usize) -> Result<u32> {
    u32::try_from(len)
        .map_err(|_| wasmtime::format_err!("{len} bytes exceed guest memory"))
}

fn range<'a>(cx: &'a mut Cx<'_>, at: u32, len: usize) -> Result<&'a mut [u8]> {
    let start = addr(at);
    memory(cx)
        .get_mut(start..start + len)
        .ok_or_else(|| wasmtime::format_err!("guest pointer out of bounds"))
}

fn slice<'a>(cx: &'a mut Cx<'_>, at: u32, len: u32) -> Result<&'a [u8]> {
    Ok(range(cx, at, addr(len))?)
}

fn w8(cx: &mut Cx<'_>, at: u32, value: u8) -> Result<()> {
    range(cx, at, 1)?[0] = value;
    Ok(())
}

fn w32(cx: &mut Cx<'_>, at: u32, value: u32) -> Result<()> {
    range(cx, at, 4)?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn w64(cx: &mut Cx<'_>, at: u32, value: u64) -> Result<()> {
    range(cx, at, 8)?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn r32(cx: &mut Cx<'_>, at: u32) -> Result<u32> {
    let bytes = range(cx, at, 4)?;
    Ok(u32::from_le_bytes(
        bytes.try_into().expect("range returns 4 bytes"),
    ))
}

fn string(cx: &mut Cx<'_>, at: u32, len: u32) -> Result<String> {
    Ok(String::from_utf8_lossy(slice(cx, at, len)?).into_owned())
}

async fn alloc(cx: &mut Cx<'_>, align: u32, len: u32) -> Result<u32> {
    if len == 0 {
        return Ok(align);
    }
    let realloc = cx.data().realloc.clone().expect("cabi_realloc export");
    realloc.call_async(&mut *cx, (0, 0, align, len)).await
}

async fn put(cx: &mut Cx<'_>, bytes: &[u8]) -> Result<u32> {
    let at = alloc(cx, 1, guest_len(bytes.len())?).await?;
    range(cx, at, bytes.len())?.copy_from_slice(bytes);
    Ok(at)
}

/// Writes `result<own<T>, E>` = `ok(handle)` at `ret`.
fn ok_handle(cx: &mut Cx<'_>, ret: u32, handle: u32) -> Result<()> {
    w8(cx, ret, 0)?;
    w32(cx, ret + 4, handle)
}

/// Writes `result<list<u8>, stream-error>` for one read of `bytes`.
async fn read_result(
    cx: &mut Cx<'_>,
    ret: u32,
    bytes: Option<&[u8]>,
) -> Result<()> {
    if let Some(bytes) = bytes {
        let at = put(cx, bytes).await?;
        w8(cx, ret, 0)?;
        w32(cx, ret + 4, at)?;
        w32(cx, ret + 8, guest_len(bytes.len())?)?;
    } else {
        w8(cx, ret, 1)?;
        w8(cx, ret + 4, 1)?; // stream-error::closed
    }
    Ok(())
}

async fn read(cx: &mut Cx<'_>, this: u32, max: u64, ret: u32) -> Result<()> {
    let max = usize::try_from(max).unwrap_or(usize::MAX).min(1 << 20);
    if this == REQUEST_BODY_STREAM {
        if cx.data().body_read || cx.data().body.is_empty() {
            return read_result(cx, ret, None).await;
        }
        cx.data_mut().body_read = true;
        let body = std::mem::take(&mut cx.data_mut().body);
        let result = read_result(cx, ret, Some(&body)).await;
        cx.data_mut().body = body;
        return result;
    }
    let chunk = match cx.data_mut().table.get_mut(this) {
        Some(Resource::InputStream(data)) if !data.is_empty() => {
            Some(data.split_to(max.min(data.len())))
        }
        _ => None,
    };
    read_result(cx, ret, chunk.as_deref()).await
}

/// Sends the response produced so far, switching to chunked encoding, so
/// a client sees streamed output while the guest waits.
async fn flush_streamed(cx: &mut Cx<'_>) -> Result<()> {
    let host = cx.data_mut();
    if !host.responded || (host.streaming && host.response_body.is_empty()) {
        return Ok(());
    }
    let Some(mut writer) = host.writer.take() else {
        return Ok(());
    };
    let mut out = Vec::new();
    if !host.streaming {
        host.write_head(&mut out, Framing::Chunked);
        host.streaming = true;
    }
    if host.method != b"HEAD" {
        write_chunk(&mut out, &host.response_body);
    }
    host.response_body.clear();
    let written = writer.write_all(&out).await;
    cx.data_mut().writer = Some(writer);
    // A closed client is reported when the response is finished.
    let _ = written;
    Ok(())
}

fn spawn_request(cx: &mut Cx<'_>, url: String) -> Arc<Pending> {
    let pending = Arc::new(Pending::default());
    let (client, notify) =
        (cx.data().client.clone(), Arc::clone(&cx.data().notify));
    let task = Arc::clone(&pending);
    tokio::spawn(async move {
        let outcome = match client.get(&url).send().await {
            Ok(response) => {
                let status = response.status().as_u16();
                match response.bytes().await {
                    Ok(body) => Ok((status, body)),
                    Err(error) => Err(error_code(&error)),
                }
            }
            Err(error) => Err(error_code(&error)),
        };
        if let Ok(mut slot) = task.outcome.lock() {
            *slot = Some(outcome);
        }
        notify.notify_one();
    });
    pending
}

fn error_code(error: &reqwest::Error) -> u8 {
    if error.is_timeout() {
        ERROR_CONNECTION_TIMEOUT
    } else if error.is_connect() {
        let message = format!("{error:?}");
        if message.contains("dns error") {
            ERROR_DESTINATION_NOT_FOUND
        } else if message.contains("InvalidCertificate") {
            ERROR_TLS_CERTIFICATE
        } else {
            ERROR_CONNECTION_REFUSED
        }
    } else if error.is_builder() {
        ERROR_URI_INVALID
    } else {
        ERROR_INTERNAL
    }
}

/// Writes `result<own<future-incoming-response>, error-code>` or the
/// `option<result<result<own<incoming-response>, error-code>, ()>>` payload
/// of an error code at `at`.
fn error_at(cx: &mut Cx<'_>, at: u32, code: u8) -> Result<()> {
    w8(cx, at, code)?;
    if code == ERROR_INTERNAL {
        w8(cx, at + 8, 0)?; // internal-error(none)
    }
    Ok(())
}

/// Registers every import the adapter's core module uses.
#[expect(
    clippy::too_many_lines,
    reason = "a flat table of imports reads best in one place"
)]
pub(crate) fn link(linker: &mut Linker<Host>) -> Result<()> {
    // Incoming request.
    linker.func_wrap_async(
        HTTP,
        "[method]incoming-request.path-with-query",
        |mut cx: Cx<'_>, (_this, ret): (u32, u32)| {
            Box::new(async move {
                let target = std::mem::take(&mut cx.data_mut().target);
                let at = match cx.data_mut().target_at.take() {
                    Some(at) => Ok(at),
                    None => put(&mut cx, &target).await,
                };
                let len = guest_len(target.len())?;
                cx.data_mut().target = target;
                w8(&mut cx, ret, 1)?;
                w32(&mut cx, ret + 4, at?)?;
                w32(&mut cx, ret + 8, len)?;
                Ok(())
            })
        },
    )?;
    linker.func_wrap_async(
        HTTP,
        "[method]incoming-request.method",
        |mut cx: Cx<'_>, (_this, ret): (u32, u32)| {
            Box::new(async move {
                const NAMES: [&[u8]; 9] = [
                    b"GET", b"HEAD", b"POST", b"PUT", b"DELETE", b"CONNECT",
                    b"OPTIONS", b"TRACE", b"PATCH",
                ];
                let method = std::mem::take(&mut cx.data_mut().method);
                let known =
                    NAMES.iter().position(|name| *name == method.as_slice());
                let result = match known {
                    Some(index) => w8(&mut cx, ret, u8::try_from(index)?),
                    None => match put(&mut cx, &method).await {
                        Ok(at) => w8(&mut cx, ret, 9)
                            .and_then(|()| w32(&mut cx, ret + 4, at))
                            .and_then(|()| guest_len(method.len()))
                            .and_then(|len| w32(&mut cx, ret + 8, len)),
                        Err(error) => Err(error),
                    },
                };
                cx.data_mut().method = method;
                result
            })
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-request.headers",
        |_: Cx<'_>, _this: u32| -> u32 { REQUEST_HEADERS },
    )?;
    linker.func_wrap_async(
        HTTP,
        "[method]fields.entries",
        |mut cx: Cx<'_>, (_this, ret): (u32, u32)| {
            Box::new(async move {
                let headers = std::mem::take(&mut cx.data_mut().headers);
                let result = entries(&mut cx, &headers, ret).await;
                cx.data_mut().headers = headers;
                result
            })
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]fields.has",
        |mut cx: Cx<'_>, this: u32, ptr: u32, len: u32| -> Result<u32> {
            if this != REQUEST_HEADERS {
                return Ok(0);
            }
            let name = slice(&mut cx, ptr, len)?.to_vec();
            Ok(u32::from(has_header(&cx.data().headers, &name)))
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-request.consume",
        |mut cx: Cx<'_>, _this: u32, ret: u32| {
            ok_handle(&mut cx, ret, REQUEST_BODY)
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-body.stream",
        |mut cx: Cx<'_>, this: u32, ret: u32| {
            if this == REQUEST_BODY {
                return ok_handle(&mut cx, ret, REQUEST_BODY_STREAM);
            }
            let table = &mut cx.data_mut().table;
            let body = match table.get_mut(this) {
                Some(Resource::IncomingBody(body)) => body.take(),
                _ => None,
            };
            match body {
                Some(body) => {
                    let handle = table.push(Resource::InputStream(body));
                    ok_handle(&mut cx, ret, handle)
                }
                None => w8(&mut cx, ret, 1),
            }
        },
    )?;
    for name in [
        "[method]input-stream.read",
        "[method]input-stream.blocking-read",
    ] {
        linker.func_wrap_async(
            STREAMS,
            name,
            |mut cx: Cx<'_>, (this, len, ret): (u32, u64, u32)| {
                Box::new(async move { read(&mut cx, this, len, ret).await })
            },
        )?;
    }
    linker.func_wrap(
        STREAMS,
        "[method]input-stream.subscribe",
        |mut cx: Cx<'_>, _this: u32| -> u32 {
            cx.data_mut().table.push(Resource::AlwaysReady)
        },
    )?;

    // Outgoing response.
    linker.func_wrap(
        HTTP,
        "[static]fields.from-list",
        |mut cx: Cx<'_>, list: u32, len: u32, ret: u32| -> Result<()> {
            let mut out = std::mem::take(&mut cx.data_mut().response_headers);
            out.clear();
            let mut declared = None;
            for index in 0..len {
                let entry = list + index * 16;
                let (name, name_len) =
                    (r32(&mut cx, entry)?, r32(&mut cx, entry + 4)?);
                let (value, value_len) =
                    (r32(&mut cx, entry + 8)?, r32(&mut cx, entry + 12)?);
                let name = slice(&mut cx, name, name_len)?;
                // The host owns message framing.
                if name.eq_ignore_ascii_case(b"content-length") {
                    declared =
                        std::str::from_utf8(slice(&mut cx, value, value_len)?)
                            .ok()
                            .and_then(|value| value.trim().parse().ok());
                    continue;
                }
                if name.eq_ignore_ascii_case(b"transfer-encoding") {
                    continue;
                }
                out.extend_from_slice(name);
                out.extend_from_slice(b": ");
                out.extend_from_slice(slice(&mut cx, value, value_len)?);
                out.extend_from_slice(b"\r\n");
            }
            cx.data_mut().response_headers = out;
            cx.data_mut().declared_length = declared;
            ok_handle(&mut cx, ret, RESPONSE_FIELDS)
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[constructor]outgoing-response",
        |mut cx: Cx<'_>, _fields: u32| -> u32 {
            cx.data_mut().status = 200;
            OUTGOING_RESPONSE
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-response.set-status-code",
        |mut cx: Cx<'_>, _this: u32, code: u32| -> u32 {
            let Ok(code) = u16::try_from(code) else {
                return 1;
            };
            cx.data_mut().status = code;
            0
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-response.body",
        |mut cx: Cx<'_>, _this: u32, ret: u32| {
            ok_handle(&mut cx, ret, RESPONSE_BODY)
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-body.write",
        |mut cx: Cx<'_>, _this: u32, ret: u32| {
            ok_handle(&mut cx, ret, RESPONSE_BODY_STREAM)
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[static]response-outparam.set",
        |mut cx: Cx<'_>,
         _: u32,
         is_err: u32,
         _: u32,
         _: u32,
         _: u64,
         _: u32,
         _: u32,
         _: u32,
         _: u32| {
            let host = cx.data_mut();
            host.responded = true;
            if is_err != 0 {
                host.status = 500;
                host.response_headers.clear();
                host.declared_length = None;
            }
        },
    )?;
    linker.func_wrap(
        STREAMS,
        "[method]output-stream.blocking-write-and-flush",
        |mut cx: Cx<'_>,
         _this: u32,
         ptr: u32,
         len: u32,
         ret: u32|
         -> Result<()> {
            let memory = cx.data().memory.expect("memory export");
            let (mem, host) = memory.data_and_store_mut(&mut cx);
            let bytes =
                mem.get(addr(ptr)..addr(ptr) + addr(len)).ok_or_else(|| {
                    wasmtime::format_err!("guest pointer out of bounds")
                })?;
            host.response_body.extend_from_slice(bytes);
            w8(&mut cx, ret, 0)
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[static]outgoing-body.finish",
        |mut cx: Cx<'_>, _body: u32, _has: u32, _trailers: u32, ret: u32| {
            w8(&mut cx, ret, 0)
        },
    )?;

    // Host I/O: timers, outbound HTTP and `poll`.
    linker.func_wrap(
        "wasi:clocks/monotonic-clock@0.2.12",
        "subscribe-duration",
        |mut cx: Cx<'_>, nanos: u64| -> u32 {
            let at = Instant::now() + std::time::Duration::from_nanos(nanos);
            cx.data_mut().table.push(Resource::Timer(at))
        },
    )?;
    linker.func_wrap_async(
        POLL,
        "poll",
        |mut cx: Cx<'_>, (list, len, ret): (u32, u32, u32)| {
            Box::new(async move { poll(&mut cx, list, len, ret).await })
        },
    )?;
    linker.func_wrap(HTTP, "[constructor]fields", |mut cx: Cx<'_>| -> u32 {
        cx.data_mut().table.push(Resource::Fields)
    })?;
    linker.func_wrap(
        HTTP,
        "[constructor]outgoing-request",
        |mut cx: Cx<'_>, fields: u32| -> u32 {
            let table = &mut cx.data_mut().table;
            table.remove(fields);
            table.push(Resource::OutgoingRequest {
                scheme: None,
                authority: None,
                path: None,
            })
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-request.set-scheme",
        |mut cx: Cx<'_>,
         this: u32,
         some: u32,
         kind: u32,
         ptr: u32,
         len: u32|
         -> Result<u32> {
            let value = match (some, kind) {
                (0, _) => None,
                (_, 0) => Some("http".to_owned()),
                (_, 1) => Some("https".to_owned()),
                _ => Some(string(&mut cx, ptr, len)?),
            };
            Ok(set_part(&mut cx, this, |scheme, _, _| *scheme = value))
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-request.set-authority",
        |mut cx: Cx<'_>,
         this: u32,
         some: u32,
         ptr: u32,
         len: u32|
         -> Result<u32> {
            let value =
                (some != 0).then(|| string(&mut cx, ptr, len)).transpose()?;
            Ok(set_part(&mut cx, this, |_, authority, _| {
                *authority = value;
            }))
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-request.set-path-with-query",
        |mut cx: Cx<'_>,
         this: u32,
         some: u32,
         ptr: u32,
         len: u32|
         -> Result<u32> {
            let value =
                (some != 0).then(|| string(&mut cx, ptr, len)).transpose()?;
            Ok(set_part(&mut cx, this, |_, _, path| *path = value))
        },
    )?;
    linker.func_wrap(
        "wasi:http/outgoing-handler@0.2.12",
        "handle",
        |mut cx: Cx<'_>,
         request: u32,
         _has_options: u32,
         options: u32,
         ret: u32| {
            cx.data_mut().table.remove(options);
            let url = match cx.data_mut().table.remove(request) {
                Some(Resource::OutgoingRequest {
                    scheme,
                    authority: Some(authority),
                    path,
                }) => Some(format!(
                    "{}://{authority}{}",
                    scheme.as_deref().unwrap_or("https"),
                    path.as_deref().unwrap_or("/")
                )),
                _ => None,
            };
            let Some(url) = url else {
                w8(&mut cx, ret, 1)?;
                return error_at(&mut cx, ret + 8, ERROR_URI_INVALID);
            };
            let pending = spawn_request(&mut cx, url);
            let handle = cx.data_mut().table.push(Resource::Future {
                pending,
                taken: false,
            });
            w8(&mut cx, ret, 0)?;
            w32(&mut cx, ret + 8, handle)
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]future-incoming-response.subscribe",
        |mut cx: Cx<'_>, this: u32| -> u32 {
            let table = &mut cx.data_mut().table;
            match table.get_mut(this) {
                Some(Resource::Future { pending, .. }) => {
                    let pending = Arc::clone(pending);
                    table.push(Resource::FutureReady(pending))
                }
                _ => table.push(Resource::AlwaysReady),
            }
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]future-incoming-response.get",
        |mut cx: Cx<'_>, this: u32, ret: u32| {
            let outcome = match cx.data_mut().table.get_mut(this) {
                Some(Resource::Future { pending, taken }) => {
                    if *taken {
                        Some(None)
                    } else {
                        let outcome = pending
                            .outcome
                            .lock()
                            .ok()
                            .and_then(|mut slot| slot.take());
                        *taken = outcome.is_some();
                        outcome.map(Some)
                    }
                }
                _ => Some(None),
            };
            match outcome {
                None => w8(&mut cx, ret, 0),
                Some(None) => {
                    w8(&mut cx, ret, 1)?;
                    w8(&mut cx, ret + 8, 1)
                }
                Some(Some(result)) => {
                    w8(&mut cx, ret, 1)?;
                    w8(&mut cx, ret + 8, 0)?;
                    match result {
                        Ok((status, body)) => {
                            let handle = cx.data_mut().table.push(
                                Resource::IncomingResponse {
                                    status,
                                    body: Some(body),
                                },
                            );
                            w8(&mut cx, ret + 16, 0)?;
                            w32(&mut cx, ret + 24, handle)
                        }
                        Err(code) => {
                            w8(&mut cx, ret + 16, 1)?;
                            error_at(&mut cx, ret + 24, code)
                        }
                    }
                }
            }
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-response.status",
        |mut cx: Cx<'_>, this: u32| -> u32 {
            match cx.data_mut().table.get_mut(this) {
                Some(Resource::IncomingResponse { status, .. }) => {
                    u32::from(*status)
                }
                _ => 0,
            }
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-response.consume",
        |mut cx: Cx<'_>, this: u32, ret: u32| {
            let table = &mut cx.data_mut().table;
            let body = match table.get_mut(this) {
                Some(Resource::IncomingResponse { body, .. }) => body.take(),
                _ => None,
            };
            match body {
                Some(body) => {
                    let handle = table.push(Resource::IncomingBody(Some(body)));
                    ok_handle(&mut cx, ret, handle)
                }
                None => w8(&mut cx, ret, 1),
            }
        },
    )?;

    // Resource drops. Fixed per-request handles are not in the table, so
    // dropping them is a no-op.
    for (module, name) in [
        (HTTP, "[resource-drop]fields"),
        (HTTP, "[resource-drop]incoming-body"),
        (HTTP, "[resource-drop]incoming-request"),
        (HTTP, "[resource-drop]incoming-response"),
        (HTTP, "[resource-drop]future-incoming-response"),
        (HTTP, "[resource-drop]outgoing-body"),
        (HTTP, "[resource-drop]outgoing-request"),
        (HTTP, "[resource-drop]outgoing-response"),
        (HTTP, "[resource-drop]response-outparam"),
        (STREAMS, "[resource-drop]input-stream"),
        (STREAMS, "[resource-drop]output-stream"),
        (STREAMS_0, "[resource-drop]output-stream"),
        (POLL, "[resource-drop]pollable"),
        ("wasi:io/error@0.2.12", "[resource-drop]error"),
    ] {
        linker.func_wrap(module, name, |mut cx: Cx<'_>, handle: u32| {
            cx.data_mut().table.remove(handle);
        })?;
    }

    // Runtime support used by the Rust standard library.
    linker.func_wrap(
        "wasi:random/insecure-seed@0.2.12",
        "insecure-seed",
        |mut cx: Cx<'_>, ret: u32| {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| {
                    u64::try_from(time.as_nanos()).unwrap_or(u64::MAX)
                });
            w64(&mut cx, ret, nanos ^ 0x9e37_79b9_7f4a_7c15)?;
            w64(&mut cx, ret + 8, 0xc2b2_ae3d_27d4_eb4f)
        },
    )?;
    linker.func_wrap(
        "wasi:cli/environment@0.2.0",
        "get-environment",
        |mut cx: Cx<'_>, ret: u32| {
            w32(&mut cx, ret, 4)?;
            w32(&mut cx, ret + 4, 0)
        },
    )?;
    // Seeds the guest's CSPRNG (Leptos' CSP nonces); `rand` reseeds from
    // it periodically, not per request.
    linker.func_wrap(
        "wasi:random/random@0.2.12",
        "get-random-u64",
        |_: Cx<'_>| -> Result<u64> {
            let mut bytes = [0; 8];
            getrandom::getrandom(&mut bytes)
                .map_err(|error| wasmtime::format_err!("getrandom: {error}"))?;
            Ok(u64::from_le_bytes(bytes))
        },
    )?;
    // No preopened directories: a guest `std::fs` call (such as Leptos'
    // `HydrationScripts` looking for a split manifest) fails with ENOENT
    // instead of trapping.
    linker.func_wrap(
        "wasi:filesystem/preopens@0.2.0",
        "get-directories",
        |mut cx: Cx<'_>, ret: u32| {
            w32(&mut cx, ret, 4)?;
            w32(&mut cx, ret + 4, 0)
        },
    )?;
    let started = std::time::Instant::now();
    linker.func_wrap(
        "wasi:clocks/monotonic-clock@0.2.0",
        "now",
        move |_: Cx<'_>| -> u64 {
            u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
        },
    )?;
    linker.func_wrap(
        "wasi:clocks/wall-clock@0.2.0",
        "now",
        |mut cx: Cx<'_>, ret: u32| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            w64(&mut cx, ret, now.as_secs())?;
            w32(&mut cx, ret + 8, now.subsec_nanos())
        },
    )?;
    linker.func_wrap(
        "wasi:cli/stderr@0.2.0",
        "get-stderr",
        |_: Cx<'_>| -> u32 { STDERR },
    )?;
    linker.func_wrap(
        STREAMS_0,
        "[method]output-stream.check-write",
        |mut cx: Cx<'_>, _this: u32, ret: u32| {
            w8(&mut cx, ret, 0)?;
            w64(&mut cx, ret + 8, 65536)
        },
    )?;
    linker.func_wrap(
        STREAMS_0,
        "[method]output-stream.write",
        |mut cx: Cx<'_>,
         _this: u32,
         ptr: u32,
         len: u32,
         ret: u32|
         -> Result<()> {
            let _ = std::io::stderr().write_all(slice(&mut cx, ptr, len)?);
            w8(&mut cx, ret, 0)
        },
    )?;
    linker.func_wrap(
        STREAMS_0,
        "[method]output-stream.blocking-flush",
        |mut cx: Cx<'_>, _this: u32, ret: u32| w8(&mut cx, ret, 0),
    )?;
    Ok(())
}

fn set_part(
    cx: &mut Cx<'_>,
    this: u32,
    change: impl FnOnce(
        &mut Option<String>,
        &mut Option<String>,
        &mut Option<String>,
    ),
) -> u32 {
    match cx.data_mut().table.get_mut(this) {
        Some(Resource::OutgoingRequest {
            scheme,
            authority,
            path,
        }) => {
            change(scheme, authority, path);
            0
        }
        _ => 1,
    }
}

fn has_header(headers: &[u8], name: &[u8]) -> bool {
    headers.split(|byte| *byte == b'\n').any(|line| {
        line.iter()
            .position(|byte| *byte == b':')
            .is_some_and(|colon| line[..colon].eq_ignore_ascii_case(name))
    })
}

async fn entries(cx: &mut Cx<'_>, headers: &[u8], ret: u32) -> Result<()> {
    let lines: Vec<(&[u8], &[u8])> = headers
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let colon = line.iter().position(|byte| *byte == b':')?;
            let value = &line[colon + 1..];
            let start = value
                .iter()
                .position(|byte| *byte != b' ')
                .unwrap_or(value.len());
            Some((&line[..colon], &value[start..]))
        })
        .collect();
    let list = alloc(cx, 4, guest_len(lines.len())? * 16).await?;
    for (index, (name, value)) in lines.iter().enumerate() {
        let name_at = put(cx, &name.to_ascii_lowercase()).await?;
        let value_at = put(cx, value).await?;
        let entry = list + guest_len(index)? * 16;
        w32(cx, entry, name_at)?;
        w32(cx, entry + 4, guest_len(name.len())?)?;
        w32(cx, entry + 8, value_at)?;
        w32(cx, entry + 12, guest_len(value.len())?)?;
    }
    w32(cx, ret, list)?;
    w32(cx, ret + 4, guest_len(lines.len())?)?;
    Ok(())
}

async fn poll(cx: &mut Cx<'_>, list: u32, len: u32, ret: u32) -> Result<()> {
    let handles: Vec<u32> = (0..len)
        .map(|index| r32(cx, list + index * 4))
        .collect::<Result<_>>()?;
    flush_streamed(cx).await?;
    let notify = Arc::clone(&cx.data().notify);
    loop {
        let now = Instant::now();
        let mut deadline: Option<Instant> = None;
        let mut ready = Vec::new();
        for (index, handle) in (0u32..).zip(&handles) {
            let is_ready = match cx.data_mut().table.get_mut(*handle) {
                Some(Resource::Timer(at)) => {
                    let at = *at;
                    deadline =
                        Some(deadline.map_or(at, |current| current.min(at)));
                    at <= now
                }
                Some(Resource::FutureReady(pending)) => pending.is_done(),
                _ => true,
            };
            if is_ready {
                ready.push(index);
            }
        }
        if !ready.is_empty() {
            let count = guest_len(ready.len())?;
            let at = alloc(cx, 4, count * 4).await?;
            for (offset, index) in (0u32..).zip(&ready) {
                w32(cx, at + offset * 4, *index)?;
            }
            w32(cx, ret, at)?;
            w32(cx, ret + 4, count)?;
            return Ok(());
        }
        match deadline {
            Some(deadline) => {
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => {}
                    () = notify.notified() => {}
                }
            }
            None => notify.notified().await,
        }
    }
}
