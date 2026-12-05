//! Custom Wasmtime host for the lean adapter's core module.
//!
//! Each worker thread runs a single-threaded tokio runtime with its own
//! `SO_REUSEPORT` listener and its own pool of guest instances. A request
//! borrows an idle instance (or creates one), calls the guest's
//! `wasi:http/incoming-handler#handle` export directly and returns the
//! instance to the pool. A request that waits on host I/O suspends only
//! its own instance; other requests on the thread keep running.

mod assets;
mod imports;
mod mailbox;

use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use assets::Assets;
use imports::{
    Framing, Host, INCOMING_REQUEST, RESPONSE_OUTPARAM, write_chunk,
};
use mailbox::Mailbox;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::Semaphore;
use wasmtime::{
    Config, Engine, InstanceAllocationStrategy, InstancePre, Linker, Module,
    OptLevel, PoolingAllocationConfig, Store, StoreLimitsBuilder, TypedFunc,
};

const HANDLE: &str = "wasi:http/incoming-handler@0.2.12#handle";
const EPOCH_TICK: Duration = Duration::from_millis(10);
const MAX_HEAD: usize = 64 * 1024;

#[derive(Clone)]
struct Options {
    addr: SocketAddr,
    threads: usize,
    instances_per_thread: usize,
    max_reuse: u64,
    max_memory: usize,
    max_body: usize,
    timeout: Duration,
    read_timeout: Duration,
    idle_timeout: Option<Duration>,
    pooling: bool,
    epoch: bool,
    epoch_paths: Vec<String>,
    static_mode: bool,
    assets: Vec<String>,
    assets_cache_control: Option<String>,
    module: Option<String>,
}

impl Options {
    fn parse() -> Result<Self> {
        Self::parse_from(std::env::args().skip(1).collect())
    }

    fn parse_from(args: Vec<String>) -> Result<Self> {
        let mut options = Self {
            addr: "127.0.0.1:8080".parse()?,
            threads: 4,
            instances_per_thread: 64,
            max_reuse: 20_000,
            max_memory: 256 << 20,
            max_body: 16 << 20,
            timeout: Duration::from_secs(30),
            read_timeout: Duration::from_secs(10),
            idle_timeout: Some(Duration::from_secs(60)),
            pooling: true,
            epoch: true,
            epoch_paths: Vec::new(),
            static_mode: false,
            assets: Vec::new(),
            assets_cache_control: None,
            module: None,
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value =
                || args.next().with_context(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--addr" => options.addr = value()?.parse()?,
                "--threads" => options.threads = value()?.parse()?,
                "--instances-per-thread" => {
                    options.instances_per_thread = value()?.parse()?;
                }
                "--max-instance-reuse-count" => {
                    options.max_reuse = value()?.parse()?;
                }
                "--max-memory-mib" => {
                    options.max_memory = value()?.parse::<usize>()? << 20;
                }
                "--max-body-mib" => {
                    options.max_body = value()?.parse::<usize>()? << 20;
                }
                "--timeout-ms" => {
                    options.timeout = Duration::from_millis(value()?.parse()?);
                }
                "--read-timeout-ms" => {
                    options.read_timeout =
                        Duration::from_millis(value()?.parse()?);
                }
                "--idle-timeout-ms" => {
                    let ms: u64 = value()?.parse()?;
                    options.idle_timeout =
                        (ms > 0).then(|| Duration::from_millis(ms));
                }
                "--no-pooling" => options.pooling = false,
                "--no-epoch" => options.epoch = false,
                "--epoch-path" => {
                    let path = value()?;
                    if !path.starts_with('/') {
                        bail!("--epoch-path {path}: must start with /");
                    }
                    options.epoch_paths.push(path.trim_end_matches('/').into());
                }
                "--static" => options.static_mode = true,
                "--assets" => options.assets.push(value()?),
                "--assets-cache-control" => {
                    options.assets_cache_control = Some(value()?);
                }
                path if options.module.is_none() && !path.starts_with("--") => {
                    options.module = Some(path.to_owned());
                }
                other => bail!("unexpected argument {other}"),
            }
        }
        if !options.epoch && !options.epoch_paths.is_empty() {
            bail!("--no-epoch and --epoch-path exclude each other");
        }
        Ok(options)
    }

    /// Whether requests for `target` run on the engine with epoch
    /// interruption.
    fn epoch_for(&self, target: &[u8]) -> bool {
        if self.epoch_paths.is_empty() {
            return self.epoch;
        }
        let end = target
            .iter()
            .position(|b| *b == b'?')
            .unwrap_or(target.len());
        let path = &target[..end];
        self.epoch_paths.iter().any(|prefix| {
            let prefix = prefix.as_bytes();
            path.starts_with(prefix)
                && matches!(path.get(prefix.len()), None | Some(b'/'))
        })
    }
}

struct Guest {
    store: Store<Host>,
    handle: TypedFunc<(u32, u32), ()>,
    mailbox: Option<Mailbox>,
    uses: u64,
}

/// One compiled module and its idle instances.
struct Lane {
    engine: Engine,
    pre: Option<InstancePre<Host>>,
    epoch: bool,
    idle: RefCell<Vec<Guest>>,
}

/// One worker thread's guests: one lane, or with `--epoch-path` a lane
/// without epoch checks and one with them.
struct Pool {
    lanes: Vec<Lane>,
    options: Options,
    assets: Assets,
    client: reqwest::Client,
    slots: Semaphore,
}

impl Pool {
    fn lane(&self, target: &[u8]) -> &Lane {
        let wanted = self.options.epoch_for(target);
        self.lanes
            .iter()
            .find(|lane| lane.epoch == wanted)
            .unwrap_or(&self.lanes[0])
    }

    async fn instantiate(
        &self,
        lane: &Lane,
        pre: &InstancePre<Host>,
    ) -> Result<Guest> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.options.max_memory)
            .build();
        let mut store =
            Store::new(&lane.engine, Host::new(limits, self.client.clone()));
        store.limiter(|host| &mut host.limits);
        #[cfg(feature = "count-calls")]
        store.call_hook(|mut cx, hook| {
            if matches!(hook, wasmtime::CallHook::CallingHost) {
                cx.data_mut().calls += 1;
            }
            Ok(())
        });
        if lane.epoch {
            store.epoch_deadline_trap();
            store.set_epoch_deadline(u64::MAX / 2);
        }
        let instance = pre.instantiate_async(&mut store).await?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .context("memory export")?;
        let realloc = instance.get_typed_func(&mut store, "cabi_realloc")?;
        let handle = instance.get_typed_func(&mut store, HANDLE)?;
        let mailbox = Mailbox::find(&instance, &mut store, memory).await?;
        let host = store.data_mut();
        host.memory = Some(memory);
        host.realloc = Some(realloc);
        Ok(Guest {
            store,
            handle,
            mailbox,
            uses: 0,
        })
    }

    /// Runs one request and writes its response. Returns the writer when
    /// the connection can be kept open.
    #[expect(
        clippy::too_many_lines,
        reason = "one request's lifecycle: checkout, call, timeout, recycle"
    )]
    async fn serve(
        &self,
        request: &Request<'_>,
        mut writer: OwnedWriteHalf,
        out: &mut Vec<u8>,
    ) -> Option<OwnedWriteHalf> {
        out.clear();
        if !self.assets.is_empty()
            && self.assets.respond(
                request.method,
                request.target,
                request.headers,
                out,
            )
        {
            writer.write_all(out).await.ok()?;
            return Some(writer);
        }
        let lane = self.lane(request.target);
        let Some(pre) = &lane.pre else {
            out.extend_from_slice(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: 13\r\n\r\nHello, World!",
            );
            writer.write_all(out).await.ok()?;
            return Some(writer);
        };
        let _slot = self.slots.acquire().await.ok()?;
        let idle = lane.idle.borrow_mut().pop();
        let mut guest = match idle {
            Some(guest) => guest,
            None => match self.instantiate(lane, pre).await {
                Ok(guest) => guest,
                Err(error) => {
                    eprintln!("instantiation failed: {error:?}");
                    return simple(writer, out, 503, "instance unavailable")
                        .await;
                }
            },
        };
        let host = guest.store.data_mut();
        host.method.clear();
        host.method.extend_from_slice(request.method);
        host.body_read = false;
        host.responded = false;
        host.status = 500;
        host.streaming = false;
        host.response_headers.clear();
        host.declared_length = None;
        host.response_body.clear();
        host.writer = Some(writer);
        host.target_at = None;
        #[cfg(feature = "count-calls")]
        {
            host.calls = 0;
        }
        let placed = guest
            .mailbox
            .map(|mailbox| {
                let Some(memory) = guest.store.data().memory else {
                    return mailbox::Placed::default();
                };
                mailbox.put_request(
                    memory.data_mut(&mut guest.store),
                    request.method,
                    request.target,
                    request.headers,
                    request.body,
                )
            })
            .unwrap_or_default();
        if !placed.direct || !placed.headers || !placed.body {
            let host = guest.store.data_mut();
            if !placed.direct {
                host.target.clear();
                host.target.extend_from_slice(request.target);
            }
            if !placed.headers {
                host.headers.clear();
                host.headers.extend_from_slice(request.headers);
            }
            if !placed.body {
                host.body.clear();
                host.body.extend_from_slice(request.body);
            }
        }
        if !placed.direct
            && let Err(error) = preload_target(&mut guest.store).await
        {
            eprintln!("guest trapped: {error:?}");
            let writer = guest.store.data_mut().writer.take()?;
            return simple(writer, out, 500, "guest trapped").await;
        }
        let ticks = u64::try_from(
            self.options.timeout.as_millis() / EPOCH_TICK.as_millis(),
        )
        .unwrap_or(u64::MAX)
        .max(1);
        if lane.epoch {
            guest.store.set_epoch_deadline(ticks);
        }
        let outcome = {
            let started = tokio::time::Instant::now();
            let mut call = std::pin::pin!(guest.handle.call_async(
                &mut guest.store,
                (INCOMING_REQUEST, RESPONSE_OUTPARAM),
            ));
            let mut cx =
                std::task::Context::from_waker(std::task::Waker::noop());
            match std::future::Future::poll(call.as_mut(), &mut cx) {
                std::task::Poll::Ready(result) => Ok(result),
                std::task::Poll::Pending => {
                    let remaining =
                        self.options.timeout.saturating_sub(started.elapsed());
                    tokio::time::timeout(remaining, call).await
                }
            }
        };
        if lane.epoch {
            guest.store.set_epoch_deadline(u64::MAX / 2);
        }
        let mut direct_reply = false;
        let outcome = match (outcome, guest.mailbox) {
            (Ok(Ok(())), Some(mailbox)) => {
                match write_reply(
                    &mut guest.store,
                    mailbox,
                    request.method,
                    out,
                ) {
                    Ok(written) => {
                        direct_reply = written;
                        Ok(Ok(()))
                    }
                    Err(error) => Ok(Err(error)),
                }
            }
            (outcome, _) => outcome,
        };
        let host = guest.store.data_mut();
        #[cfg(feature = "count-calls")]
        eprintln!(
            "host-calls {} {} {}",
            String::from_utf8_lossy(&host.method),
            String::from_utf8_lossy(request.target),
            host.calls
        );
        let mut writer = host.writer.take()?;
        let failure = match outcome {
            Ok(Ok(())) if direct_reply || host.responded => None,
            Ok(Ok(())) => Some((500, "guest returned no response")),
            // The epoch deadline is the same `timeout`, spent on the CPU.
            Ok(Err(error))
                if error.downcast_ref::<wasmtime::Trap>()
                    == Some(&wasmtime::Trap::Interrupt) =>
            {
                Some((504, "request timed out"))
            }
            Ok(Err(error)) => {
                eprintln!("guest trapped: {error:?}");
                Some((500, "guest trapped"))
            }
            Err(_) => Some((504, "request timed out")),
        };
        if let Some((status, message)) = failure {
            // The instance may be mid-call or corrupt: never reuse it.
            let streaming = host.streaming;
            drop(guest);
            if streaming {
                return None;
            }
            return simple(writer, out, status, message).await;
        }
        if !direct_reply {
            if host.streaming {
                // A `HEAD` head was sent without `transfer-encoding`.
                if host.method != b"HEAD" {
                    write_chunk(out, &host.response_body);
                    out.extend_from_slice(b"0\r\n\r\n");
                }
            } else {
                host.write_head(out, Framing::Length);
                out.extend_from_slice(&host.response_body);
            }
        }
        guest.uses += 1;
        if guest.uses < self.options.max_reuse {
            guest.store.data_mut().table.clear();
            lane.idle.borrow_mut().push(guest);
        }
        writer.write_all(out).await.ok()?;
        Some(writer)
    }
}

async fn simple(
    mut writer: OwnedWriteHalf,
    out: &mut Vec<u8>,
    status: u16,
    message: &str,
) -> Option<OwnedWriteHalf> {
    use std::io::Write;
    out.clear();
    let _ = write!(
        out,
        "HTTP/1.1 {status} {}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\n\r\n{message}",
        imports::reason(status),
        message.len()
    );
    writer.write_all(out).await.ok()?;
    (status < 500 || status == 503 || status == 504).then_some(writer)
}

struct Request<'a> {
    method: &'a [u8],
    target: &'a [u8],
    headers: &'a [u8],
    body: &'a [u8],
}

enum Parsed<'a> {
    Incomplete,
    Invalid(u16),
    Ready(Request<'a>, usize),
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn parse(buf: &[u8], max_body: usize) -> Parsed<'_> {
    let Some(end) = find(buf, b"\r\n\r\n") else {
        return if buf.len() > MAX_HEAD {
            Parsed::Invalid(431)
        } else {
            Parsed::Incomplete
        };
    };
    let head = &buf[..end + 2];
    let Some(line_end) = find(head, b"\r\n") else {
        return Parsed::Invalid(400);
    };
    let mut parts = head[..line_end].splitn(3, |byte| *byte == b' ');
    let (Some(method), Some(target), Some(_version)) =
        (parts.next(), parts.next(), parts.next())
    else {
        return Parsed::Invalid(400);
    };
    let headers = &head[line_end + 2..];
    let mut body_len = None;
    for line in headers.split(|byte| *byte == b'\n') {
        let Some(&first) = line.first() else {
            continue;
        };
        if !matches!(first | 0x20, b'c' | b't') {
            continue;
        }
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        let name = &line[..colon];
        if name.eq_ignore_ascii_case(b"content-length") {
            let Ok(value) = std::str::from_utf8(&line[colon + 1..]) else {
                return Parsed::Invalid(400);
            };
            // Two different lengths could be read two ways; refuse them.
            match value.trim().parse::<usize>() {
                Ok(len) if body_len.is_none_or(|seen| seen == len) => {
                    body_len = Some(len);
                }
                _ => return Parsed::Invalid(400),
            }
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            return Parsed::Invalid(411);
        }
    }
    let body_len = body_len.unwrap_or(0);
    if body_len > max_body {
        return Parsed::Invalid(413);
    }
    let total = end + 4 + body_len;
    if buf.len() < total {
        return Parsed::Incomplete;
    }
    let request = Request {
        method,
        target,
        headers,
        body: &buf[end + 4..total],
    };
    Parsed::Ready(request, total)
}

/// One timer per connection, moved only when it is off by more than a
/// tenth of the limit (at most 1 s): a fresh timer per read costs about 3%
/// of single-thread throughput.
struct Deadline {
    sleep: std::pin::Pin<Box<tokio::time::Sleep>>,
    at: tokio::time::Instant,
}

impl Deadline {
    fn new() -> Self {
        let at = tokio::time::Instant::now() + Duration::from_hours(24);
        Self {
            sleep: Box::pin(tokio::time::sleep_until(at)),
            at,
        }
    }

    /// About `limit` from now, give or take the slack.
    fn arm(&mut self, limit: Duration) {
        let now = tokio::time::Instant::now();
        let slack = (limit / 10).min(Duration::from_secs(1));
        let left = self.at.saturating_duration_since(now);
        if left > limit || left + slack < limit {
            self.reset(now + limit);
        }
    }

    /// Exactly `limit` from now.
    fn set(&mut self, limit: Duration) {
        self.reset(tokio::time::Instant::now() + limit);
    }

    fn reset(&mut self, at: tokio::time::Instant) {
        self.at = at;
        self.sleep.as_mut().reset(at);
    }
}

async fn connection(pool: Rc<Pool>, stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let (mut reader, writer) = stream.into_split();
    let mut writer = Some(writer);
    let mut buf = Vec::with_capacity(8192);
    let mut out = Vec::with_capacity(8192);
    let mut deadline = Deadline::new();
    let mut started = false;
    loop {
        let mut start = 0;
        loop {
            match parse(&buf[start..], pool.options.max_body) {
                Parsed::Incomplete => break,
                Parsed::Invalid(status) => {
                    if let Some(writer) = writer.take() {
                        simple(
                            writer,
                            &mut out,
                            status,
                            imports::reason(status),
                        )
                        .await;
                    }
                    return;
                }
                Parsed::Ready(request, used) => {
                    let Some(current) = writer.take() else {
                        return;
                    };
                    writer = pool.serve(&request, current, &mut out).await;
                    if writer.is_none() {
                        return;
                    }
                    start += used;
                }
            }
        }
        buf.drain(..start);
        if buf.capacity() - buf.len() < 4096 {
            buf.reserve(8192);
        }
        // A started request must arrive in full within `read_timeout` of
        // its first bytes; between requests a connection may idle for
        // `idle_timeout`.
        let armed = if buf.is_empty() {
            started = false;
            pool.options
                .idle_timeout
                .map(|limit| deadline.arm(limit))
                .is_some()
        } else {
            if !started {
                started = true;
                deadline.set(pool.options.read_timeout);
            }
            true
        };
        let read = if armed {
            tokio::select! {
                biased;
                read = reader.read_buf(&mut buf) => read,
                () = &mut deadline.sleep => {
                    if !buf.is_empty()
                        && let Some(writer) = writer.take()
                    {
                        simple(writer, &mut out, 408, imports::reason(408))
                            .await;
                    }
                    return;
                }
            }
        } else {
            reader.read_buf(&mut buf).await
        };
        match read {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// Writes a reply the guest left in its mailbox directly into `out`.
fn write_reply(
    store: &mut Store<Host>,
    mailbox: Mailbox,
    method: &[u8],
    out: &mut Vec<u8>,
) -> wasmtime::Result<bool> {
    let Some(memory) = store.data().memory else {
        return Ok(false);
    };
    let data = memory.data_mut(store);
    mailbox.write_reply(data, method, out)
}

async fn preload_target(store: &mut Store<Host>) -> Result<()> {
    let len = imports::guest_len(store.data().target.len())?;
    let (Some(realloc), Some(memory)) =
        (store.data().realloc.clone(), store.data().memory)
    else {
        return Ok(());
    };
    if len == 0 {
        return Ok(());
    }
    let at = realloc.call_async(&mut *store, (0, 0, 1, len)).await?;
    let (data, host) = memory.data_and_store_mut(&mut *store);
    data.get_mut(imports::addr(at)..imports::addr(at) + imports::addr(len))
        .context("guest pointer out of bounds")?
        .copy_from_slice(&host.target);
    host.target_at = Some(at);
    Ok(())
}

fn listener(addr: SocketAddr) -> Result<std::net::TcpListener> {
    let socket = Socket::new(
        Domain::for_address(addr),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    Ok(socket.into())
}

fn worker(
    lanes: Vec<(Engine, Option<InstancePre<Host>>, bool)>,
    options: Options,
    assets: Assets,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async move {
        let listener =
            tokio::net::TcpListener::from_std(listener(options.addr)?)?;
        let client = reqwest::Client::builder()
            .timeout(options.timeout)
            .build()?;
        let lanes = lanes
            .into_iter()
            .map(|(engine, pre, epoch)| Lane {
                engine,
                pre,
                epoch,
                idle: RefCell::new(Vec::new()),
            })
            .collect();
        let pool = Rc::new(Pool {
            lanes,
            slots: Semaphore::new(options.instances_per_thread),
            options,
            assets,
            client,
        });
        loop {
            let (stream, _) = listener.accept().await?;
            tokio::task::spawn_local(connection(Rc::clone(&pool), stream));
        }
    })
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "mirrors `Config::epoch_interruption(bool)`"
)]
fn engine(options: &Options, epoch: bool) -> Result<Engine> {
    let instances =
        u32::try_from(options.threads * options.instances_per_thread)
            .context("too many instances")?;
    let mut config = Config::new();
    config.cranelift_opt_level(OptLevel::Speed);
    config.epoch_interruption(epoch);
    if options.pooling {
        let mut pooling = PoolingAllocationConfig::default();
        pooling
            .total_core_instances(instances)
            .total_memories(instances)
            .total_tables(instances)
            // One stack for the request plus one for nested `cabi_realloc`.
            .total_stacks(2 * instances)
            .max_memory_size(options.max_memory);
        config
            .allocation_strategy(InstanceAllocationStrategy::Pooling(pooling));
    }
    Ok(Engine::new(&config)?)
}

fn main() -> Result<()> {
    let options = Options::parse()?;
    let epochs: &[bool] = if !options.epoch_paths.is_empty() {
        &[false, true]
    } else if options.epoch {
        &[true]
    } else {
        &[false]
    };
    let mut lanes = Vec::new();
    for &epoch in epochs {
        let engine = engine(&options, epoch)?;
        let pre = match (&options.module, options.static_mode) {
            (_, true) => None,
            (Some(path), false) => {
                let module = Module::from_file(&engine, path)?;
                let mut linker = Linker::new(&engine);
                imports::link(&mut linker)?;
                linker.define_unknown_imports_as_traps(&module)?;
                Some(linker.instantiate_pre(&module)?)
            }
            (None, false) => {
                bail!("usage: lean-wasmtime-host [options] <core.wasm>")
            }
        };
        if epoch {
            let ticker = engine.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(EPOCH_TICK);
                    ticker.increment_epoch();
                }
            });
        }
        lanes.push((engine, pre, epoch));
    }
    let assets =
        Assets::load(&options.assets, options.assets_cache_control.clone())?;
    let options = Arc::new(options);
    let workers: Vec<_> = (0..options.threads)
        .map(|_| {
            let (lanes, options, assets) =
                (lanes.clone(), (*options).clone(), assets.clone());
            std::thread::spawn(move || worker(lanes, options, assets))
        })
        .collect();
    for worker in workers {
        worker.join().expect("worker thread")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(raw: &[u8]) -> Option<u16> {
        match parse(raw, 1024) {
            Parsed::Invalid(status) => Some(status),
            Parsed::Incomplete | Parsed::Ready(..) => None,
        }
    }

    #[test]
    fn epoch_paths_match_whole_segments() {
        let mut options = Options::parse_from(Vec::new()).unwrap();
        assert!(options.epoch_for(b"/anything"));
        options.epoch_paths = vec!["/api".into()];
        assert!(options.epoch_for(b"/api"));
        assert!(options.epoch_for(b"/api/add?x=1"));
        assert!(options.epoch_for(b"/api?x=1"));
        assert!(!options.epoch_for(b"/apiary"));
        assert!(!options.epoch_for(b"/"));
    }

    #[test]
    fn parses_a_request_with_a_body() {
        let raw = b"POST /a HTTP/1.1\r\ncontent-length: 2\r\n\r\nhiGET";
        let Parsed::Ready(request, used) = parse(raw, 1024) else {
            panic!("not ready");
        };
        assert_eq!(
            (request.method, request.target),
            (&b"POST"[..], &b"/a"[..])
        );
        assert_eq!((request.body, used), (&b"hi"[..], raw.len() - 3));
    }

    #[test]
    fn refuses_ambiguous_or_oversized_requests() {
        let twice = b"POST / HTTP/1.1\r\ncontent-length: 1\r\ncontent-length: 2\r\n\r\n";
        assert_eq!(status(twice), Some(400));
        let same = b"POST / HTTP/1.1\r\ncontent-length: 1\r\ncontent-length: 1\r\n\r\nx";
        assert_eq!(status(same), None);
        assert_eq!(
            status(b"POST / HTTP/1.1\r\ncontent-length: x\r\n\r\n"),
            Some(400)
        );
        assert_eq!(
            status(b"POST / HTTP/1.1\r\ncontent-length: 2000\r\n\r\n"),
            Some(413)
        );
        assert_eq!(
            status(b"POST / HTTP/1.1\r\ntransfer-encoding: chunked\r\n\r\n"),
            Some(411)
        );
        assert_eq!(status(b"GARBAGE\r\n\r\n"), Some(400));
        assert_eq!(status(&vec![b'a'; MAX_HEAD + 1]), Some(431));
    }
}
