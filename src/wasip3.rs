//! WASI Preview 3 (`wasi:http/handler@0.3`) adapter for Spin 4.x, `SpinKube`,
//! and Wasmtime P3 hosts with instance reuse and concurrent requests per
//! instance.
//!
//! Because `WASIp3` hosts multiplex concurrent requests inside one Wasm instance
//! across `.await` points, per-request headers and [`crate::ResponseOptions`]
//! overrides live on the request's reactive [`Owner`] rather than in
//! `thread_local!` state.

use crate::{
    App, Body, BodyPolicy, HTML, Mode, Refused, Reply, Rewrite, Scope,
    WorkerOverrides, forms, internal_error, page_body, refusal,
    request::{self, LazyWorkerHeaders, WorkerRequestHeaders},
};
use axum::body::Body as AxumBody;
use bytes::Bytes;
use futures::{Stream, StreamExt};
use http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header,
};
use leptos::prelude::*;
use leptos_router::location::RequestUrl;
use std::{
    future::{Future, ready},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use wasip3::http::types::{
    ErrorCode, Fields, Headers, Method as P3Method, Request as P3Request,
    Response as P3Response,
};

#[cfg(target_arch = "wasm32")]
std::thread_local! {
    static SYNC_QUEUE: std::cell::RefCell<
        Option<std::collections::VecDeque<any_spawner::PinnedLocalFuture<()>>>,
    > = const { std::cell::RefCell::new(None) };
}

#[cfg(target_arch = "wasm32")]
fn spawn_or_queue(future: any_spawner::PinnedLocalFuture<()>) {
    let fallback = SYNC_QUEUE.with(|slot| {
        if let Some(queue) = slot.borrow_mut().as_mut() {
            queue.push_back(future);
            None
        } else {
            Some(future)
        }
    });
    if let Some(future) = fallback {
        wasip3::spawn_local(future);
    }
}

/// [`any_spawner::CustomExecutor`] backed by `wasip3::spawn_local`, with a
/// short-lived synchronous drain queue so synchronous `.meta()` pages settle
/// into [`Body::Full`] without streaming overhead.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wasip3Executor;

impl any_spawner::CustomExecutor for Wasip3Executor {
    fn spawn(&self, fut: any_spawner::PinnedFuture<()>) {
        #[cfg(target_arch = "wasm32")]
        spawn_or_queue(fut);
        #[cfg(not(target_arch = "wasm32"))]
        drop(fut);
    }

    fn spawn_local(&self, fut: any_spawner::PinnedLocalFuture<()>) {
        #[cfg(target_arch = "wasm32")]
        spawn_or_queue(fut);
        #[cfg(not(target_arch = "wasm32"))]
        drop(fut);
    }

    fn poll_local(&self) {}
}

/// Installs [`Wasip3Executor`] as the process-wide `any_spawner` executor.
/// Safe to call on every request; subsequent calls return `Err(AlreadySet)`.
///
/// # Errors
///
/// Returns [`any_spawner::ExecutorError`] if an executor was already set.
pub fn init_wasip3_spawner() -> Result<(), any_spawner::ExecutorError> {
    any_spawner::Executor::init_custom_executor(Wasip3Executor)
}

#[derive(Clone, Copy)]
enum BodyMode {
    Send,
    HeadOnly,
}

#[derive(Clone, Copy)]
enum PageNav {
    Full,
    #[cfg(feature = "islands-router")]
    IslandsRouter,
}

fn p3_method_to_http(method: &P3Method) -> Method {
    match method {
        P3Method::Get => Method::GET,
        P3Method::Head => Method::HEAD,
        P3Method::Post => Method::POST,
        P3Method::Put => Method::PUT,
        P3Method::Delete => Method::DELETE,
        P3Method::Connect => Method::CONNECT,
        P3Method::Options => Method::OPTIONS,
        P3Method::Trace => Method::TRACE,
        P3Method::Patch => Method::PATCH,
        P3Method::Other(custom) => {
            Method::from_bytes(custom.as_bytes()).unwrap_or(Method::GET)
        }
    }
}

pub(crate) fn header_map_from_p3_headers(headers: &Headers) -> HeaderMap {
    let entries = headers.copy_all();
    let mut map = HeaderMap::with_capacity(entries.len());
    for (name, value) in entries {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_bytes(&value),
        ) {
            map.append(name, value);
        }
    }
    map
}

#[cfg(feature = "islands-router")]
fn first_header_present(headers: &Headers, name: &str) -> bool {
    !headers.get(name).is_empty()
}

fn split_path(target: &str) -> &str {
    target.split_once('?').map_or(target, |(p, _)| p)
}

fn build_request_parts(
    method: &Method,
    target: &str,
    headers: &HeaderMap,
) -> Option<http::request::Parts> {
    let mut parts = Request::builder()
        .method(method.clone())
        .uri(target)
        .body(())
        .ok()?
        .into_parts()
        .0;
    parts.headers = headers.clone();
    Some(parts)
}

fn new_ssr_scope() -> Scope {
    Scope {
        owner: Owner::new_root(Some(Arc::new(
            hydration_context::SsrSharedContext::new(),
        ))),
    }
}

#[cfg(feature = "nonce")]
fn provide_page_nonce(
    nonces: Option<crate::Nonces>,
    slot: Option<usize>,
) -> (Option<HeaderValue>, Option<String>) {
    let (Some(nonces), None) = (nonces, slot) else {
        return (None, None);
    };
    let nonce = leptos::nonce::Nonce::new();
    let policy = if let crate::Nonces::Csp(template) = nonces {
        HeaderValue::from_str(&template.replace("{nonce}", &nonce)).ok()
    } else {
        None
    };
    let page_nonce = Some(nonce.to_string());
    provide_context(nonce);
    (policy, page_nonce)
}

fn with_pending_data(
    html: impl Stream<Item = String> + 'static,
    nonce: Option<&str>,
) -> impl Stream<Item = String> + 'static {
    let pending = Owner::current_shared_context()
        .filter(|sc| sc.get_is_hydrating())
        .and_then(|sc| sc.pending_data());
    match pending {
        Some(data) => {
            let attr =
                nonce.map(|n| format!(" nonce=\"{n}\"")).unwrap_or_default();
            futures::future::Either::Right(html.chain(
                data.map(move |chunk| {
                    format!("<script{attr}>{chunk}</script>")
                }),
            ))
        }
        None => futures::future::Either::Left(html),
    }
}

fn build_rewrite(
    split: Option<&crate::Split>,
    prefetch: Option<leptos::PrefetchLazyFn>,
    page_nonce: Option<String>,
) -> Option<Rewrite> {
    let split = split.cloned().zip(prefetch);
    if split.is_none() && page_nonce.is_none() {
        return None;
    }
    Some(Rewrite {
        split,
        crossorigin: None,
        nonce: page_nonce,
    })
}

#[cfg(target_arch = "wasm32")]
struct SyncWake(Arc<std::sync::atomic::AtomicBool>);

#[cfg(target_arch = "wasm32")]
impl std::task::Wake for SyncWake {
    fn wake(self: Arc<Self>) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn push_chunk(
    only: &mut Option<Bytes>,
    ready_chunks: &mut Vec<Bytes>,
    chunk: Bytes,
) {
    if !ready_chunks.is_empty() {
        ready_chunks.push(chunk);
    } else if let Some(prev) = only.take() {
        ready_chunks.push(prev);
        ready_chunks.push(chunk);
    } else {
        *only = Some(chunk);
    }
}

fn drain_ready_chunks(
    stream: &mut Pin<Box<dyn Stream<Item = Bytes>>>,
    scope: &Scope,
) -> (Option<Bytes>, Vec<Bytes>, bool) {
    let mut only: Option<Bytes> = None;
    let mut ready_chunks: Vec<Bytes> = Vec::new();
    let ended = scope.owner.with(|| {
        #[cfg(target_arch = "wasm32")]
        {
            let woken = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let waker =
                std::task::Waker::from(Arc::new(SyncWake(Arc::clone(&woken))));
            let mut cx = Context::from_waker(&waker);
            let prev_queue = SYNC_QUEUE.with(|slot| {
                slot.borrow_mut().replace(std::collections::VecDeque::new())
            });
            let result = loop {
                woken.store(false, std::sync::atomic::Ordering::Relaxed);
                match stream.as_mut().poll_next(&mut cx) {
                    Poll::Ready(Some(chunk)) => {
                        push_chunk(&mut only, &mut ready_chunks, chunk);
                        continue;
                    }
                    Poll::Ready(None) => break true,
                    Poll::Pending => {}
                }
                let mut progressed = false;
                let mut pending_tasks = std::collections::VecDeque::new();
                while let Some(mut task) = SYNC_QUEUE.with(|slot| {
                    slot.borrow_mut()
                        .as_mut()
                        .and_then(std::collections::VecDeque::pop_front)
                }) {
                    if task.as_mut().poll(&mut cx).is_pending() {
                        pending_tasks.push_back(task);
                    } else {
                        progressed = true;
                    }
                }
                if !pending_tasks.is_empty() {
                    SYNC_QUEUE.with(|slot| {
                        if let Some(q) = slot.borrow_mut().as_mut() {
                            q.append(&mut pending_tasks);
                        }
                    });
                }
                if !progressed
                    && !woken.load(std::sync::atomic::Ordering::Relaxed)
                {
                    break false;
                }
            };
            let leftovers = SYNC_QUEUE.with(|slot| {
                let current = slot.borrow_mut().take();
                *slot.borrow_mut() = prev_queue;
                current
            });
            if let Some(queue) = leftovers {
                for task in queue {
                    wasip3::spawn_local(task);
                }
            }
            result
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut cx = Context::from_waker(std::task::Waker::noop());
            loop {
                match stream.as_mut().poll_next(&mut cx) {
                    Poll::Ready(Some(chunk)) => {
                        push_chunk(&mut only, &mut ready_chunks, chunk);
                    }
                    Poll::Ready(None) => break true,
                    Poll::Pending => break false,
                }
            }
        }
    });
    (only, ready_chunks, ended)
}

fn drain_axum_body(body: AxumBody, scope: Scope) -> (Body, Option<Scope>) {
    let mut body = body;
    let mut first: Option<Bytes> = None;
    let mut ready_chunks: Vec<Bytes> = Vec::new();
    let ended = scope.owner.with(|| {
        let mut cx = Context::from_waker(std::task::Waker::noop());
        loop {
            match axum::body::HttpBody::poll_frame(Pin::new(&mut body), &mut cx)
            {
                Poll::Ready(Some(Ok(frame))) => {
                    if let Ok(data) = frame.into_data() {
                        push_chunk(&mut first, &mut ready_chunks, data);
                    }
                }
                Poll::Ready(Some(Err(_))) => {}
                Poll::Ready(None) => break true,
                Poll::Pending => break false,
            }
        }
    });
    if ended && ready_chunks.is_empty() {
        (Body::Full(first.unwrap_or_default()), None)
    } else {
        if let Some(prev) = first {
            ready_chunks.push(prev);
        }
        let rest = body
            .into_data_stream()
            .filter_map(|chunk| ready(chunk.ok()));
        (
            Body::Stream(Box::pin(
                futures::stream::iter(ready_chunks).chain(rest),
            )),
            Some(scope),
        )
    }
}

async fn collect_html(
    owner: &Owner,
    html: impl Stream<Item = String>,
    mut rewrite: Option<Rewrite>,
) -> Bytes {
    let collected = OwnerFuture::new(owner, async {
        let mut html = std::pin::pin!(html);
        let mut page = String::new();
        while let Some(chunk) = html.next().await {
            match &mut rewrite {
                Some(rewrite) => page.push_str(&rewrite.chunk(chunk)),
                None => page.push_str(&chunk),
            }
        }
        page
    })
    .await;
    Bytes::from(collected)
}

async fn finish_p3_page(
    mut reply: Reply,
    mode: Mode,
    html: impl Stream<Item = String> + 'static,
    rewrite: Option<Rewrite>,
    scope: Scope,
    overrides: &WorkerOverrides,
) -> (Reply, Option<Scope>) {
    if mode == Mode::InOrder {
        let bytes = collect_html(&scope.owner, html, rewrite).await;
        reply.body = Body::Full(bytes);
        overrides.apply(&mut reply);
        return (reply, None);
    }

    let mut stream: Pin<Box<dyn Stream<Item = Bytes>>> =
        match page_body(html, rewrite) {
            Body::Full(bytes) => {
                reply.body = Body::Full(bytes);
                overrides.apply(&mut reply);
                return (reply, None);
            }
            Body::Stream(stream) => stream,
        };

    let (mut only, mut ready_chunks, mut ended) =
        drain_ready_chunks(&mut stream, &scope);

    if !ended && only.is_none() && ready_chunks.is_empty() {
        let first = std::future::poll_fn(|cx| {
            scope.owner.with(|| stream.as_mut().poll_next(cx))
        })
        .await;
        match first {
            Some(chunk) => {
                only = Some(chunk);
                let (o2, r2, e2) = drain_ready_chunks(&mut stream, &scope);
                if let Some(c) = o2 {
                    push_chunk(&mut only, &mut ready_chunks, c);
                }
                for c in r2 {
                    push_chunk(&mut only, &mut ready_chunks, c);
                }
                ended = e2;
            }
            None => ended = true,
        }
    }

    let (body, live_scope) = if ended {
        let bytes = if ready_chunks.is_empty() {
            only.unwrap_or_default()
        } else {
            let total: usize = ready_chunks.iter().map(Bytes::len).sum();
            let mut buf = Vec::with_capacity(total);
            for chunk in ready_chunks {
                buf.extend_from_slice(&chunk);
            }
            Bytes::from(buf)
        };
        (Body::Full(bytes), None)
    } else {
        if let Some(prev) = only {
            ready_chunks.push(prev);
        }
        (
            Body::Stream(Box::pin(
                futures::stream::iter(ready_chunks).chain(stream),
            )),
            Some(scope),
        )
    };

    reply.body = body;
    overrides.apply(&mut reply);
    (reply, live_scope)
}

async fn read_p3_body_with_policy(
    request: P3Request,
    headers: &HeaderMap,
    policy: BodyPolicy,
) -> Result<Bytes, Refused> {
    let declared = request::content_length(headers)?;
    if let Some(len) = declared
        && u64::try_from(policy.max_bytes).is_ok_and(|max| len > max)
    {
        return Err(Refused::TooLarge);
    }
    if declared == Some(0) {
        return Ok(Bytes::new());
    }
    let (res_tx, res_rx) = wasip3::wit_future::new(|| Ok(()));
    let (mut stream_reader, _trailers_rx) =
        P3Request::consume_body(request, res_rx);

    let collect = async {
        let cap = declared
            .and_then(|n| usize::try_from(n).ok())
            .map_or(0, |n| n.min(policy.max_bytes));
        let mut buf: Vec<u8> = Vec::with_capacity(cap);
        loop {
            let chunk_cap = if cap > buf.len() {
                (cap - buf.len()).min(64 * 1024)
            } else {
                16 * 1024
            };
            let (status, data) =
                stream_reader.read(Vec::with_capacity(chunk_cap)).await;
            if !data.is_empty() {
                if buf.len().saturating_add(data.len()) > policy.max_bytes {
                    let _ = res_tx.write(Ok(())).await;
                    return Err(Refused::TooLarge);
                }
                if buf.is_empty() && cap == 0 {
                    buf = data;
                } else {
                    buf.extend_from_slice(&data);
                }
            }
            match status {
                wasip3::wit_bindgen::StreamResult::Complete(_) => {}
                wasip3::wit_bindgen::StreamResult::Dropped => break,
                wasip3::wit_bindgen::StreamResult::Cancelled => {
                    return Err(Refused::Failed);
                }
            }
        }
        let _ = res_tx.write(Ok(())).await;
        Ok(Bytes::from(buf))
    };

    #[cfg(target_arch = "wasm32")]
    if let Some(timeout) = policy.timeout {
        let ns = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
        let mut collect = std::pin::pin!(collect);
        let mut timer =
            std::pin::pin!(wasip3::clocks::monotonic_clock::wait_for(ns));
        return match futures::future::select(collect.as_mut(), timer.as_mut())
            .await
        {
            futures::future::Either::Left((result, _)) => result,
            futures::future::Either::Right(((), _)) => Err(Refused::TimedOut),
        };
    }

    collect.await
}

fn p3_empty_response(fields: Fields, status: StatusCode) -> P3Response {
    let (trailers_tx, trailers_rx) = wasip3::wit_future::new(|| Ok(None));
    let (response, _result_rx) = P3Response::new(fields, None, trailers_rx);
    let _ = response.set_status_code(status.as_u16());
    #[cfg(target_arch = "wasm32")]
    wasip3::spawn_local(async move {
        let _ = trailers_tx.write(Ok(None)).await;
    });
    #[cfg(not(target_arch = "wasm32"))]
    drop(trailers_tx);
    response
}

fn p3_full_response(
    fields: Fields,
    status: StatusCode,
    bytes: Bytes,
) -> P3Response {
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_mut, reason = "written inside wasm32 spawn_local")
    )]
    let (mut stream_tx, stream_rx) = wasip3::wit_stream::new();
    let (trailers_tx, trailers_rx) = wasip3::wit_future::new(|| Ok(None));
    let (response, _result_rx) =
        P3Response::new(fields, Some(stream_rx), trailers_rx);
    let _ = response.set_status_code(status.as_u16());
    #[cfg(target_arch = "wasm32")]
    wasip3::spawn_local(async move {
        let _ = stream_tx.write_all(bytes.to_vec()).await;
        drop(stream_tx);
        let _ = trailers_tx.write(Ok(None)).await;
    });
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (stream_tx, trailers_tx, bytes);
    response
}

fn p3_stream_response(
    fields: Fields,
    status: StatusCode,
    mut stream: Pin<Box<dyn Stream<Item = Bytes>>>,
    scope: Option<Scope>,
) -> P3Response {
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_mut, reason = "written inside wasm32 spawn_local")
    )]
    let (mut stream_tx, stream_rx) = wasip3::wit_stream::new();
    let (trailers_tx, trailers_rx) = wasip3::wit_future::new(|| Ok(None));
    let (response, _result_rx) =
        P3Response::new(fields, Some(stream_rx), trailers_rx);
    let _ = response.set_status_code(status.as_u16());
    #[cfg(target_arch = "wasm32")]
    wasip3::spawn_local(async move {
        while let Some(chunk) =
            next_scoped_chunk(&mut stream, scope.as_ref()).await
        {
            if chunk.is_empty() {
                continue;
            }
            let unwritten = stream_tx.write_all(chunk.to_vec()).await;
            if !unwritten.is_empty() {
                break;
            }
        }
        drop(stream_tx);
        drop(scope);
        let _ = trailers_tx.write(Ok(None)).await;
    });
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (stream_tx, trailers_tx, &mut stream, scope);
    response
}

fn reply_to_p3_response(
    mut reply: Reply,
    body_mode: BodyMode,
    scope: Option<Scope>,
) -> Result<P3Response, ErrorCode> {
    let allows_body = !reply.status.is_informational()
        && reply.status != StatusCode::NO_CONTENT
        && reply.status != StatusCode::NOT_MODIFIED;
    if allows_body
        && let Body::Full(ref bytes) = reply.body
        && !reply.headers.contains_key(header::CONTENT_LENGTH)
    {
        reply
            .headers
            .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    }

    let mut entries: Vec<(String, Vec<u8>)> =
        Vec::with_capacity(reply.headers.len());
    for (name, value) in &reply.headers {
        entries.push((name.as_str().to_owned(), value.as_bytes().to_vec()));
    }
    let fields = Fields::from_list(&entries).map_err(|err| {
        ErrorCode::InternalError(Some(format!(
            "invalid response headers: {err}"
        )))
    })?;

    match reply.body {
        Body::Full(bytes)
            if matches!(body_mode, BodyMode::HeadOnly) || bytes.is_empty() =>
        {
            Ok(p3_empty_response(fields, reply.status))
        }
        Body::Stream(_) if matches!(body_mode, BodyMode::HeadOnly) => {
            Ok(p3_empty_response(fields, reply.status))
        }
        Body::Full(bytes) => Ok(p3_full_response(fields, reply.status, bytes)),
        Body::Stream(stream) => {
            Ok(p3_stream_response(fields, reply.status, stream, scope))
        }
    }
}

#[cfg(target_arch = "wasm32")]
async fn next_scoped_chunk(
    stream: &mut Pin<Box<dyn Stream<Item = Bytes>>>,
    scope: Option<&Scope>,
) -> Option<Bytes> {
    std::future::poll_fn(|cx| match scope {
        Some(s) => s.owner.with(|| stream.as_mut().poll_next(cx)),
        None => stream.as_mut().poll_next(cx),
    })
    .await
}

struct OwnerFuture<'a, F> {
    owner: &'a Owner,
    inner: Pin<Box<F>>,
}

impl<'a, F> OwnerFuture<'a, F> {
    fn new(owner: &'a Owner, inner: F) -> Self {
        Self {
            owner,
            inner: Box::pin(inner),
        }
    }
}

impl<F: Future> Future for OwnerFuture<'_, F> {
    type Output = F::Output;

    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Self::Output> {
        self.owner.with(|| self.inner.as_mut().poll(cx))
    }
}

impl App {
    /// Handles a WASI Preview 3 HTTP request (`wasi:http/handler@0.3`).
    ///
    /// # Errors
    ///
    /// Returns a WASI [`ErrorCode`] if constructing the response fails.
    pub async fn handle_wasip3(
        &self,
        request: P3Request,
    ) -> Result<P3Response, ErrorCode> {
        self.handle_wasip3_with_context(request, || {}).await
    }

    /// Like [`App::handle_wasip3`], running `provide_ctx` inside the request's
    /// reactive [`Owner`] so server functions and components can read
    /// request-scoped bindings.
    ///
    /// # Errors
    ///
    /// Returns a WASI [`ErrorCode`] if constructing the response fails.
    pub async fn handle_wasip3_with_context(
        &self,
        request: P3Request,
        provide_ctx: impl FnOnce(),
    ) -> Result<P3Response, ErrorCode> {
        let raw_method = request.get_method();
        let method = p3_method_to_http(&raw_method);
        let body_mode = if method == Method::HEAD {
            BodyMode::HeadOnly
        } else {
            BodyMode::Send
        };
        let lookup = if matches!(body_mode, BodyMode::HeadOnly) {
            Method::GET
        } else {
            method
        };
        let target = request
            .get_path_with_query()
            .unwrap_or_else(|| String::from("/"));
        let path = split_path(&target);

        if let Some(&handler) = self.server_fns.get(&(path, lookup.clone())) {
            return self
                .handle_p3_server_fn(
                    handler,
                    lookup,
                    &target,
                    path,
                    request,
                    body_mode,
                    provide_ctx,
                )
                .await;
        }

        if lookup == Method::GET {
            if let Some(reply) = self.handle_p3_static_get(path, &target) {
                return reply_to_p3_response(reply, body_mode, None);
            }
            let nav = self.p3_page_nav(&request);
            let shared_headers = {
                #[cfg(all(
                    target_arch = "wasm32",
                    not(target_feature = "atomics")
                ))]
                {
                    Arc::new(LazyWorkerHeaders::lazy_p3(request.get_headers()))
                }
                #[cfg(not(all(
                    target_arch = "wasm32",
                    not(target_feature = "atomics")
                )))]
                {
                    Arc::new(LazyWorkerHeaders::eager(
                        header_map_from_p3_headers(&request.get_headers()),
                    ))
                }
            };
            let (reply, scope) = self
                .handle_p3_page(
                    lookup,
                    &target,
                    path,
                    shared_headers,
                    nav,
                    provide_ctx,
                )
                .await;
            return reply_to_p3_response(reply, body_mode, scope);
        }

        reply_to_p3_response(
            Reply::text("Method not allowed")
                .with_status(StatusCode::METHOD_NOT_ALLOWED),
            body_mode,
            None,
        )
    }

    fn handle_p3_static_get(&self, path: &str, target: &str) -> Option<Reply> {
        #[cfg(feature = "external-hydration")]
        if let Some(body) = leptos::hydration::external_hydration_script(path) {
            let mut reply = Reply::new(
                StatusCode::OK,
                "text/javascript; charset=utf-8",
                Bytes::from_static(body.as_bytes()),
            );
            reply.headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            return Some(reply);
        }

        for (prefix, assets) in &self.assets {
            if let Some(rest) = path.strip_prefix(prefix)
                && let Some(rest) = rest.strip_prefix('/')
            {
                return Some(assets.serve(rest));
            }
        }

        for (prefix, handler) in &self.prefixes {
            if let Some(rest) = path.strip_prefix(prefix) {
                let rest = rest.strip_prefix('/').unwrap_or(rest);
                if let Some(reply) = handler(rest) {
                    return Some(reply);
                }
            }
        }

        let cached = self.cached.borrow();
        let slot = cached.iter().position(|(t, _)| *t == target)?;
        let html = cached[slot].1.as_ref()?;
        Some(Reply::new(StatusCode::OK, HTML, html.clone()))
    }

    #[cfg(feature = "islands-router")]
    #[expect(clippy::unused_self, reason = "matches non-islands signature")]
    fn p3_page_nav(&self, request: &P3Request) -> PageNav {
        let p3_headers = request.get_headers();
        if first_header_present(&p3_headers, "islands-router") {
            PageNav::IslandsRouter
        } else {
            PageNav::Full
        }
    }

    #[cfg(not(feature = "islands-router"))]
    #[expect(clippy::unused_self, reason = "matches islands-router signature")]
    fn p3_page_nav(&self, _request: &P3Request) -> PageNav {
        PageNav::Full
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal dispatch helper carrying pre-parsed request fields"
    )]
    async fn handle_p3_server_fn(
        &self,
        handler: crate::ServerFnHandler,
        lookup: Method,
        target: &str,
        path: &str,
        request: P3Request,
        body_mode: BodyMode,
        provide_ctx: impl FnOnce(),
    ) -> Result<P3Response, ErrorCode> {
        let load_headers = lookup != Method::GET
            || self.headers == crate::RequestHeaders::Always
            || self.parts;
        let p3_headers = request.get_headers();
        let (shared_headers, body) = if lookup == Method::GET {
            let shared = if load_headers {
                Arc::new(LazyWorkerHeaders::eager(header_map_from_p3_headers(
                    &p3_headers,
                )))
            } else {
                #[cfg(all(
                    target_arch = "wasm32",
                    not(target_feature = "atomics")
                ))]
                {
                    Arc::new(LazyWorkerHeaders::lazy_p3(p3_headers))
                }
                #[cfg(not(all(
                    target_arch = "wasm32",
                    not(target_feature = "atomics")
                )))]
                {
                    Arc::new(LazyWorkerHeaders::eager(
                        header_map_from_p3_headers(&p3_headers),
                    ))
                }
            };
            (shared, AxumBody::empty())
        } else {
            let headers = header_map_from_p3_headers(&p3_headers);
            let bytes =
                match read_p3_body_with_policy(request, &headers, self.body)
                    .await
                {
                    Ok(bytes) => bytes,
                    Err(refused) => {
                        return reply_to_p3_response(
                            refusal(refused),
                            body_mode,
                            None,
                        );
                    }
                };
            (
                Arc::new(LazyWorkerHeaders::eager(headers)),
                AxumBody::from(bytes),
            )
        };

        let (reply, scope) = self
            .run_p3_server_fn(
                handler,
                lookup,
                target,
                path,
                shared_headers,
                body,
                provide_ctx,
            )
            .await;
        reply_to_p3_response(reply, body_mode, scope)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal server-function execution helper"
    )]
    async fn run_p3_server_fn(
        &self,
        handler: crate::ServerFnHandler,
        lookup: Method,
        target: &str,
        path: &str,
        shared_headers: Arc<LazyWorkerHeaders>,
        body: AxumBody,
        provide_ctx: impl FnOnce(),
    ) -> (Reply, Option<Scope>) {
        let load_headers = lookup != Method::GET
            || self.headers == crate::RequestHeaders::Always
            || self.parts;
        let mut req = Request::new(body);
        if load_headers {
            *req.headers_mut() = shared_headers.get().clone();
        }
        let Ok(uri) = target.parse() else {
            return (internal_error(), None);
        };
        *req.uri_mut() = uri;
        *req.method_mut() = lookup.clone();

        let scope = Scope::new();
        let overrides = WorkerOverrides::default();
        let parts = self
            .parts
            .then(|| build_request_parts(&lookup, target, shared_headers.get()))
            .flatten();
        scope.owner.with(|| {
            provide_context(WorkerRequestHeaders(Arc::clone(&shared_headers)));
            provide_context(overrides.clone());
            if let Some(parts) = parts {
                provide_context(parts);
            }
            provide_ctx();
        });

        #[cfg(feature = "tracing")]
        let _sf_span = tracing::info_span!("server_fn", path).entered();
        #[cfg(not(feature = "tracing"))]
        let _ = path;
        let response = OwnerFuture::new(&scope.owner, handler(req)).await;
        let (resp_parts, body) = response.into_parts();
        let mut reply = Reply {
            status: resp_parts.status,
            headers: resp_parts.headers,
            body: Body::Full(Bytes::new()),
        };

        let redirect = reply.status.is_redirection().then(|| {
            (reply.status, reply.headers.get(header::LOCATION).cloned())
        });
        overrides.apply(&mut reply);
        if let Some((status, location)) = redirect {
            if reply.status.is_success() {
                reply.status = status;
            } else if !reply.status.is_redirection()
                && reply.headers.get(header::LOCATION) == location.as_ref()
            {
                reply.headers.remove(header::LOCATION);
            }
        }
        if load_headers {
            forms::apply(
                &mut reply.status,
                &mut reply.headers,
                shared_headers.get(),
            );
        }

        let (body, scope_for_body) = drain_axum_body(body, scope);
        reply.body = body;
        (reply, scope_for_body)
    }

    fn render_p3_stream(
        &self,
        page: &dyn Fn(Mode) -> leptos::tachys::ssr::StreamBuilder,
        mode: Mode,
        nonce: Option<&str>,
    ) -> impl Stream<Item = String> + 'static {
        #[cfg(feature = "meta")]
        if self.meta {
            let (meta, output) = leptos_meta::ServerMetaContext::new();
            provide_context(meta);
            let html = with_pending_data(page(mode), nonce);
            return futures::future::Either::Right(
                futures::stream::once(output.inject_meta_context(html))
                    .flatten(),
            );
        }
        #[cfg(feature = "meta")]
        return futures::future::Either::Left(with_pending_data(
            page(mode),
            nonce,
        ));
        #[cfg(not(feature = "meta"))]
        {
            let _ = self;
            with_pending_data(page(mode), nonce)
        }
    }

    async fn handle_p3_page(
        &self,
        lookup: Method,
        target: &str,
        path: &str,
        shared_headers: Arc<LazyWorkerHeaders>,
        nav: PageNav,
        provide_ctx: impl FnOnce(),
    ) -> (Reply, Option<Scope>) {
        let Some(page) = self.page.as_ref() else {
            return (
                Reply::text("Not found").with_status(StatusCode::NOT_FOUND),
                None,
            );
        };

        let (slot, mode, status) = self.resolve_p3_page_route(path, target);

        let parts = self
            .parts
            .then(|| build_request_parts(&lookup, target, shared_headers.get()))
            .flatten();
        let scope = new_ssr_scope();
        let overrides = WorkerOverrides::default();
        #[cfg(feature = "nonce")]
        let (mut policy, mut page_nonce) = (None, None);
        let mut prefetch = None;

        #[cfg(feature = "islands-router")]
        let navigation =
            slot.is_none() && matches!(nav, PageNav::IslandsRouter);
        #[cfg(not(feature = "islands-router"))]
        let _ = nav;
        #[cfg(feature = "islands-router")]
        let mode = if navigation && mode == Mode::OutOfOrder {
            Mode::InOrder
        } else {
            mode
        };

        #[cfg(feature = "tracing")]
        let _render_span =
            tracing::info_span!("render", mode = ?mode).entered();

        let html = scope.owner.with(|| {
            provide_context(WorkerRequestHeaders(Arc::clone(&shared_headers)));
            provide_context(overrides.clone());
            provide_context(RequestUrl::new(target));
            #[cfg(feature = "islands-router")]
            if navigation {
                provide_context(leptos::hydration::IslandsRouterNavigation);
            }
            if let Some(split) = &self.split {
                prefetch = Some(split.provide());
            }
            #[cfg(feature = "nonce")]
            {
                (policy, page_nonce) = provide_page_nonce(self.nonce, slot);
            }
            if let Some(parts) = parts {
                provide_context(parts);
            }
            provide_ctx();
            #[cfg(feature = "nonce")]
            let nonce_ref = page_nonce.as_deref();
            #[cfg(not(feature = "nonce"))]
            let nonce_ref: Option<&str> = None;
            self.render_p3_stream(page.as_ref(), mode, nonce_ref)
        });

        #[cfg(not(feature = "nonce"))]
        let page_nonce: Option<String> = None;
        let rewrite = build_rewrite(self.split.as_ref(), prefetch, page_nonce);

        if let Some(slot) = slot {
            let page = collect_html(&scope.owner, html, rewrite).await;
            self.cached.borrow_mut()[slot].1 = Some(page.clone());
            return (Reply::new(StatusCode::OK, HTML, page), None);
        }

        #[cfg_attr(
            not(feature = "nonce"),
            expect(
                unused_mut,
                reason = "mutated when nonce feature sets CSP header"
            )
        )]
        let mut reply = Reply::new(status, HTML, Bytes::new());
        #[cfg(feature = "nonce")]
        if let Some(policy) = policy {
            reply
                .headers
                .insert(header::CONTENT_SECURITY_POLICY, policy);
        }

        finish_p3_page(reply, mode, html, rewrite, scope, &overrides).await
    }

    fn resolve_p3_page_route(
        &self,
        path: &str,
        target: &str,
    ) -> (Option<usize>, Mode, StatusCode) {
        let slot = self.cached.borrow().iter().position(|(t, _)| *t == target);
        let found = slot
            .is_none()
            .then(|| self.route_table().map(|table| table.find(path)))
            .flatten();
        let mode = match (slot, found) {
            (Some(_), _) => Mode::InOrder,
            (None, Some(Some(mode))) => mode,
            (None, _) => self.mode,
        };
        let status = if matches!(found, Some(None)) {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::OK
        };
        (slot, mode, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RequestHeaders;
    use axum::response::IntoResponse;

    #[test]
    fn p3_method_and_path_helpers() {
        assert_eq!(p3_method_to_http(&P3Method::Get), Method::GET);
        assert_eq!(p3_method_to_http(&P3Method::Post), Method::POST);
        assert_eq!(p3_method_to_http(&P3Method::Head), Method::HEAD);
        assert_eq!(
            p3_method_to_http(&P3Method::Other(String::from("PURGE"))).as_str(),
            "PURGE"
        );
        assert_eq!(split_path("/about?x=1"), "/about");
        assert_eq!(split_path("/"), "/");
    }

    #[test]
    fn p3_get_server_fn_honors_request_headers_policy() {
        let handler: crate::ServerFnHandler = |req| {
            Box::pin(async move {
                if req.headers().contains_key(header::ACCEPT) {
                    (StatusCode::FOUND, [(header::LOCATION, "/")], "redirected")
                        .into_response()
                } else {
                    (StatusCode::OK, "{\"message\":\"ok\"}").into_response()
                }
            })
        };

        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
        headers.insert(
            header::REFERER,
            HeaderValue::from_static("http://127.0.0.1:13001/about"),
        );

        let default_app = App::new();
        let (reply, _) =
            futures::executor::block_on(default_app.run_p3_server_fn(
                handler,
                Method::GET,
                "/api/hello",
                "/api/hello",
                Arc::new(LazyWorkerHeaders::eager(headers.clone())),
                AxumBody::empty(),
                || {},
            ));
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.headers.get(header::LOCATION).is_none());

        let always_app = App::new().request_headers(RequestHeaders::Always);
        let (reply, _) =
            futures::executor::block_on(always_app.run_p3_server_fn(
                handler,
                Method::GET,
                "/api/hello",
                "/api/hello",
                Arc::new(LazyWorkerHeaders::eager(headers)),
                AxumBody::empty(),
                || {},
            ));
        assert_eq!(reply.status, StatusCode::FOUND);
    }

    #[test]
    fn p3_concurrent_interleaved_requests_isolate_headers_and_overrides() {
        let mut h1 = HeaderMap::new();
        h1.insert("x-req", HeaderValue::from_static("one"));
        let mut h2 = HeaderMap::new();
        h2.insert("x-req", HeaderValue::from_static("two"));

        let s1 = Scope::new();
        let s2 = Scope::new();
        let o1 = WorkerOverrides::default();
        let o2 = WorkerOverrides::default();

        s1.owner.with(|| {
            provide_context(WorkerRequestHeaders(Arc::new(
                LazyWorkerHeaders::eager(h1),
            )));
            provide_context(o1.clone());
        });
        s2.owner.with(|| {
            provide_context(WorkerRequestHeaders(Arc::new(
                LazyWorkerHeaders::eager(h2),
            )));
            provide_context(o2.clone());
        });

        let v1 = s1.owner.with(|| {
            crate::ResponseOptions::default().set_status(StatusCode::CREATED);
            crate::request_header("x-req")
        });
        let v2 = s2.owner.with(|| {
            crate::ResponseOptions::default().set_status(StatusCode::ACCEPTED);
            crate::request_header("x-req")
        });
        assert_eq!(v1.as_ref().and_then(|v| v.to_str().ok()), Some("one"));
        assert_eq!(v2.as_ref().and_then(|v| v.to_str().ok()), Some("two"));

        let mut r1 = Reply::text("a");
        let mut r2 = Reply::text("b");
        o1.apply(&mut r1);
        o2.apply(&mut r2);
        assert_eq!(r1.status, StatusCode::CREATED);
        assert_eq!(r2.status, StatusCode::ACCEPTED);
    }
}
