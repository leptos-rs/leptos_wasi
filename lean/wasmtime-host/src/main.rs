//! Custom Wasmtime host for the lean adapter's core module.
//!
//! Same design as `../wasm2c/host.c`: a per-thread HTTP/1.1 event loop that
//! calls the guest's `wasi:http/incoming-handler#handle` export directly and
//! implements only the `wasi:http` imports the buffered request path uses.
//! The difference is that the guest runs inside Wasmtime, so it keeps the
//! sandbox (bounds-checked memory, traps instead of crashes).

use std::io::{ErrorKind, Read, Write};
use std::net::SocketAddr;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use mio::net::{TcpListener, TcpStream};
use mio::{Events, Interest, Poll, Token};
use socket2::{Domain, Protocol, Socket, Type};
use wasmtime::{
    Caller, Config, Engine, InstanceAllocationStrategy, Linker, Memory, Module,
    OptLevel, PoolingAllocationConfig, Store, TypedFunc,
};

const HTTP: &str = "wasi:http/types@0.2.12";
const STREAMS: &str = "wasi:io/streams@0.2.12";
const STREAMS_0: &str = "wasi:io/streams@0.2.0";
const HANDLE: &str = "wasi:http/incoming-handler@0.2.12#handle";

#[derive(Default)]
struct Host {
    memory: Option<Memory>,
    realloc: Option<TypedFunc<(u32, u32, u32, u32), u32>>,
    method: Vec<u8>,
    target: Vec<u8>,
    headers: Vec<u8>,
    body: Vec<u8>,
    body_read: bool,
    status: u16,
    response_headers: Vec<u8>,
    response_body: Vec<u8>,
}

type Cx<'a> = Caller<'a, Host>;

fn memory<'a>(cx: &'a mut Cx<'_>) -> &'a mut [u8] {
    let memory = cx.data().memory.expect("memory export");
    memory.data_mut(cx)
}

fn w8(cx: &mut Cx<'_>, at: u32, value: u8) {
    memory(cx)[at as usize] = value;
}

fn w32(cx: &mut Cx<'_>, at: u32, value: u32) {
    memory(cx)[at as usize..at as usize + 4]
        .copy_from_slice(&value.to_le_bytes());
}

fn w64(cx: &mut Cx<'_>, at: u32, value: u64) {
    memory(cx)[at as usize..at as usize + 8]
        .copy_from_slice(&value.to_le_bytes());
}

fn r32(cx: &mut Cx<'_>, at: u32) -> u32 {
    let bytes = &memory(cx)[at as usize..at as usize + 4];
    u32::from_le_bytes(bytes.try_into().expect("4 bytes"))
}

fn alloc(cx: &mut Cx<'_>, align: u32, len: u32) -> wasmtime::Result<u32> {
    if len == 0 {
        return Ok(align);
    }
    let realloc = cx.data().realloc.clone().expect("cabi_realloc export");
    realloc.call(cx, (0, 0, align, len))
}

fn put(cx: &mut Cx<'_>, bytes: &[u8]) -> wasmtime::Result<u32> {
    let at = alloc(cx, 1, bytes.len() as u32)?;
    memory(cx)[at as usize..at as usize + bytes.len()].copy_from_slice(bytes);
    Ok(at)
}

/// Writes `result<T, E>` = ok(handle) at `ret`.
fn ok_handle(cx: &mut Cx<'_>, ret: u32, handle: u32) {
    w8(cx, ret, 0);
    w32(cx, ret + 4, handle);
}

fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(
        HTTP,
        "[method]incoming-request.path-with-query",
        |mut cx: Cx<'_>, _this: u32, ret: u32| -> wasmtime::Result<()> {
            let target = std::mem::take(&mut cx.data_mut().target);
            let at = put(&mut cx, &target);
            let len = target.len() as u32;
            cx.data_mut().target = target;
            w8(&mut cx, ret, 1);
            w32(&mut cx, ret + 4, at?);
            w32(&mut cx, ret + 8, len);
            Ok(())
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-request.method",
        |mut cx: Cx<'_>, _this: u32, ret: u32| -> wasmtime::Result<()> {
            const NAMES: [&[u8]; 9] = [
                b"GET", b"HEAD", b"POST", b"PUT", b"DELETE", b"CONNECT",
                b"OPTIONS", b"TRACE", b"PATCH",
            ];
            let method = std::mem::take(&mut cx.data_mut().method);
            let known =
                NAMES.iter().position(|name| *name == method.as_slice());
            let result = match known {
                Some(index) => {
                    w8(&mut cx, ret, index as u8);
                    Ok(())
                }
                None => put(&mut cx, &method).map(|at| {
                    w8(&mut cx, ret, 9);
                    w32(&mut cx, ret + 4, at);
                    w32(&mut cx, ret + 8, method.len() as u32);
                }),
            };
            cx.data_mut().method = method;
            result
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-request.headers",
        |_: Cx<'_>, _this: u32| -> u32 { 2 },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]fields.entries",
        |mut cx: Cx<'_>, _this: u32, ret: u32| -> wasmtime::Result<()> {
            let headers = std::mem::take(&mut cx.data_mut().headers);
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
            let result = (|| -> wasmtime::Result<()> {
                let list = alloc(&mut cx, 4, lines.len() as u32 * 16)?;
                for (index, (name, value)) in lines.iter().enumerate() {
                    let lower = name.to_ascii_lowercase();
                    let name_at = put(&mut cx, &lower)?;
                    let value_at = put(&mut cx, value)?;
                    let entry = list + index as u32 * 16;
                    w32(&mut cx, entry, name_at);
                    w32(&mut cx, entry + 4, name.len() as u32);
                    w32(&mut cx, entry + 8, value_at);
                    w32(&mut cx, entry + 12, value.len() as u32);
                }
                w32(&mut cx, ret, list);
                w32(&mut cx, ret + 4, lines.len() as u32);
                Ok(())
            })();
            drop(lines);
            cx.data_mut().headers = headers;
            result
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-request.consume",
        |mut cx: Cx<'_>, _this: u32, ret: u32| ok_handle(&mut cx, ret, 3),
    )?;
    linker.func_wrap(
        HTTP,
        "[method]incoming-body.stream",
        |mut cx: Cx<'_>, _this: u32, ret: u32| ok_handle(&mut cx, ret, 4),
    )?;
    linker.func_wrap(
        STREAMS,
        "[method]input-stream.blocking-read",
        |mut cx: Cx<'_>,
         _this: u32,
         _len: u64,
         ret: u32|
         -> wasmtime::Result<()> {
            if cx.data().body_read || cx.data().body.is_empty() {
                w8(&mut cx, ret, 1);
                w8(&mut cx, ret + 4, 1); // stream-error::closed
                return Ok(());
            }
            cx.data_mut().body_read = true;
            let body = std::mem::take(&mut cx.data_mut().body);
            let at = put(&mut cx, &body);
            let len = body.len() as u32;
            cx.data_mut().body = body;
            w8(&mut cx, ret, 0);
            w32(&mut cx, ret + 4, at?);
            w32(&mut cx, ret + 8, len);
            Ok(())
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[static]fields.from-list",
        |mut cx: Cx<'_>, list: u32, len: u32, ret: u32| {
            let mut out = std::mem::take(&mut cx.data_mut().response_headers);
            out.clear();
            for index in 0..len {
                let entry = list + index * 16;
                let (name, name_len) =
                    (r32(&mut cx, entry), r32(&mut cx, entry + 4));
                let (value, value_len) =
                    (r32(&mut cx, entry + 8), r32(&mut cx, entry + 12));
                let mem = memory(&mut cx);
                out.extend_from_slice(
                    &mem[name as usize..(name + name_len) as usize],
                );
                out.extend_from_slice(b": ");
                out.extend_from_slice(
                    &mem[value as usize..(value + value_len) as usize],
                );
                out.extend_from_slice(b"\r\n");
            }
            cx.data_mut().response_headers = out;
            ok_handle(&mut cx, ret, 5);
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[constructor]outgoing-response",
        |mut cx: Cx<'_>, _fields: u32| -> u32 {
            cx.data_mut().status = 200;
            6
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-response.set-status-code",
        |mut cx: Cx<'_>, _this: u32, code: u32| -> u32 {
            cx.data_mut().status = code as u16;
            0
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-response.body",
        |mut cx: Cx<'_>, _this: u32, ret: u32| ok_handle(&mut cx, ret, 7),
    )?;
    linker.func_wrap(
        HTTP,
        "[method]outgoing-body.write",
        |mut cx: Cx<'_>, _this: u32, ret: u32| ok_handle(&mut cx, ret, 8),
    )?;
    linker.func_wrap(
        HTTP,
        "[static]response-outparam.set",
        |_: Cx<'_>,
         _: u32,
         _: u32,
         _: u32,
         _: u32,
         _: u64,
         _: u32,
         _: u32,
         _: u32,
         _: u32| {},
    )?;
    linker.func_wrap(
        STREAMS,
        "[method]output-stream.blocking-write-and-flush",
        |mut cx: Cx<'_>, _this: u32, ptr: u32, len: u32, ret: u32| {
            let memory = cx.data().memory.expect("memory export");
            let (mem, host) = memory.data_and_store_mut(&mut cx);
            host.response_body
                .extend_from_slice(&mem[ptr as usize..(ptr + len) as usize]);
            w8(&mut cx, ret, 0);
        },
    )?;
    linker.func_wrap(
        HTTP,
        "[static]outgoing-body.finish",
        |mut cx: Cx<'_>, _body: u32, _has: u32, _trailers: u32, ret: u32| {
            w8(&mut cx, ret, 0)
        },
    )?;
    for (module, name) in [
        (HTTP, "[resource-drop]fields"),
        (HTTP, "[resource-drop]incoming-body"),
        (HTTP, "[resource-drop]incoming-request"),
        (HTTP, "[resource-drop]outgoing-body"),
        (HTTP, "[resource-drop]outgoing-response"),
        (HTTP, "[resource-drop]response-outparam"),
        (STREAMS, "[resource-drop]input-stream"),
        (STREAMS, "[resource-drop]output-stream"),
        (STREAMS_0, "[resource-drop]output-stream"),
        ("wasi:io/poll@0.2.12", "[resource-drop]pollable"),
        ("wasi:io/error@0.2.12", "[resource-drop]error"),
    ] {
        linker.func_wrap(module, name, |_: Cx<'_>, _handle: u32| {})?;
    }
    linker.func_wrap(
        "wasi:random/insecure-seed@0.2.12",
        "insecure-seed",
        |mut cx: Cx<'_>, ret: u32| {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_nanos() as u64);
            w64(&mut cx, ret, nanos ^ 0x9e37_79b9_7f4a_7c15);
            w64(&mut cx, ret + 8, 0xc2b2_ae3d_27d4_eb4f);
        },
    )?;
    linker.func_wrap(
        "wasi:cli/environment@0.2.0",
        "get-environment",
        |mut cx: Cx<'_>, ret: u32| {
            w32(&mut cx, ret, 4);
            w32(&mut cx, ret + 4, 0);
        },
    )?;
    let started = Instant::now();
    linker.func_wrap(
        "wasi:clocks/monotonic-clock@0.2.0",
        "now",
        move |_: Cx<'_>| -> u64 { started.elapsed().as_nanos() as u64 },
    )?;
    linker.func_wrap(
        "wasi:clocks/wall-clock@0.2.0",
        "now",
        |mut cx: Cx<'_>, ret: u32| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            w64(&mut cx, ret, now.as_secs());
            w32(&mut cx, ret + 8, now.subsec_nanos());
        },
    )?;
    linker.func_wrap(
        "wasi:cli/stderr@0.2.0",
        "get-stderr",
        |_: Cx<'_>| -> u32 { 9 },
    )?;
    linker.func_wrap(
        STREAMS_0,
        "[method]output-stream.check-write",
        |mut cx: Cx<'_>, _this: u32, ret: u32| {
            w8(&mut cx, ret, 0);
            w64(&mut cx, ret + 8, 65536);
        },
    )?;
    linker.func_wrap(
        STREAMS_0,
        "[method]output-stream.write",
        |mut cx: Cx<'_>, _this: u32, ptr: u32, len: u32, ret: u32| {
            let bytes = &memory(&mut cx)[ptr as usize..(ptr + len) as usize];
            let _ = std::io::stderr().write_all(bytes);
            w8(&mut cx, ret, 0);
        },
    )?;
    linker.func_wrap(
        STREAMS_0,
        "[method]output-stream.blocking-flush",
        |mut cx: Cx<'_>, _this: u32, ret: u32| w8(&mut cx, ret, 0),
    )?;
    Ok(())
}

struct Guest {
    store: Store<Host>,
    handle: TypedFunc<(u32, u32), ()>,
}

impl Guest {
    fn new(engine: &Engine, pre: &wasmtime::InstancePre<Host>) -> Result<Self> {
        let mut store = Store::new(engine, Host::default());
        let instance = pre.instantiate(&mut store)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .context("memory export")?;
        let realloc = instance.get_typed_func(&mut store, "cabi_realloc")?;
        let handle = instance.get_typed_func(&mut store, HANDLE)?;
        let host = store.data_mut();
        host.memory = Some(memory);
        host.realloc = Some(realloc);
        Ok(Self { store, handle })
    }
}

struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        302 => "Found",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

/// Handles one request at the front of `buf`; returns the bytes consumed, or
/// `None` when the request is not complete yet.
fn serve(
    guest: Option<&mut Guest>,
    buf: &[u8],
    out: &mut Vec<u8>,
) -> Option<usize> {
    let end = find(buf, b"\r\n\r\n")?;
    let head = &buf[..end + 2];
    let line_end = find(head, b"\r\n")?;
    let mut parts = head[..line_end].splitn(3, |byte| *byte == b' ');
    let (method, target) = (parts.next()?, parts.next()?);
    let headers = &head[line_end + 2..];
    let body_len = headers
        .split(|byte| *byte == b'\n')
        .find_map(|line| {
            let line = std::str::from_utf8(line).ok()?.trim_end();
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let total = end + 4 + body_len;
    if buf.len() < total {
        return None;
    }
    let Some(guest) = guest else {
        out.extend_from_slice(
            b"HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: 13\r\n\r\nHello, World!",
        );
        return Some(total);
    };
    let host = guest.store.data_mut();
    host.method.clear();
    host.method.extend_from_slice(method);
    host.target.clear();
    host.target.extend_from_slice(target);
    host.headers.clear();
    host.headers.extend_from_slice(headers);
    host.body.clear();
    host.body.extend_from_slice(&buf[end + 4..total]);
    host.body_read = false;
    host.status = 500;
    host.response_headers.clear();
    host.response_body.clear();
    if let Err(error) = guest.handle.call(&mut guest.store, (1, 10)) {
        eprintln!("guest trapped: {error:?}");
        std::process::exit(1);
    }
    let host = guest.store.data();
    let _ = write!(out, "HTTP/1.1 {} {}\r\n", host.status, reason(host.status));
    out.extend_from_slice(&host.response_headers);
    let _ = write!(out, "content-length: {}\r\n\r\n", host.response_body.len());
    out.extend_from_slice(&host.response_body);
    Some(total)
}

fn listener(addr: SocketAddr) -> Result<TcpListener> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    Ok(TcpListener::from_std(socket.into()))
}

fn worker(addr: SocketAddr, mut guest: Option<Guest>) -> Result<()> {
    const LISTENER: Token = Token(usize::MAX);
    let mut poll = Poll::new()?;
    let mut events = Events::with_capacity(256);
    let mut listener = listener(addr)?;
    poll.registry()
        .register(&mut listener, LISTENER, Interest::READABLE)?;
    let mut conns: Vec<Option<Conn>> = Vec::new();
    let mut free: Vec<usize> = Vec::new();
    let mut out = Vec::with_capacity(64 * 1024);
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        poll.poll(&mut events, None)?;
        for event in &events {
            if event.token() == LISTENER {
                while let Ok((mut stream, _)) = listener.accept() {
                    stream.set_nodelay(true)?;
                    let slot = free.pop().unwrap_or_else(|| {
                        conns.push(None);
                        conns.len() - 1
                    });
                    poll.registry().register(
                        &mut stream,
                        Token(slot),
                        Interest::READABLE,
                    )?;
                    conns[slot] = Some(Conn {
                        stream,
                        buf: Vec::with_capacity(8192),
                    });
                }
                continue;
            }
            let slot = event.token().0;
            let Some(conn) = conns[slot].as_mut() else {
                continue;
            };
            let mut closed = false;
            loop {
                match conn.stream.read(&mut chunk) {
                    Ok(0) => {
                        closed = true;
                        break;
                    }
                    Ok(n) => conn.buf.extend_from_slice(&chunk[..n]),
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        break;
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => {
                        closed = true;
                        break;
                    }
                }
            }
            out.clear();
            let mut start = 0;
            while let Some(used) =
                serve(guest.as_mut(), &conn.buf[start..], &mut out)
            {
                start += used;
            }
            conn.buf.drain(..start);
            if !out.is_empty() && write_all(&mut conn.stream, &out).is_err() {
                closed = true;
            }
            if closed {
                let mut conn = conns[slot].take().expect("open connection");
                let _ = poll.registry().deregister(&mut conn.stream);
                free.push(slot);
            }
        }
    }
}

fn write_all(stream: &mut TcpStream, mut bytes: &[u8]) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match stream.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut addr: SocketAddr = "127.0.0.1:8080".parse()?;
    let mut threads = 4;
    let mut module_path = None;
    let mut pooling = false;
    let mut static_mode = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--addr" => addr = args.next().context("--addr value")?.parse()?,
            "--threads" => {
                threads = args.next().context("--threads value")?.parse()?
            }
            "--pooling" => pooling = true,
            "--static" => static_mode = true,
            path if module_path.is_none() => {
                module_path = Some(path.to_owned())
            }
            other => bail!("unexpected argument {other}"),
        }
    }
    let mut config = Config::new();
    config.cranelift_opt_level(OptLevel::Speed);
    if pooling {
        config.allocation_strategy(InstanceAllocationStrategy::Pooling(
            PoolingAllocationConfig::default(),
        ));
    }
    let engine = Engine::new(&config)?;
    let pre = if static_mode {
        None
    } else {
        let path = module_path
            .context("usage: lean-wasmtime-host [options] <core.wasm>")?;
        let module = Module::from_file(&engine, &path)?;
        let mut linker = Linker::new(&engine);
        link(&mut linker)?;
        linker.define_unknown_imports_as_traps(&module)?;
        Some(linker.instantiate_pre(&module)?)
    };
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let engine = engine.clone();
            let pre = pre.clone();
            std::thread::spawn(move || -> Result<()> {
                let guest =
                    pre.map(|pre| Guest::new(&engine, &pre)).transpose()?;
                worker(addr, guest)
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("worker thread")?;
    }
    Ok(())
}
