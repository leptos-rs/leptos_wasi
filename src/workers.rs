//! Cloudflare Workers (`wasm32-unknown-unknown`) runtime integration.
//!
//! Unlike the WASI Preview 2 path (which handles one synchronous request per
//! guest invocation), Cloudflare Workers multiplexes concurrent `fetch()`
//! futures on one V8 isolate. Request headers and [`crate::ResponseOptions`]
//! are therefore stored on each request's reactive [`Owner`] rather than in
//! `thread_local!` slots, and every `.await` / stream poll restores that
//! [`Owner`] so interleaved requests never leak state into each other.

use crate::{
    App, Body, HTML, Mode, Reply, Rewrite, Scope, WorkerOverrides, forms,
    internal_error, page_body, refusal,
    request::{
        self, BodyPolicy, LazyWorkerHeaders, Refused, WorkerRequestHeaders,
    },
};
use any_spawner::{CustomExecutor, Executor, ExecutorError};
use axum::body::Body as AxumBody;
use bytes::Bytes;
use futures::{Stream, StreamExt};
use http::{
    HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header,
};
use http_body::{Body as HttpBody, Frame, SizeHint};
use leptos::prelude::*;
use leptos_router::location::RequestUrl;
use std::{
    convert::Infallible,
    future::{Future, ready},
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context, Poll},
};

#[cfg(target_arch = "wasm32")]
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InitState {
    Installed,
    AlreadySet,
}

static SPAWNER_INIT: OnceLock<InitState> = OnceLock::new();

#[cfg(target_arch = "wasm32")]
std::thread_local! {
    /// Short-lived local task queue active ONLY during synchronous
    /// `drain_ready_chunks` polling (never across an `.await`). Tasks pushed
    /// while `Some` are polled once synchronously in FIFO order; any task that
    /// is still `Poll::Pending` is immediately handed off to
    /// `worker::wasm_bindgen_futures::spawn_local`.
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
        worker::wasm_bindgen_futures::spawn_local(future);
    }
}

/// [`any_spawner::CustomExecutor`] backed by Cloudflare Workers' JavaScript
/// microtask queue (`worker::wasm_bindgen_futures::spawn_local`).
#[derive(Debug, Default)]
pub struct WorkersExecutor;

impl CustomExecutor for WorkersExecutor {
    fn spawn(&self, future: any_spawner::PinnedFuture<()>) {
        #[cfg(target_arch = "wasm32")]
        spawn_or_queue(future);
        #[cfg(not(target_arch = "wasm32"))]
        drop(future);
    }

    fn spawn_local(&self, future: any_spawner::PinnedLocalFuture<()>) {
        #[cfg(target_arch = "wasm32")]
        spawn_or_queue(future);
        #[cfg(not(target_arch = "wasm32"))]
        drop(future);
    }

    fn poll_local(&self) {
        // The JavaScript host drives the microtask queue.
    }
}

/// Installs [`WorkersExecutor`] as the global [`any_spawner::Executor`].
///
/// Safe to call on every Worker `fetch`: repeated calls after the first are a
/// cheap `OnceLock` read.
///
/// # Errors
///
/// Returns [`ExecutorError::AlreadySet`] if a different executor was already
/// installed before this function ran.
pub fn init_workers_spawner() -> Result<(), ExecutorError> {
    let state = *SPAWNER_INIT.get_or_init(|| {
        match Executor::init_custom_executor(WorkersExecutor) {
            Ok(()) => InitState::Installed,
            Err(ExecutorError::AlreadySet) => InitState::AlreadySet,
        }
    });
    match state {
        InitState::Installed => Ok(()),
        InitState::AlreadySet => Err(ExecutorError::AlreadySet),
    }
}

/// Response body returned to `worker`'s `http::Response<WorkerBody>` adapter.
///
/// Ready pages and server functions use [`WorkerBody::Full`], exposing an
/// exact [`SizeHint`] so `workerd` can send the body without creating a JS
/// `ReadableStream`. Streaming `<Suspense>` pages keep the request's reactive
/// [`Scope`] alive until the final chunk is polled.
pub struct WorkerBody(InnerBody);

enum InnerBody {
    Full(Option<Bytes>),
    Stream {
        stream: Pin<Box<dyn Stream<Item = Bytes>>>,
        scope: Option<Scope>,
    },
}

impl std::fmt::Debug for WorkerBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            InnerBody::Full(bytes) => {
                f.debug_tuple("WorkerBody::Full").field(bytes).finish()
            }
            InnerBody::Stream { .. } => f.write_str("WorkerBody::Stream(..)"),
        }
    }
}

impl WorkerBody {
    /// An empty full body.
    #[must_use]
    pub fn empty() -> Self {
        Self(InnerBody::Full(None))
    }

    /// A complete in-memory body.
    #[must_use]
    pub fn full(bytes: Bytes) -> Self {
        if bytes.is_empty() {
            Self::empty()
        } else {
            Self(InnerBody::Full(Some(bytes)))
        }
    }
}

impl HttpBody for WorkerBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        // SAFETY: `WorkerBody` is `Unpin` because `InnerBody::Full` holds
        // `Option<Bytes>` and `InnerBody::Stream` holds `Pin<Box<_>>` + `Owner`.
        let inner = &mut self.get_mut().0;
        match inner {
            InnerBody::Full(bytes) => {
                Poll::Ready(bytes.take().map(|data| Ok(Frame::data(data))))
            }
            InnerBody::Stream { stream, scope } => {
                let poll = match scope.as_ref() {
                    Some(scope) => {
                        scope.owner.with(|| stream.as_mut().poll_next(cx))
                    }
                    None => stream.as_mut().poll_next(cx),
                };
                match poll {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(Some(chunk)) => {
                        Poll::Ready(Some(Ok(Frame::data(chunk))))
                    }
                    Poll::Ready(None) => {
                        *scope = None;
                        Poll::Ready(None)
                    }
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(&self.0, InnerBody::Full(None))
    }

    fn size_hint(&self) -> SizeHint {
        match &self.0 {
            InnerBody::Full(Some(bytes)) => SizeHint::with_exact(
                u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            ),
            InnerBody::Full(None) => SizeHint::with_exact(0),
            InnerBody::Stream { .. } => SizeHint::default(),
        }
    }
}

/// Polls `future` with `owner` active on every poll so concurrent interleaved
/// Worker requests keep their own reactive context across `.await` points.
struct OwnerFuture<'a, F> {
    owner: &'a Owner,
    future: Pin<Box<F>>,
}

impl<'a, F: Future> OwnerFuture<'a, F> {
    fn new(owner: &'a Owner, future: F) -> Self {
        Self {
            owner,
            future: Box::pin(future),
        }
    }
}

impl<F: Future> Future for OwnerFuture<'_, F> {
    type Output = F::Output;

    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Self::Output> {
        self.owner.with(|| self.future.as_mut().poll(cx))
    }
}

#[cfg(target_arch = "wasm32")]
fn clamp_delay(timeout: Duration) -> Duration {
    // `worker::Delay` converts to JS `setTimeout` milliseconds (`i32`).
    const MAX_MS: u128 = 2_147_483_647;
    let ms = timeout.as_millis().clamp(1, MAX_MS);
    let ms = u64::try_from(ms).unwrap_or(u64::from(u32::MAX));
    Duration::from_millis(ms)
}

async fn read_body_with_policy<B>(
    mut body: B,
    headers: &HeaderMap,
    policy: BodyPolicy,
) -> Result<Bytes, Refused>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    let declared = request::content_length(headers)?;
    let max_bytes_u64 = u64::try_from(policy.max_bytes).unwrap_or(u64::MAX);
    if let Some(len) = declared
        && len > max_bytes_u64
    {
        return Err(Refused::TooLarge);
    }

    let collect = async {
        let capacity = declared
            .and_then(|len| usize::try_from(len).ok())
            .map_or(0, |len| len.min(policy.max_bytes));
        let mut first: Option<Bytes> = None;
        let mut buf: Vec<u8> = Vec::new();
        let mut total: usize = 0;

        while let Some(frame) =
            std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await
        {
            let frame = frame.map_err(|_| Refused::Failed)?;
            let Ok(data) = frame.into_data() else {
                continue;
            };
            if data.is_empty() {
                continue;
            }
            total = total
                .checked_add(data.len())
                .filter(|&len| len <= policy.max_bytes)
                .ok_or(Refused::TooLarge)?;
            if buf.is_empty() && first.is_none() {
                first = Some(data);
            } else {
                if buf.is_empty() {
                    buf.reserve(capacity.max(total));
                    if let Some(prev) = first.take() {
                        buf.extend_from_slice(&prev);
                    }
                }
                buf.extend_from_slice(&data);
            }
        }
        Ok(match first {
            Some(only) if buf.is_empty() => only,
            _ => Bytes::from(buf),
        })
    };

    #[cfg(target_arch = "wasm32")]
    if let Some(timeout) = policy.timeout {
        let mut collect = std::pin::pin!(collect);
        let mut delay = std::pin::pin!(LiveDelay::new(timeout));
        return match futures::future::select(collect.as_mut(), delay.as_mut())
            .await
        {
            futures::future::Either::Left((result, _)) => result,
            futures::future::Either::Right(((), _)) => Err(Refused::TimedOut),
        };
    }

    collect.await
}

#[derive(Clone, Copy)]
enum PageNav {
    Full,
    #[cfg(feature = "islands-router")]
    IslandsRouter,
}

#[derive(Clone, Copy)]
enum BodyMode {
    Send,
    HeadOnly,
}

fn reply_to_http(
    mut reply: Reply,
    body_mode: BodyMode,
    scope: Option<Scope>,
) -> Response<WorkerBody> {
    let body = std::mem::replace(&mut reply.body, Body::Full(Bytes::new()));
    let worker_body = match body_mode {
        BodyMode::HeadOnly => {
            if let Body::Full(ref bytes) = body {
                reply
                    .headers
                    .entry(header::CONTENT_LENGTH)
                    .or_insert_with(|| HeaderValue::from(bytes.len()));
            }
            WorkerBody::empty()
        }
        BodyMode::Send => match body {
            Body::Full(bytes) => {
                reply
                    .headers
                    .entry(header::CONTENT_LENGTH)
                    .or_insert_with(|| HeaderValue::from(bytes.len()));
                WorkerBody::full(bytes)
            }
            Body::Stream(stream) => {
                WorkerBody(InnerBody::Stream { stream, scope })
            }
        },
    };
    let mut response = Response::new(worker_body);
    *response.status_mut() = reply.status;
    *response.headers_mut() = reply.headers;
    response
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
                        if !ready_chunks.is_empty() {
                            ready_chunks.push(data);
                        } else if let Some(prev) = first.take() {
                            ready_chunks.push(prev);
                            ready_chunks.push(data);
                        } else {
                            first = Some(data);
                        }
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

impl App {
    /// Handles one Cloudflare Workers [`worker::HttpRequest`].
    pub async fn handle_worker(
        &self,
        request: worker::HttpRequest,
    ) -> Response<WorkerBody> {
        self.handle_worker_with_context(request, || {}).await
    }

    /// Handles a Cloudflare Worker `web_sys::Request` directly without
    /// `worker`'s `http::Request`/`http::Response` bridge.
    ///
    /// Compared to [`App::handle_worker`], this skips eager JS-to-Wasm
    /// header iteration on requests that never inspect headers and builds a
    /// direct buffer `web_sys::Response` for ready bodies instead of piping
    /// through a JS `ReadableStream` + `FixedLengthStream`.
    ///
    /// # Errors
    ///
    /// Returns a [`worker::Error`] if creating the JavaScript `Response` or
    /// `Headers` object fails.
    pub async fn handle_web(
        &self,
        request: worker::web_sys::Request,
    ) -> worker::Result<worker::web_sys::Response> {
        self.handle_web_with_context(request, || {}).await
    }

    /// Handles a raw `web_sys::Request` synchronously when possible, returning
    /// either a `web_sys::Response` directly (zero JS `Promise` / microtask
    /// overhead for synchronous pages, static assets, and ready server
    /// functions) or a JS `Promise<Response>` when the request must `.await`
    /// (such as reading a non-empty `POST` body or streaming `<Suspense>`).
    ///
    /// Intended for a synchronous `#[wasm_bindgen] pub fn fetch(...) -> JsValue`
    /// Worker entrypoint.
    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    #[must_use]
    pub fn handle_web_js(
        app: std::rc::Rc<Self>,
        request: worker::web_sys::Request,
    ) -> worker::wasm_bindgen::JsValue {
        Self::handle_web_js_with_context(app, request, || {})
    }

    /// Like [`App::handle_web_js`], running `provide_ctx` inside the request's
    /// reactive `Owner` before server functions or SSR execute.
    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    #[must_use]
    pub fn handle_web_js_with_context(
        app: std::rc::Rc<Self>,
        request: worker::web_sys::Request,
        provide_ctx: impl FnOnce() + 'static,
    ) -> worker::wasm_bindgen::JsValue {
        let mut fut = Box::pin(async move {
            match app.handle_web_with_context(request, provide_ctx).await {
                Ok(resp) => Ok(worker::wasm_bindgen::JsValue::from(resp)),
                Err(err) => Err(worker::wasm_bindgen::JsValue::from(err)),
            }
        });
        let mut cx = Context::from_waker(std::task::Waker::noop());
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(val)) => val,
            Poll::Ready(Err(err)) => {
                worker::js_sys::Promise::reject(&err).into()
            }
            Poll::Pending => {
                worker::wasm_bindgen_futures::future_to_promise(fut).into()
            }
        }
    }

    /// Like [`App::handle_web`], but invokes `provide_ctx` inside the
    /// request's reactive [`Owner`] so server functions and components can
    /// read Worker bindings (such as `worker::Env` via
    /// `leptos::prelude::provide_context`).
    ///
    /// # Errors
    ///
    /// Returns a [`worker::Error`] if creating the JavaScript `Response` or
    /// `Headers` object fails.
    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    pub async fn handle_web_with_context(
        &self,
        request: worker::web_sys::Request,
        provide_ctx: impl FnOnce(),
    ) -> worker::Result<worker::web_sys::Response> {
        let method_str = request.method();
        let method = parse_method(&method_str);
        let body_mode = if method == Method::HEAD {
            BodyMode::HeadOnly
        } else {
            BodyMode::Send
        };
        let url_str = request.url();
        let target = path_and_query_from_url(&url_str);
        let path = target.split_once('?').map_or(target, |(p, _)| p);

        #[cfg(feature = "tracing")]
        let _span = tracing::info_span!(
            "request",
            method = %method,
            path = path,
        )
        .entered();

        let lookup = if matches!(body_mode, BodyMode::HeadOnly) {
            Method::GET
        } else {
            method
        };

        if let Some(handler) = self.server_fns.get(&(path, lookup.clone())) {
            return self
                .handle_web_server_fn(
                    *handler,
                    lookup,
                    target,
                    path,
                    request,
                    body_mode,
                    provide_ctx,
                )
                .await;
        }

        if lookup != Method::GET {
            let reply = Reply::text("Method not allowed")
                .with_status(StatusCode::METHOD_NOT_ALLOWED);
            return reply_to_web_response(reply, body_mode, None);
        }

        if let Some(reply) = self.handle_static_get(path, target) {
            return reply_to_web_response(reply, body_mode, None);
        }

        #[cfg(feature = "islands-router")]
        let nav = if request
            .headers()
            .get("islands-router")
            .ok()
            .flatten()
            .is_some()
        {
            PageNav::IslandsRouter
        } else {
            PageNav::Full
        };
        #[cfg(not(feature = "islands-router"))]
        let nav = PageNav::Full;

        let shared_headers = Arc::new(LazyWorkerHeaders::lazy(request));
        let (reply, scope) = self
            .handle_worker_page(
                lookup,
                target,
                path,
                shared_headers,
                nav,
                provide_ctx,
            )
            .await;
        reply_to_web_response(reply, body_mode, scope)
    }

    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    #[expect(
        clippy::too_many_arguments,
        reason = "internal dispatch helper forwarding decomposed web Request parts"
    )]
    async fn handle_web_server_fn(
        &self,
        handler: crate::ServerFnHandler,
        lookup: Method,
        target: &str,
        path: &str,
        request: worker::web_sys::Request,
        body_mode: BodyMode,
        provide_ctx: impl FnOnce(),
    ) -> worker::Result<worker::web_sys::Response> {
        let load_headers = lookup != Method::GET
            || self.headers == crate::RequestHeaders::Always
            || self.parts;
        let (shared_headers, body) = if lookup == Method::GET {
            let shared = if load_headers {
                Arc::new(LazyWorkerHeaders::eager(header_map_from_web_headers(
                    &request.headers(),
                )))
            } else {
                Arc::new(LazyWorkerHeaders::lazy(request))
            };
            (shared, AxumBody::empty())
        } else {
            let headers = header_map_from_web_headers(&request.headers());
            let bytes =
                match read_web_body_with_policy(&request, &headers, self.body)
                    .await
                {
                    Ok(bytes) => bytes,
                    Err(refused) => {
                        return reply_to_web_response(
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
            .run_worker_server_fn(
                handler,
                lookup,
                target,
                path,
                shared_headers,
                body,
                provide_ctx,
            )
            .await;
        reply_to_web_response(reply, body_mode, scope)
    }

    /// Native-target stub for [`App::handle_web_with_context`] so
    /// `--all-features` checks compile on non-`wasm32` hosts.
    ///
    /// # Errors
    ///
    /// Always returns an error on non-`wasm32` targets.
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    pub async fn handle_web_with_context(
        &self,
        _request: worker::web_sys::Request,
        _provide_ctx: impl FnOnce(),
    ) -> worker::Result<worker::web_sys::Response> {
        ready(Err(worker::Error::RustError(
            "handle_web requires wasm32-unknown-unknown".to_owned(),
        )))
        .await
    }

    /// Handles one Cloudflare Workers [`worker::HttpRequest`], calling
    /// `provide_ctx` inside the request's reactive [`Owner`] so server
    /// functions and components can read Worker bindings (such as
    /// `worker::Env` via `leptos::prelude::provide_context`).
    pub async fn handle_worker_with_context(
        &self,
        request: worker::HttpRequest,
        provide_ctx: impl FnOnce(),
    ) -> Response<WorkerBody> {
        self.handle_http_request(request, provide_ctx).await
    }

    pub(crate) async fn handle_http_request<B>(
        &self,
        request: Request<B>,
        provide_ctx: impl FnOnce(),
    ) -> Response<WorkerBody>
    where
        B: HttpBody<Data = Bytes> + Unpin,
    {
        let (req_parts, req_body) = request.into_parts();
        let method = req_parts.method;
        let body_mode = if method == Method::HEAD {
            BodyMode::HeadOnly
        } else {
            BodyMode::Send
        };
        let target = req_parts
            .uri
            .path_and_query()
            .map_or("/", http::uri::PathAndQuery::as_str);
        let path = req_parts.uri.path();
        let headers = req_parts.headers;

        #[cfg(feature = "tracing")]
        let _span = tracing::info_span!(
            "request",
            method = %method,
            path = path,
        )
        .entered();

        let lookup = if matches!(body_mode, BodyMode::HeadOnly) {
            Method::GET
        } else {
            method
        };

        if let Some(handler) = self.server_fns.get(&(path, lookup.clone())) {
            return self
                .handle_worker_server_fn(
                    *handler,
                    lookup,
                    target,
                    path,
                    headers,
                    req_body,
                    body_mode,
                    provide_ctx,
                )
                .await;
        }

        if lookup != Method::GET {
            let reply = Reply::text("Method not allowed")
                .with_status(StatusCode::METHOD_NOT_ALLOWED);
            return reply_to_http(reply, body_mode, None);
        }

        if let Some(reply) = self.handle_static_get(path, target) {
            return reply_to_http(reply, body_mode, None);
        }

        #[cfg(feature = "islands-router")]
        let nav = if headers.contains_key("islands-router") {
            PageNav::IslandsRouter
        } else {
            PageNav::Full
        };
        #[cfg(not(feature = "islands-router"))]
        let nav = PageNav::Full;

        let shared_headers = Arc::new(LazyWorkerHeaders::eager(headers));
        let (reply, scope) = self
            .handle_worker_page(
                lookup,
                target,
                path,
                shared_headers,
                nav,
                provide_ctx,
            )
            .await;
        reply_to_http(reply, body_mode, scope)
    }

    fn handle_static_get(&self, path: &str, target: &str) -> Option<Reply> {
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

    #[expect(
        clippy::too_many_arguments,
        reason = "internal dispatch helper forwarding decomposed request parts"
    )]
    async fn handle_worker_server_fn<B>(
        &self,
        handler: crate::ServerFnHandler,
        lookup: Method,
        target: &str,
        path: &str,
        headers: HeaderMap,
        req_body: B,
        body_mode: BodyMode,
        provide_ctx: impl FnOnce(),
    ) -> Response<WorkerBody>
    where
        B: HttpBody<Data = Bytes> + Unpin,
    {
        let body = if lookup == Method::GET {
            AxumBody::empty()
        } else {
            match read_body_with_policy(req_body, &headers, self.body).await {
                Ok(bytes) => AxumBody::from(bytes),
                Err(refused) => {
                    return reply_to_http(refusal(refused), body_mode, None);
                }
            }
        };
        let shared_headers = Arc::new(LazyWorkerHeaders::eager(headers));
        let (reply, scope) = self
            .run_worker_server_fn(
                handler,
                lookup,
                target,
                path,
                shared_headers,
                body,
                provide_ctx,
            )
            .await;
        reply_to_http(reply, body_mode, scope)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal dispatch helper shared by HttpRequest and web_sys paths"
    )]
    async fn run_worker_server_fn(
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

    fn render_worker_stream(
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

    async fn handle_worker_page(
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

        let (slot, mode, status) = self.resolve_page_route(path, target);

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
            self.render_worker_stream(page.as_ref(), mode, nonce_ref)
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

        finish_worker_page(reply, mode, html, rewrite, scope, &overrides).await
    }

    fn resolve_page_route(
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

fn build_rewrite(
    split: Option<&crate::split::Split>,
    prefetch: Option<leptos::PrefetchLazyFn>,
    page_nonce: Option<String>,
) -> Option<Rewrite> {
    (prefetch.is_some() || page_nonce.is_some()).then(|| Rewrite {
        split: split.cloned().zip(prefetch),
        crossorigin: page_nonce.as_ref().map(|nonce| {
            (
                format!("crossorigin=\"{nonce}\""),
                format!("crossorigin=\"\" nonce=\"{nonce}\""),
            )
        }),
        nonce: page_nonce,
    })
}

fn drain_ready_chunks(
    owner: &Owner,
    stream: &mut Pin<Box<dyn Stream<Item = Bytes>>>,
) -> (Option<Bytes>, Vec<u8>, bool) {
    struct SyncWake(std::sync::atomic::AtomicBool);

    impl std::task::Wake for SyncWake {
        fn wake(self: Arc<Self>) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    let wake = Arc::new(SyncWake(std::sync::atomic::AtomicBool::new(false)));
    let waker = std::task::Waker::from(Arc::clone(&wake));
    let mut cx = Context::from_waker(&waker);
    let mut only: Option<Bytes> = None;
    let mut ready_buf: Vec<u8> = Vec::new();
    // Cap synchronous self-wakes (such as `leptos::task::tick().await` inside
    // `leptos_meta::inject_meta_context`) so a misbehaving future cannot spin.
    let mut self_wakes = 0u8;

    let ended = owner.with(|| {
        #[cfg(target_arch = "wasm32")]
        struct SyncQueueGuard;
        #[cfg(target_arch = "wasm32")]
        impl Drop for SyncQueueGuard {
            fn drop(&mut self) {
                let leftover = SYNC_QUEUE.with(|slot| slot.borrow_mut().take());
                if let Some(queue) = leftover {
                    for fut in queue {
                        worker::wasm_bindgen_futures::spawn_local(fut);
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _guard = {
            SYNC_QUEUE.with(|slot| {
                if slot.borrow().is_none() {
                    *slot.borrow_mut() =
                        Some(std::collections::VecDeque::new());
                }
            });
            SyncQueueGuard
        };

        loop {
            wake.0.store(false, std::sync::atomic::Ordering::Relaxed);
            match stream.as_mut().poll_next(&mut cx) {
                Poll::Ready(Some(chunk))
                    if only.is_none() && ready_buf.is_empty() =>
                {
                    only = Some(chunk);
                }
                Poll::Ready(Some(chunk)) => {
                    if let Some(first) = only.take() {
                        ready_buf.reserve(first.len() + chunk.len() + 64);
                        ready_buf.extend_from_slice(&first);
                    }
                    ready_buf.extend_from_slice(&chunk);
                }
                Poll::Ready(None) => break true,
                Poll::Pending => {
                    #[cfg(target_arch = "wasm32")]
                    let drained_any = {
                        let tasks = SYNC_QUEUE.with(|slot| {
                            slot.borrow_mut()
                                .as_mut()
                                .map(std::mem::take)
                                .unwrap_or_default()
                        });
                        let had = !tasks.is_empty();
                        for mut task in tasks {
                            let mut task_cx =
                                Context::from_waker(std::task::Waker::noop());
                            if task.as_mut().poll(&mut task_cx).is_pending() {
                                worker::wasm_bindgen_futures::spawn_local(task);
                            }
                        }
                        had
                    };
                    #[cfg(not(target_arch = "wasm32"))]
                    let drained_any = false;

                    if (drained_any
                        || wake.0.load(std::sync::atomic::Ordering::Relaxed))
                        && self_wakes < 8
                    {
                        self_wakes += 1;
                        continue;
                    }
                    break false;
                }
            }
        }
    });

    (only, ready_buf, ended)
}

async fn finish_worker_page(
    mut reply: Reply,
    mode: Mode,
    html: impl Stream<Item = String> + 'static,
    rewrite: Option<Rewrite>,
    scope: Scope,
    overrides: &WorkerOverrides,
) -> (Reply, Option<Scope>) {
    if mode == Mode::Async {
        let page = collect_html(&scope.owner, html, rewrite).await;
        overrides.apply(&mut reply);
        reply.body = Body::Full(page);
        return (reply, None);
    }

    let Body::Stream(mut stream) = page_body(html, rewrite) else {
        return (internal_error(), None);
    };

    let (mut only, mut ready_buf, mut ended) =
        drain_ready_chunks(&scope.owner, &mut stream);

    // When `leptos_meta::inject_meta_context` is active, it awaits one
    // `Executor::tick()` microtask before yielding the first HTML chunk.
    // Waiting for that first chunk (the shell, which must be ready before any
    // bytes can be sent anyway) lets synchronous pages finish into `Body::Full`
    // and use the direct `Uint8Array` `Response` path instead of a JS
    // `ReadableStream`, while real `<Suspense>` streams still start streaming
    // immediately once the shell arrives.
    if !ended && only.is_none() && ready_buf.is_empty() {
        match OwnerFuture::new(&scope.owner, stream.next()).await {
            Some(first) => {
                only = Some(first);
                let (more_only, more_buf, more_ended) =
                    drain_ready_chunks(&scope.owner, &mut stream);
                if let Some(chunk) = more_only {
                    if let Some(first) = only.take() {
                        ready_buf.extend_from_slice(&first);
                    }
                    ready_buf.extend_from_slice(&chunk);
                } else if !more_buf.is_empty() {
                    if let Some(first) = only.take() {
                        ready_buf.extend_from_slice(&first);
                    }
                    ready_buf.extend_from_slice(&more_buf);
                }
                ended = more_ended;
            }
            None => ended = true,
        }
    }

    overrides.apply(&mut reply);

    if ended {
        let body = only.unwrap_or_else(|| Bytes::from(ready_buf));
        reply.body = Body::Full(body);
        return (reply, None);
    }

    let prefix = if let Some(first) = only {
        vec![first]
    } else if !ready_buf.is_empty() {
        vec![Bytes::from(ready_buf)]
    } else {
        Vec::new()
    };
    reply.body =
        Body::Stream(Box::pin(futures::stream::iter(prefix).chain(stream)));
    (reply, Some(scope))
}

#[cfg_attr(
    not(any(
        test,
        all(target_arch = "wasm32", not(target_feature = "atomics"))
    )),
    expect(dead_code, reason = "used by handle_web on wasm32 and unit tests")
)]
fn parse_method(method: &str) -> Method {
    match method {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "HEAD" => Method::HEAD,
        "PUT" => Method::PUT,
        "DELETE" => Method::DELETE,
        "PATCH" => Method::PATCH,
        "OPTIONS" => Method::OPTIONS,
        other => Method::from_bytes(other.as_bytes()).unwrap_or(Method::GET),
    }
}

#[cfg_attr(
    not(any(
        test,
        all(target_arch = "wasm32", not(target_feature = "atomics"))
    )),
    expect(dead_code, reason = "used by handle_web on wasm32 and unit tests")
)]
fn path_and_query_from_url(url: &str) -> &str {
    let after_scheme = match url.find("://") {
        Some(idx) => &url[idx + 3..],
        None => url,
    };
    let rest = match after_scheme.find('/') {
        Some(idx) => &after_scheme[idx..],
        None => return "/",
    };
    match rest.find('#') {
        Some(idx) => &rest[..idx],
        None => rest,
    }
}

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
mod js_headers_bridge {
    use worker::wasm_bindgen::prelude::wasm_bindgen;

    #[wasm_bindgen(
        wasm_bindgen = worker::wasm_bindgen,
        inline_js = "
export function flatten_web_headers(h) {
  let out = '';
  for (const [k, v] of h) out += k + '\\0' + v + '\\0';
  return out;
}
"
    )]
    extern "C" {
        pub(crate) fn flatten_web_headers(
            h: &worker::web_sys::Headers,
        ) -> String;
    }
}

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
pub(crate) fn header_map_from_web_headers(
    from_headers: &worker::web_sys::Headers,
) -> HeaderMap {
    let flat = js_headers_bridge::flatten_web_headers(from_headers);
    let mut map = HeaderMap::new();
    let mut parts = flat.split('\0');
    while let (Some(key), Some(val)) = (parts.next(), parts.next()) {
        if key.is_empty() {
            break;
        }
        if let (Ok(name), Ok(value)) = (
            http::header::HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_str(val),
        ) {
            map.append(name, value);
        }
    }
    map
}

#[cfg(any(target_arch = "wasm32", test))]
struct ForwardWake(Arc<std::sync::Mutex<Option<std::task::Waker>>>);

#[cfg(any(target_arch = "wasm32", test))]
impl std::task::Wake for ForwardWake {
    fn wake(self: Arc<Self>) {
        if let Some(waker) = self.0.lock().ok().and_then(|mut s| s.take()) {
            waker.wake();
        }
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if let Some(waker) = self.0.lock().ok().and_then(|s| s.clone()) {
            waker.wake();
        }
    }
}

/// Wraps [`worker::Delay`] so polling it with a transient waker (such as
/// `Waker::noop()` during [`App::handle_web_js`]'s synchronous probe) never
/// loses the timer wake-up once a real executor (`future_to_promise`) takes
/// over. `worker::Delay` stores only the first waker passed to `poll`; the
/// forwarding waker delegates to whichever waker polled most recently.
#[cfg(target_arch = "wasm32")]
struct LiveDelay {
    inner: worker::Delay,
    slot: Arc<std::sync::Mutex<Option<std::task::Waker>>>,
    forward: std::task::Waker,
}

#[cfg(target_arch = "wasm32")]
impl LiveDelay {
    fn new(duration: std::time::Duration) -> Self {
        let slot = Arc::new(std::sync::Mutex::new(None));
        let forward =
            std::task::Waker::from(Arc::new(ForwardWake(Arc::clone(&slot))));
        Self {
            inner: worker::Delay::from(clamp_delay(duration)),
            slot,
            forward,
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl Future for LiveDelay {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if let Ok(mut guard) = this.slot.lock() {
            *guard = Some(cx.waker().clone());
        }
        let mut inner_cx = Context::from_waker(&this.forward);
        Pin::new(&mut this.inner).poll(&mut inner_cx)
    }
}

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
async fn read_web_body_with_policy(
    request: &worker::web_sys::Request,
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
    if declared.is_some() {
        let promise = request.array_buffer().map_err(|_| Refused::Failed)?;
        let future = worker::wasm_bindgen_futures::JsFuture::from(promise);
        let value = match policy.timeout {
            Some(timeout) => {
                let mut delay = std::pin::pin!(LiveDelay::new(timeout));
                let mut fut = std::pin::pin!(future);
                match futures::future::select(fut.as_mut(), delay.as_mut())
                    .await
                {
                    futures::future::Either::Left((res, _)) => {
                        res.map_err(|_| Refused::Failed)?
                    }
                    futures::future::Either::Right(((), _)) => {
                        return Err(Refused::TimedOut);
                    }
                }
            }
            None => future.await.map_err(|_| Refused::Failed)?,
        };
        let array = worker::js_sys::Uint8Array::new(&value);
        let len = usize::try_from(array.byte_length()).unwrap_or(usize::MAX);
        if len > policy.max_bytes {
            return Err(Refused::TooLarge);
        }
        return Ok(Bytes::from(array.to_vec()));
    }
    let Some(stream) = request.body() else {
        return Ok(Bytes::new());
    };
    let body = worker::Body::new(stream);
    read_body_with_policy(body, headers, policy).await
}

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
fn reply_to_web_response(
    mut reply: Reply,
    body_mode: BodyMode,
    scope: Option<Scope>,
) -> worker::Result<worker::web_sys::Response> {
    match reply.body {
        Body::Stream(_) if matches!(body_mode, BodyMode::Send) => {
            let http_resp = reply_to_http(reply, body_mode, scope);
            worker::IntoResponse::into_raw(http_resp)
                .map_err(|err| worker::Error::RustError(err.into().to_string()))
        }
        Body::Stream(_) => {
            let init = build_web_response_init(reply.status, &reply.headers)?;
            worker::web_sys::Response::new_with_opt_u8_array_and_init(
                None, &init,
            )
            .map_err(Into::into)
        }
        Body::Full(bytes) => {
            let allows_body = !reply.status.is_informational()
                && reply.status != StatusCode::NO_CONTENT
                && reply.status != StatusCode::NOT_MODIFIED;
            if allows_body
                && !reply.headers.contains_key(header::CONTENT_LENGTH)
            {
                reply.headers.insert(
                    header::CONTENT_LENGTH,
                    HeaderValue::from(bytes.len()),
                );
            }
            let init = build_web_response_init(reply.status, &reply.headers)?;
            if matches!(body_mode, BodyMode::HeadOnly) || bytes.is_empty() {
                return worker::web_sys::Response::new_with_opt_u8_array_and_init(
                    None, &init,
                )
                .map_err(Into::into);
            }
            // SAFETY: `Uint8Array::view` borrows `bytes` in Wasm linear memory
            // without reallocating; `new_with_opt_buffer_source_and_init`
            // synchronously copies the bytes into V8's Response buffer before
            // returning, while `bytes` stays live and untouched.
            let view = unsafe { worker::js_sys::Uint8Array::view(&bytes) };
            worker::web_sys::Response::new_with_opt_buffer_source_and_init(
                Some(&view),
                &init,
            )
            .map_err(Into::into)
        }
    }
}

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
fn build_web_response_init(
    status: StatusCode,
    headers: &HeaderMap,
) -> worker::Result<worker::web_sys::ResponseInit> {
    let web_headers = worker::web_sys::Headers::new()?;
    for (name, value) in headers {
        if let Ok(val) = std::str::from_utf8(value.as_bytes()) {
            web_headers.append(name.as_str(), val)?;
        }
    }
    let init = worker::web_sys::ResponseInit::new();
    init.set_status(status.as_u16());
    init.set_headers(&web_headers);
    Ok(init)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, Full};

    #[test]
    fn worker_body_full_has_exact_size_hint_and_single_frame() {
        let body = WorkerBody::full(Bytes::from_static(b"hello"));
        assert!(!body.is_end_stream());
        assert_eq!(body.size_hint().exact(), Some(5));
        let collected = futures::executor::block_on(body.collect())
            .expect("infallible")
            .to_bytes();
        assert_eq!(&collected[..], b"hello");
    }

    #[test]
    fn worker_body_empty_is_end_stream() {
        let body = WorkerBody::empty();
        assert!(body.is_end_stream());
        assert_eq!(body.size_hint().exact(), Some(0));
    }

    #[test]
    fn concurrent_interleaved_requests_isolate_headers_and_response_options() {
        use std::cell::Cell;

        struct YieldOnce(bool);
        impl Future for YieldOnce {
            type Output = ();
            fn poll(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<()> {
                if self.0 {
                    Poll::Ready(())
                } else {
                    self.0 = true;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            }
        }

        let app = App::new()
            .ssr(|| {
                let tag = crate::request_header("x-req-id")
                    .and_then(|v| v.to_str().ok().map(str::to_owned))
                    .unwrap_or_default();
                view! {
                    {Suspend::new(async move {
                        YieldOnce(false).await;
                        // Read headers again AFTER yielding across an interleaved request.
                        let after = crate::request_header("x-req-id")
                            .and_then(|v| v.to_str().ok().map(str::to_owned))
                            .unwrap_or_default();
                        if let Ok(val) = HeaderValue::from_str(&after) {
                            crate::use_response().insert_header(
                                http::HeaderName::from_static("x-echo"),
                                val,
                            );
                        }
                        format!("{tag}:{after}")
                    })}
                }
            })
            .mode(Mode::Async);

        let req_a = Request::builder()
            .uri("/")
            .header("x-req-id", "alpha")
            .body(Full::new(Bytes::new()))
            .expect("valid request");
        let req_b = Request::builder()
            .uri("/")
            .header("x-req-id", "beta")
            .body(Full::new(Bytes::new()))
            .expect("valid request");

        let seen = Cell::new(0usize);
        let (resp_a, resp_b) = futures::executor::block_on(async {
            futures::future::join(
                app.handle_http_request(req_a, || {
                    seen.set(seen.get() + 1);
                }),
                app.handle_http_request(req_b, || {
                    seen.set(seen.get() + 1);
                }),
            )
            .await
        });

        assert_eq!(seen.get(), 2);
        assert_eq!(resp_a.status(), StatusCode::OK);
        assert_eq!(resp_b.status(), StatusCode::OK);
        assert_eq!(
            resp_a.headers().get("x-echo").and_then(|v| v.to_str().ok()),
            Some("alpha")
        );
        assert_eq!(
            resp_b.headers().get("x-echo").and_then(|v| v.to_str().ok()),
            Some("beta")
        );

        let body_a = futures::executor::block_on(resp_a.into_body().collect())
            .expect("infallible")
            .to_bytes();
        let body_b = futures::executor::block_on(resp_b.into_body().collect())
            .expect("infallible")
            .to_bytes();
        assert!(
            std::str::from_utf8(&body_a)
                .expect("utf8")
                .contains("alpha:alpha")
        );
        assert!(
            std::str::from_utf8(&body_b)
                .expect("utf8")
                .contains("beta:beta")
        );
    }

    #[test]
    fn body_policy_enforces_max_bytes_and_bad_content_length() {
        let mut bad_headers = HeaderMap::new();
        bad_headers.insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_static("not-a-number"),
        );
        let err = futures::executor::block_on(read_body_with_policy(
            Full::new(Bytes::from_static(b"hi")),
            &bad_headers,
            BodyPolicy::default(),
        ));
        assert_eq!(err, Err(Refused::BadLength));

        let err = futures::executor::block_on(read_body_with_policy(
            Full::new(Bytes::from_static(b"0123456789")),
            &HeaderMap::new(),
            BodyPolicy {
                max_bytes: 4,
                timeout: None,
            },
        ));
        assert_eq!(err, Err(Refused::TooLarge));
    }

    #[test]
    fn get_server_fn_honors_request_headers_policy() {
        #[server(
            input = leptos::server_fn::codec::GetUrl,
            output = leptos::server_fn::codec::Json,
            endpoint = "worker_get_json"
        )]
        async fn worker_get_json() -> Result<String, ServerFnError> {
            ready(()).await;
            Ok("ok".to_owned())
        }

        let default_app = App::new().server_fn::<WorkerGetJson>();
        let req = Request::builder()
            .method(Method::GET)
            .uri("/api/worker_get_json")
            .header(header::ACCEPT, "text/html")
            .body(Full::new(Bytes::new()))
            .expect("request");
        let resp = futures::executor::block_on(
            default_app.handle_http_request(req, || {}),
        );
        assert_eq!(resp.status(), StatusCode::OK);
        let body = futures::executor::block_on(resp.into_body().collect())
            .expect("body")
            .to_bytes();
        assert_eq!(body.as_ref(), b"\"ok\"");

        let always_app = App::new()
            .request_headers(crate::RequestHeaders::Always)
            .server_fn::<WorkerGetJson>();
        let req = Request::builder()
            .method(Method::GET)
            .uri("/api/worker_get_json")
            .header(header::ACCEPT, "text/html")
            .body(Full::new(Bytes::new()))
            .expect("request");
        let resp = futures::executor::block_on(
            always_app.handle_http_request(req, || {}),
        );
        assert_eq!(resp.status(), StatusCode::FOUND);
        assert_eq!(
            resp.headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
    }

    #[test]
    fn url_target_and_method_parsing_avoid_allocations() {
        assert_eq!(path_and_query_from_url("https://example.com"), "/");
        assert_eq!(path_and_query_from_url("https://example.com/"), "/");
        assert_eq!(
            path_and_query_from_url("https://example.com/about?x=1#top"),
            "/about?x=1"
        );
        assert_eq!(path_and_query_from_url("/api/hello?a=b"), "/api/hello?a=b");
        assert_eq!(parse_method("GET"), Method::GET);
        assert_eq!(parse_method("POST"), Method::POST);
        assert_eq!(parse_method("HEAD"), Method::HEAD);
        assert_eq!(parse_method("CUSTOM").as_str(), "CUSTOM");
    }

    #[test]
    fn forward_wake_refreshes_waker_after_noop_poll() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountWake(Arc<AtomicUsize>);
        impl std::task::Wake for CountWake {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let slot = Arc::new(std::sync::Mutex::new(None));
        let forward =
            std::task::Waker::from(Arc::new(ForwardWake(Arc::clone(&slot))));

        // Poll 1: transient noop waker (like `handle_web_js`'s sync probe).
        *slot.lock().expect("lock") = Some(std::task::Waker::noop().clone());
        // Simulate `worker::Delay` capturing only the forwarding waker on poll 1.
        let captured = forward;

        // Poll 2: real executor takes over and registers a live waker.
        let woke = Arc::new(AtomicUsize::new(0));
        let live =
            std::task::Waker::from(Arc::new(CountWake(Arc::clone(&woke))));
        *slot.lock().expect("lock") = Some(live);

        // Timer fires later using the waker captured on poll 1.
        captured.wake();
        assert_eq!(woke.load(Ordering::SeqCst), 1);
    }
}
