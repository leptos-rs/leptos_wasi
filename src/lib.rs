//! A Leptos adapter for `wasi:http` (Preview 2) built around one rule:
//! cross the guest/host boundary as few times as possible.
//!
//! A buffered `GET` costs 9 host calls: `path-with-query`, `method`,
//! `fields.from-list`, `outgoing-response`, `outgoing-response.body`,
//! `outgoing-body.write`, `response-outparam.set`, one
//! `blocking-write-and-flush` and `outgoing-body.finish`.
//!
//! On the custom host in `host/` it costs none: the module exports a
//! mailbox in its memory, the host writes the method and target there
//! before `handle`, and a ready response is left there for the host to copy.
//! Other hosts never fill the mailbox, so the same component runs
//! unchanged on `wasmtime serve`.
//!
//! Request headers and body are only read from the host when a handler
//! needs them, and the route table is built once per component instance.
//!
//! Futures are polled inside the guest. A response that is ready without
//! waiting is sent in one write. A handler that waits on the host (see
//! [`host`]) costs one `poll` per wait, and whatever body has been produced
//! by then is flushed first, so slow responses stream.

mod assets;
#[cfg(feature = "wasi")]
mod direct;
#[cfg(feature = "wasi")]
mod exec;
mod forms;
#[cfg(feature = "wasi")]
pub mod host;
#[cfg(feature = "wasi")]
mod io;
mod request;
mod routes;
mod split;
#[cfg(feature = "wasip3")]
pub mod wasip3;
#[cfg(feature = "workers")]
pub mod workers;

pub use assets::{
    Assets, PathError, content_type, normalize as normalize_asset_path,
};
pub use request::{
    BodyPolicy, Refused, request_header, request_headers, with_headers,
};
pub use routes::{Mode, RouteError};

use axum::body::Body as AxumBody;
use bytes::Bytes;
#[cfg(feature = "wasi")]
use futures::FutureExt;
use futures::{Stream, StreamExt};
use http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode,
    header,
};
#[cfg(feature = "wasi")]
use io::Sink;
use leptos::prelude::*;
#[cfg(feature = "wasi")]
use leptos_router::location::RequestUrl;
#[cfg(feature = "wasi")]
use request::Held;
use routes::Table;
use server_fn::{ServerFn, axum::AxumServerFnBackend};
use split::Split;
#[cfg(feature = "wasi")]
use std::future::ready;
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    future::Future,
    pin::Pin,
    time::Duration,
};
#[cfg(feature = "wasi")]
pub use wasi::http::types::{IncomingRequest, ResponseOutparam};

pub(crate) const HTML: &str = "text/html; charset=utf-8";

/// A response body: already in memory, or produced over time.
#[non_exhaustive]
pub enum Body {
    /// The whole body, sent in one write.
    Full(Bytes),
    /// Chunks sent as they are produced; flushed whenever the guest waits.
    Stream(Pin<Box<dyn Stream<Item = Bytes>>>),
}

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full(bytes) => f.debug_tuple("Full").field(bytes).finish(),
            Self::Stream(_) => f.write_str("Stream(..)"),
        }
    }
}

/// A response.
#[derive(Debug)]
pub struct Reply {
    /// The status line.
    pub status: StatusCode,
    /// Response headers; `content-length` is added when the body is full.
    pub headers: HeaderMap,
    /// The body.
    pub body: Body,
}

impl Reply {
    /// A full reply with one `content-type` header.
    pub fn new(
        status: StatusCode,
        content_type: &'static str,
        body: impl Into<Bytes>,
    ) -> Self {
        let mut headers = HeaderMap::with_capacity(1);
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(content_type),
        );
        Self {
            status,
            headers,
            body: Body::Full(body.into()),
        }
    }

    /// A `200 OK` plain-text reply.
    pub fn text(body: impl Into<Bytes>) -> Self {
        Self::new(StatusCode::OK, "text/plain; charset=utf-8", body)
    }

    /// Replaces the status.
    #[must_use]
    pub fn with_status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }
}

#[derive(Default)]
pub(crate) struct Overrides {
    status: Option<StatusCode>,
    headers: HeaderMap,
}

/// Per-request [`Overrides`] stored on the reactive [`Owner`] under `workers`
/// or `wasip3` so concurrent interleaved requests in one instance never share
/// `thread_local!` response state.
#[cfg(any(feature = "workers", feature = "wasip3"))]
#[derive(Clone, Default)]
pub(crate) struct WorkerOverrides(
    std::sync::Arc<std::sync::Mutex<Option<Overrides>>>,
);

#[cfg(any(feature = "workers", feature = "wasip3"))]
impl WorkerOverrides {
    pub(crate) fn apply(&self, reply: &mut Reply) {
        let taken = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(o) = taken {
            apply_overrides(reply, o);
        }
    }
}

/// Lets a server function or a component change the response status and
/// headers. For a streamed page, changes made after the first flush are
/// too late to apply.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResponseOptions(());

#[cfg(feature = "wasi")]
thread_local! {
    // Per-request state lives here, not in the reactive owner, so a request
    // that never changes its response allocates nothing for it.
    static OVERRIDES: RefCell<Option<Overrides>> = const { RefCell::new(None) };
}

impl ResponseOptions {
    fn edit(change: impl FnOnce(&mut Overrides)) {
        #[cfg(any(feature = "workers", feature = "wasip3"))]
        if let Some(slot) = leptos::prelude::use_context::<WorkerOverrides>() {
            let mut guard = slot
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            change(guard.get_or_insert_with(Overrides::default));
            return;
        }
        #[cfg(feature = "wasi")]
        OVERRIDES.with_borrow_mut(|overrides| {
            change(overrides.get_or_insert_with(Overrides::default));
        });
        #[cfg(not(feature = "wasi"))]
        let _ = change;
    }

    /// Sets the response status.
    pub fn set_status(&self, status: StatusCode) {
        Self::edit(|o| o.status = Some(status));
    }

    /// Replaces any header with this name.
    pub fn insert_header(&self, name: HeaderName, value: HeaderValue) {
        Self::edit(|o| {
            o.headers.insert(name, value);
        });
    }

    /// Adds a header, keeping existing ones (for `set-cookie`).
    pub fn append_header(&self, name: HeaderName, value: HeaderValue) {
        Self::edit(|o| {
            o.headers.append(name, value);
        });
    }

    /// Responds with `302 Found` to `location`.
    pub fn redirect(&self, location: &str) {
        if let Ok(location) = HeaderValue::from_str(location) {
            self.set_status(StatusCode::FOUND);
            self.insert_header(header::LOCATION, location);
        }
    }

    #[cfg(feature = "wasi")]
    fn clear() {
        OVERRIDES.with_borrow_mut(|overrides| *overrides = None);
    }

    #[cfg(feature = "wasi")]
    fn apply(reply: &mut Reply) {
        let Some(o) = OVERRIDES.with_borrow_mut(Option::take) else {
            return;
        };
        apply_overrides(reply, o);
    }
}

#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
pub(crate) fn apply_overrides(reply: &mut Reply, mut o: Overrides) {
    if let Some(status) = o.status {
        reply.status = status;
    }
    let mut last = None;
    for (name, value) in o.headers.drain() {
        // `drain` yields the name once per run of equal names.
        match name.or(last.clone()) {
            Some(name) if last.as_ref() == Some(&name) => {
                reply.headers.append(name, value);
            }
            Some(name) => {
                last = Some(name.clone());
                reply.headers.insert(name, value);
            }
            None => {}
        }
    }
}

/// The [`ResponseOptions`] of the request being handled.
pub fn use_response() -> ResponseOptions {
    ResponseOptions(())
}

/// The reactive scope a streamed reply must be polled in.
#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
pub(crate) struct Scope {
    pub(crate) owner: Owner,
}

#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
impl Scope {
    pub(crate) fn new() -> Self {
        Self {
            owner: Owner::new(),
        }
    }
}

type ServerFnHandler =
    fn(
        Request<AxumBody>,
    ) -> Pin<Box<dyn Future<Output = Response<AxumBody>> + Send>>;
type RawHandler = Box<dyn Fn(&str) -> Option<Reply>>;

/// When request headers are fetched from the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequestHeaders {
    /// Only for requests that carry a body. `GET` handlers see no headers.
    WithBody,
    /// For every request handled by a server function.
    Always,
}

/// What [`App::nonce`] and [`App::csp`] turned on.
#[cfg(feature = "nonce")]
#[derive(Clone, Copy)]
enum Nonces {
    /// A nonce per page, no header.
    Plain,
    /// A nonce per page and this `Content-Security-Policy` template.
    Csp(&'static str),
}

/// What the shell's `<HydrationScripts>` hydrates, for
/// [`App::external_hydration_scripts`].
#[cfg(feature = "external-hydration")]
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hydration {
    /// The whole page: neither `islands` nor `islands_router` is set.
    Full,
    /// `islands=true`.
    Islands,
    /// `islands=true islands_router=true`.
    IslandsRouter,
}

type Page = Box<dyn Fn(Mode) -> leptos::tachys::ssr::StreamBuilder>;

/// The application: built once per component instance, reused per request.
pub struct App {
    server_fns: HashMap<(&'static str, Method), ServerFnHandler>,
    prefixes: Vec<(&'static str, RawHandler)>,
    assets: Vec<(&'static str, Assets)>,
    shell: Option<Box<dyn Fn() -> AnyView>>,
    /// Renders the shell with its concrete type: `AnyView` would wrap the
    /// document in a branch marker that lands before `<!DOCTYPE html>`.
    page: Option<Page>,
    headers: RequestHeaders,
    parts: bool,
    body: BodyPolicy,
    #[cfg(feature = "meta")]
    meta: bool,
    #[cfg(feature = "nonce")]
    nonce: Option<Nonces>,
    split: Option<Split>,
    cached: RefCell<Vec<(&'static str, Option<Bytes>)>>,
    routes: OnceCell<Option<Table>>,
    mode: Mode,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("server_fns", &self.server_fns.len())
            .field("prefixes", &self.prefixes.len())
            .field("assets", &self.assets.len())
            .field("ssr", &self.page.is_some())
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    /// An app with no routes: every request answers 404.
    pub fn new() -> Self {
        #[cfg(feature = "wasi")]
        exec::init();
        Self {
            server_fns: HashMap::new(),
            prefixes: Vec::new(),
            assets: Vec::new(),
            shell: None,
            page: None,
            headers: RequestHeaders::WithBody,
            parts: false,
            body: BodyPolicy::default(),
            #[cfg(feature = "meta")]
            meta: false,
            #[cfg(feature = "nonce")]
            nonce: None,
            split: None,
            cached: RefCell::new(Vec::new()),
            routes: OnceCell::new(),
            mode: Mode::OutOfOrder,
        }
    }

    /// How a page renders when no route sets a mode: in an app without a
    /// `<Router>`, and for unmatched paths. Defaults to
    /// [`Mode::OutOfOrder`], as in Leptos.
    #[must_use]
    pub fn mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// When request headers are fetched (default
    /// [`RequestHeaders::WithBody`]).
    #[must_use]
    pub fn request_headers(mut self, mode: RequestHeaders) -> Self {
        self.headers = mode;
        self
    }

    /// Provides `http::request::Parts` (with headers) to every server
    /// function and page, for code written against other integrations.
    /// Costs the header host calls on every request; prefer
    /// [`request_header`], which fetches headers only when called.
    #[must_use]
    pub fn provide_parts(mut self) -> Self {
        self.parts = true;
        self
    }

    /// Injects `leptos_meta` tags (`<Title>`, `<Meta>`, `<Stylesheet>`,
    /// `<Link>`, `<Html>` and `<Body>` attributes) into every page. The shell
    /// must render `<head>`; call `provide_meta_context()` in it. Pages are
    /// then delivered after one extra executor tick, with no extra host call.
    #[cfg(feature = "meta")]
    #[must_use]
    pub fn meta(mut self) -> Self {
        self.meta = true;
        self
    }

    /// Provides a fresh `leptos::nonce::Nonce` to every rendered page, for
    /// `HydrationScripts` and `use_nonce()`. Nonces come from `rand`'s
    /// thread RNG, which reseeds from the host once per 4096 nonces.
    /// Pages in [`App::cache_ssr`] get no nonce: a replayed nonce is useless.
    #[cfg(feature = "nonce")]
    #[must_use]
    pub fn nonce(mut self) -> Self {
        self.nonce.get_or_insert(Nonces::Plain);
        self
    }

    /// Like [`App::nonce`], and sends `Content-Security-Policy: policy` with
    /// every `{nonce}` in `policy` replaced by the page's nonce, for example
    /// `"script-src 'self' 'nonce-{nonce}' 'wasm-unsafe-eval'"`.
    #[cfg(feature = "nonce")]
    #[must_use]
    pub fn csp(mut self, policy: &'static str) -> Self {
        self.nonce = Some(Nonces::Csp(policy));
        self
    }

    /// Emits preload links for `#[lazy]` code the page renders, from the
    /// `__wasm_split_manifest.json` written by `cargo leptos build --split`
    /// (embed it with `include_str!`). `pkg` is the URL path the browser
    /// files are served under, for example `/pkg`. Leptos reads the manifest
    /// from disk itself, which a WASI component usually cannot.
    ///
    /// # Panics
    /// If `manifest` is not a split manifest; it is fixed at build time.
    #[must_use]
    pub fn split_manifest(mut self, pkg: &str, manifest: &str) -> Self {
        let split = Split::new(pkg, manifest, DEFAULT_SPLIT_LOADER)
            .unwrap_or_else(|error| {
                panic!("invalid split manifest: {}", error.0)
            });
        self.split = Some(split);
        self
    }

    /// Refuses request bodies larger than `bytes` with 413
    /// (default 16 MiB).
    #[must_use]
    pub fn max_body(mut self, bytes: usize) -> Self {
        self.body.max_bytes = bytes;
        self
    }

    /// Refuses with 408 a request body that has not fully arrived after
    /// `timeout`. Off by default: the host is the better place to bound a
    /// slow client, so treat this as defense in depth.
    #[must_use]
    pub fn body_timeout(mut self, timeout: Duration) -> Self {
        self.body.timeout = Some(timeout);
        self
    }

    /// Discovers the route table now and reports routes it cannot serve.
    /// Without this, the table is discovered on the first page request and
    /// unsupported routes are skipped (they answer 404).
    ///
    /// # Errors
    /// Every route the table cannot serve.
    pub fn validate_routes(self) -> Result<Self, Vec<RouteError>> {
        let errors = self
            .route_table()
            .map(|table| table.errors().to_vec())
            .unwrap_or_default();
        if errors.is_empty() {
            Ok(self)
        } else {
            Err(errors)
        }
    }

    pub(crate) fn route_table(&self) -> Option<&Table> {
        self.routes
            .get_or_init(|| {
                let table = self.shell.as_deref().and_then(Table::discover);
                // Discovery runs the shell; what it set is not a response.
                #[cfg(feature = "wasi")]
                ResponseOptions::clear();
                table
            })
            .as_ref()
    }

    /// Registers a `#[server]` function at its own path and method.
    #[must_use]
    pub fn server_fn<S>(mut self) -> Self
    where
        S: ServerFn<Server = AxumServerFnBackend> + 'static,
        S::Protocol: server_fn::Protocol<
                S,
                S::Output,
                S::Client,
                S::Server,
                S::Error,
                S::InputStreamError,
                S::OutputStreamError,
            >,
    {
        let method = <S::Protocol as server_fn::Protocol<
            S,
            S::Output,
            S::Client,
            S::Server,
            S::Error,
            S::InputStreamError,
            S::OutputStreamError,
        >>::METHOD;
        self.server_fns
            .insert((S::PATH, method), |req| Box::pin(S::run_on_server(req)));
        self
    }

    /// Registers a synchronous `GET` handler for every path under `prefix`.
    /// The handler receives the rest of the path, without the query string.
    #[must_use]
    pub fn get(
        mut self,
        prefix: &'static str,
        handler: impl Fn(&str) -> Option<Reply> + 'static,
    ) -> Self {
        self.prefixes.push((prefix, Box::new(handler)));
        self
    }

    /// Serves `GET` and `HEAD` under `prefix` (for example `/pkg`) from
    /// `assets`. Requests outside the prefix pay nothing for it.
    #[must_use]
    pub fn assets(mut self, prefix: &'static str, assets: Assets) -> Self {
        self.assets.push((prefix.trim_end_matches('/'), assets));
        self
    }

    /// Serves the `<HydrationScripts>` bootstrap as a cacheable file at
    /// `{root}/__leptos_hydration.{hash}.js` instead of inlining ~13 KB of
    /// static JS into every page. `options`, `hydration` and `root` must
    /// match the shell's `<HydrationScripts>` props (`root` is `""` when
    /// the prop is unset).
    ///
    /// The script is always requested from the page's own origin, at the
    /// path of `root`: a host in `root` (a CDN for the JS and wasm files)
    /// does not apply to it. A `root` whose path cannot be matched
    /// reliably (relative, or with `.` segments, a query or a fragment)
    /// is not registered and stays inline.
    ///
    /// One configuration per component instance: the first call wins, and
    /// a `<HydrationScripts>` with different props keeps its inline script.
    /// Needs `leptos` patched to `vendor/leptos`.
    #[cfg(feature = "external-hydration")]
    #[must_use]
    pub fn external_hydration_scripts(
        self,
        options: &leptos::config::LeptosOptions,
        hydration: Hydration,
        root: &str,
    ) -> Self {
        leptos::hydration::register_external_hydration_script(
            options,
            !matches!(hydration, Hydration::Full),
            matches!(hydration, Hydration::IslandsRouter),
            root,
        );
        self
    }

    /// Renders every other `GET` with this Leptos shell.
    #[must_use]
    pub fn ssr<V: IntoView + 'static>(
        mut self,
        shell: impl Fn() -> V + 'static,
    ) -> Self {
        let shell = std::rc::Rc::new(shell);
        let discover = std::rc::Rc::clone(&shell);
        self.shell = Some(Box::new(move || discover().into_any()));
        self.page = Some(Box::new(move |mode| render(shell(), mode)));
        // `<Redirect>` writes this request's response options, which live
        // outside the reactive tree, so one process-wide hook serves all.
        leptos_router::components::set_default_server_redirect(|path| {
            use_response().redirect(path);
        });
        self
    }

    /// Renders each of these exact targets once per component instance and
    /// serves the stored HTML afterwards. Only for pages whose output does
    /// not depend on the request, the time, or any other state;
    /// [`ResponseOptions`] are not applied to them.
    #[must_use]
    pub fn cache_ssr(self, targets: &[&'static str]) -> Self {
        self.cached
            .borrow_mut()
            .extend(targets.iter().map(|target| (*target, None)));
        self
    }

    /// Handles one request.
    #[cfg(feature = "wasi")]
    pub fn handle(&self, request: IncomingRequest, out: ResponseOutparam) {
        if let Some(direct) = direct::take_request() {
            request::begin_direct(
                Held::Wasi(request),
                direct.headers,
                direct.body,
            );
            let mut out = direct::Direct::new(Sink::new(out));
            self.serve(direct.target, direct.method, &mut out);
            exec::reset();
            out.finish();
            // The custom host releases the request; a drop would be a call.
            std::mem::forget(request::end());
            return;
        }
        let target = request.path_with_query().unwrap_or_default();
        let method = io::method(&request);
        request::begin(Held::Wasi(request));
        self.serve(&target, method, &mut Sink::new(out));
        exec::reset();
        drop(request::end());
    }

    /// Answers the current request into `out`.
    #[cfg(feature = "wasi")]
    fn serve(&self, target: &str, method: Method, out: &mut dyn Output) {
        #[cfg(feature = "tracing")]
        let _span = tracing::info_span!(
            "request",
            method = %method,
            path = target.split('?').next().unwrap_or_default(),
        )
        .entered();
        let head = method == Method::HEAD;
        let answer = self.respond(target, method);
        let out: &mut dyn Output = if head { &mut HeadOnly(out) } else { out };
        #[cfg(feature = "tracing")]
        let out = &mut Traced(out);
        match answer {
            Some((reply, scope)) => deliver(reply, scope.as_ref(), out),
            None => deliver(internal_error(), None, out),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the request dispatch order reads best in one place"
    )]
    #[cfg(feature = "wasi")]
    fn respond(
        &self,
        target: &str,
        method: Method,
    ) -> Option<(Reply, Option<Scope>)> {
        ResponseOptions::clear();
        let path = target.split('?').next().unwrap_or_default();
        let get = matches!(method, Method::GET | Method::HEAD);
        let route = if method == Method::HEAD {
            Method::GET
        } else {
            method.clone()
        };
        if let Some(handler) = self.server_fns.get(&(path, route)).copied() {
            let load_headers =
                !get || self.headers == RequestHeaders::Always || self.parts;
            let (body, req_headers, inline_html) = if !get && load_headers {
                match request::read_post_headers_and_body(self.body) {
                    Ok((headers, bytes, may_html)) => {
                        (AxumBody::from(bytes), Some(headers), may_html)
                    }
                    Err(refused) => return Some((refusal(refused), None)),
                }
            } else {
                let body = if get {
                    AxumBody::empty()
                } else {
                    match request::read_body(self.body) {
                        Ok(bytes) => AxumBody::from(bytes),
                        Err(refused) => return Some((refusal(refused), None)),
                    }
                };
                let headers = load_headers.then(request::headers_for_request);
                let may_html =
                    load_headers && request::inline_may_accept_html();
                (body, headers, may_html)
            };
            let mut req = Request::new(body);
            if let Some(headers) = req_headers {
                *req.headers_mut() = headers;
            }
            *req.uri_mut() = target.parse().ok()?;
            let parts = self.parts.then(|| parts(target, &method)).flatten();
            *req.method_mut() = method;
            #[cfg(feature = "tracing")]
            let _span = tracing::info_span!("server_fn", path).entered();
            let scope = Scope::new();
            if let Some(parts) = parts {
                scope.owner.with(|| provide_context(parts));
            }
            let response =
                exec::drive(Some(&scope.owner), handler(req), || {})?;
            let (parts, body) = response.into_parts();
            let mut reply = Reply {
                status: parts.status,
                headers: parts.headers,
                body: Body::Full(Bytes::new()),
            };
            // A status the function set (say a 400 for invalid input) must
            // be seen before a form post's success becomes a redirect.
            // server_fn has already redirected a form post to its referer:
            // a set success status keeps that redirect, an error drops it.
            let redirect = reply.status.is_redirection().then(|| {
                (reply.status, reply.headers.get(header::LOCATION).cloned())
            });
            ResponseOptions::apply(&mut reply);
            if let Some((status, location)) = redirect {
                if reply.status.is_success() {
                    reply.status = status;
                } else if !reply.status.is_redirection()
                    && reply.headers.get(header::LOCATION) == location.as_ref()
                {
                    reply.headers.remove(header::LOCATION);
                }
            }
            if request::headers_loaded() || inline_html {
                with_headers(|headers| {
                    forms::apply(
                        &mut reply.status,
                        &mut reply.headers,
                        headers,
                    );
                });
            } else if reply.status.is_redirection() {
                // Not a form post, but the target is still made same-origin.
                forms::apply(
                    &mut reply.status,
                    &mut reply.headers,
                    &HeaderMap::new(),
                );
            }
            // A body that is one ready chunk needs no stream or Vec at all.
            let mut body = body;
            let mut first: Option<Bytes> = None;
            let mut ready_chunks: Vec<Bytes> = Vec::new();
            let ended = scope.owner.with(|| {
                let mut cx =
                    std::task::Context::from_waker(std::task::Waker::noop());
                loop {
                    match axum::body::HttpBody::poll_frame(
                        Pin::new(&mut body),
                        &mut cx,
                    ) {
                        std::task::Poll::Ready(Some(Ok(frame))) => {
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
                        std::task::Poll::Ready(Some(Err(_))) => {}
                        std::task::Poll::Ready(None) => break true,
                        std::task::Poll::Pending => break false,
                    }
                }
            });
            let body = if ended && ready_chunks.is_empty() {
                Body::Full(first.unwrap_or_default())
            } else {
                if let Some(prev) = first {
                    ready_chunks.push(prev);
                }
                let rest = body
                    .into_data_stream()
                    .filter_map(|chunk| ready(chunk.ok()));
                Body::Stream(Box::pin(
                    futures::stream::iter(ready_chunks).chain(rest),
                ))
            };
            reply.body = body;
            return Some((reply, Some(scope)));
        }
        if !get {
            let reply = Reply::text("Method not allowed")
                .with_status(StatusCode::METHOD_NOT_ALLOWED);
            return Some((reply, None));
        }
        #[cfg(feature = "external-hydration")]
        if let Some(body) = leptos::hydration::external_hydration_script(path) {
            let mut reply = Reply::new(
                StatusCode::OK,
                "text/javascript; charset=utf-8",
                Bytes::from_static(body.as_bytes()),
            );
            // The URL carries a hash of the body.
            reply.headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            return Some((reply, None));
        }
        for (prefix, assets) in &self.assets {
            if let Some(rest) = path.strip_prefix(prefix)
                && let Some(rest) = rest.strip_prefix('/')
            {
                return Some((assets.serve(rest), None));
            }
        }
        for (prefix, handler) in &self.prefixes {
            if let Some(rest) = path.strip_prefix(prefix) {
                let rest = rest.strip_prefix('/').unwrap_or(rest);
                if let Some(reply) = handler(rest) {
                    return Some((reply, None));
                }
            }
        }
        let slot = self.cached.borrow().iter().position(|(t, _)| *t == target);
        if let Some(slot) = slot
            && let Some(html) = &self.cached.borrow()[slot].1
        {
            return Some((
                Reply::new(StatusCode::OK, HTML, html.clone()),
                None,
            ));
        }
        let page = self.page.as_ref()?;
        let found = slot
            .is_none()
            .then(|| self.route_table().map(|table| table.find(path)))
            .flatten();
        let unmatched = matches!(found, Some(None));
        // A cached page is collected anyway: in order, without the
        // out-of-order templates and scripts.
        let mode = match (slot, found) {
            (Some(_), _) => Mode::InOrder,
            (None, Some(Some(mode))) => mode,
            (None, _) => self.mode,
        };
        let status = if unmatched {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::OK
        };
        let parts = self.parts.then(|| parts(target, &method)).flatten();
        let scope = Scope::new();
        #[cfg(feature = "nonce")]
        let (mut policy, mut page_nonce) = (None, None);
        let mut prefetch = None;
        // Cached pages skip the header check; they replay the same bytes
        // to navigations, which the islands router diffs like any page.
        #[cfg(feature = "islands-router")]
        let navigation =
            slot.is_none() && request::has_header("islands-router");
        // The islands router swaps in the whole page, so it gets no
        // fallbacks or out-of-order templates.
        #[cfg(feature = "islands-router")]
        let mode = if navigation && mode == Mode::OutOfOrder {
            Mode::InOrder
        } else {
            mode
        };
        #[cfg(feature = "tracing")]
        let _span = tracing::info_span!("render", mode = ?mode).entered();
        let html = scope.owner.with(|| {
            provide_context(RequestUrl::new(target));
            #[cfg(feature = "islands-router")]
            if navigation {
                provide_context(leptos::hydration::IslandsRouterNavigation);
            }
            if let Some(split) = &self.split {
                prefetch = Some(split.provide());
            }
            #[cfg(feature = "nonce")]
            if let (Some(nonces), None) = (self.nonce, slot) {
                let nonce = leptos::nonce::Nonce::new();
                if let Nonces::Csp(template) = nonces {
                    policy = HeaderValue::from_str(
                        &template.replace("{nonce}", &nonce),
                    )
                    .ok();
                }
                page_nonce = Some(nonce.to_string());
                provide_context(nonce);
            }
            if let Some(parts) = parts {
                provide_context(parts);
            }
            #[cfg(feature = "meta")]
            if self.meta {
                let (meta, output) = leptos_meta::ServerMetaContext::new();
                provide_context(meta);
                let html = page(mode);
                return futures::future::Either::Right(
                    futures::stream::once(output.inject_meta_context(html))
                        .flatten(),
                );
            }
            #[cfg(feature = "meta")]
            return futures::future::Either::Left(page(mode));
            #[cfg(not(feature = "meta"))]
            page(mode)
        });
        #[cfg(not(feature = "nonce"))]
        let page_nonce: Option<String> = None;
        let mut rewrite =
            (prefetch.is_some() || page_nonce.is_some()).then(|| {
                Rewrite {
                    split: self.split.clone().zip(prefetch),
                    crossorigin: page_nonce.as_ref().map(|nonce| {
                        // Leptos 0.8 `HydrationScripts` puts the nonce in
                        // `crossorigin`; move it to `nonce`, CORS anonymous.
                        (
                            format!("crossorigin=\"{nonce}\""),
                            format!("crossorigin=\"\" nonce=\"{nonce}\""),
                        )
                    }),
                    nonce: page_nonce,
                }
            });
        let Some(slot) = slot else {
            let mut reply = Reply::new(status, HTML, Bytes::new());
            #[cfg(feature = "nonce")]
            if let Some(policy) = policy {
                reply
                    .headers
                    .insert(header::CONTENT_SECURITY_POLICY, policy);
            }
            reply.body = if mode == Mode::Async {
                // One chunk once everything has loaded, so headers set by
                // resources still apply.
                page_body(futures::stream::once(html.collect()), rewrite)
            } else {
                page_body(html, rewrite)
            };
            return Some((reply, Some(scope)));
        };
        let page = exec::drive(
            Some(&scope.owner),
            async {
                let mut html = std::pin::pin!(html);
                let mut page = String::new();
                while let Some(chunk) = html.next().await {
                    match &mut rewrite {
                        Some(rewrite) => page.push_str(&rewrite.chunk(chunk)),
                        None => page.push_str(&chunk),
                    }
                }
                page
            },
            || {},
        )?;
        let page = Bytes::from(page);
        self.cached.borrow_mut()[slot].1 = Some(page.clone());
        Some((Reply::new(StatusCode::OK, HTML, page), None))
    }
}

/// `http::request::Parts` for code written against other integrations.
#[cfg(feature = "wasi")]
fn parts(target: &str, method: &Method) -> Option<http::request::Parts> {
    let (mut parts, ()) = Request::builder()
        .method(method.clone())
        .uri(target)
        .body(())
        .ok()?
        .into_parts();
    parts.headers = request_headers();
    Some(parts)
}

/// `Mode::Async` streams in order; the caller collects the stream.
fn render(
    view: impl IntoView,
    mode: Mode,
) -> leptos::tachys::ssr::StreamBuilder {
    let out_of_order = mode == Mode::OutOfOrder;
    #[cfg(feature = "islands-router")]
    return if out_of_order {
        view.to_html_stream_out_of_order_branching()
    } else {
        view.to_html_stream_in_order_branching()
    };
    #[cfg(not(feature = "islands-router"))]
    if out_of_order {
        view.to_html_stream_out_of_order()
    } else {
        view.to_html_stream_in_order()
    }
}

#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
pub(crate) fn page_body(
    html: impl Stream<Item = String> + 'static,
    rewrite: Option<Rewrite>,
) -> Body {
    match rewrite {
        None => Body::Stream(Box::pin(html.map(Bytes::from))),
        Some(mut rewrite) => Body::Stream(Box::pin(
            html.map(move |chunk| Bytes::from(rewrite.chunk(chunk))),
        )),
    }
}

/// Per-page edits to the rendered HTML, only built when a feature needs one.
#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
pub(crate) struct Rewrite {
    pub(crate) split: Option<(Split, leptos::PrefetchLazyFn)>,
    pub(crate) crossorigin: Option<(String, String)>,
    pub(crate) nonce: Option<String>,
}

#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
impl Rewrite {
    /// Applies every edit in one scan of `<head>` and at most one copy.
    pub(crate) fn chunk(&mut self, chunk: String) -> String {
        // The first chunk holds `<head>`; lazy modules requested later
        // (inside `<Suspense>`) get no preload link.
        let links = self
            .split
            .take()
            .map(|(split, prefetch)| {
                split.links(&prefetch, self.nonce.as_deref())
            })
            .filter(|links| !links.is_empty());
        if links.is_none() && self.crossorigin.is_none() {
            return chunk;
        }
        let head_end = memchr::memmem::find(chunk.as_bytes(), b"</head>");
        let mut out: Option<String> = None;
        let mut copied = 0;
        // `HydrationScripts` belongs in `<head>`: once it has ended, the
        // rest of the page is not scanned.
        if let Some((wrong, right)) = &self.crossorigin {
            let head = &chunk.as_bytes()[..head_end.unwrap_or(chunk.len())];
            for at in memchr::memmem::find_iter(head, wrong.as_bytes()) {
                splice(&mut out, chunk.len(), &chunk[copied..at], right);
                copied = at + wrong.len();
            }
            if head_end.is_some() {
                self.crossorigin = None;
            }
        }
        if let (Some(links), Some(at)) = (links, head_end) {
            splice(&mut out, chunk.len(), &chunk[copied..at], &links);
            copied = at;
        }
        match out {
            Some(mut out) => {
                out.push_str(&chunk[copied..]);
                out
            }
            None => chunk,
        }
    }
}

/// Appends `kept` then `insert` to the rewritten chunk, starting it if needed.
#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
fn splice(out: &mut Option<String>, capacity: usize, kept: &str, insert: &str) {
    let out = out.get_or_insert_with(|| String::with_capacity(capacity + 256));
    out.push_str(kept);
    out.push_str(insert);
}

#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
pub(crate) fn internal_error() -> Reply {
    Reply::text("Internal error").with_status(StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(any(feature = "wasi", feature = "workers", feature = "wasip3"))]
pub(crate) fn refusal(refused: Refused) -> Reply {
    let message = match refused {
        Refused::BadLength => "Invalid Content-Length",
        Refused::TooLarge => "Request body too large",
        Refused::TimedOut => "Request body timed out",
        Refused::Failed => "Request body could not be read",
    };
    Reply::text(message).with_status(refused.status())
}

/// The split loader `cargo leptos build --split` writes when file hashing is
/// off; hashing needs `current_exe()`, which WASI does not have.
const DEFAULT_SPLIT_LOADER: &str = "__wasm_split.______________________.js";

/// Answers `HEAD`: the head of the `GET` response, without its body.
#[cfg(feature = "wasi")]
struct HeadOnly<'a>(&'a mut dyn Output);

#[cfg(feature = "wasi")]
impl Output for HeadOnly<'_> {
    fn started(&self) -> bool {
        self.0.started()
    }
    fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
        self.0.start(status, headers);
    }
    fn write(&mut self, _: &[u8]) {}
    fn end(&mut self) {
        self.0.end();
    }
    fn send(&mut self, status: StatusCode, headers: &HeaderMap, _: Bytes) {
        self.0.send(status, headers, Bytes::new());
    }
}

/// Records the response status on the request span.
#[cfg(all(feature = "wasi", feature = "tracing"))]
struct Traced<'a>(&'a mut dyn Output);

#[cfg(all(feature = "wasi", feature = "tracing"))]
impl Output for Traced<'_> {
    fn started(&self) -> bool {
        self.0.started()
    }
    fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
        tracing::info!(status = status.as_u16(), "response");
        self.0.start(status, headers);
    }
    fn write(&mut self, bytes: &[u8]) {
        self.0.write(bytes);
    }
    fn end(&mut self) {
        self.0.end();
    }
    fn send(&mut self, status: StatusCode, headers: &HeaderMap, body: Bytes) {
        tracing::info!(status = status.as_u16(), "response");
        self.0.send(status, headers, body);
    }
}

/// Where a reply's head and body go.
#[cfg(feature = "wasi")]
trait Output {
    fn started(&self) -> bool;
    fn start(&mut self, status: StatusCode, headers: &HeaderMap);
    fn write(&mut self, bytes: &[u8]);
    fn end(&mut self);
    /// A whole response at once.
    fn send(&mut self, status: StatusCode, headers: &HeaderMap, body: Bytes) {
        self.start(status, headers);
        if !body.is_empty() {
            self.write(&body);
        }
        self.end();
    }
}

#[cfg(feature = "wasi")]
impl Output for Sink {
    fn started(&self) -> bool {
        Sink::started(self)
    }
    fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
        Sink::start(self, status, headers);
    }
    fn write(&mut self, bytes: &[u8]) {
        Sink::write(self, bytes);
    }
    fn end(&mut self) {
        self.finish();
    }
}

/// Sends a reply. A body that is ready without waiting goes out in one
/// write; otherwise what exists is flushed each time the guest has to wait.
#[cfg(feature = "wasi")]
fn deliver(mut reply: Reply, scope: Option<&Scope>, out: &mut dyn Output) {
    let body = std::mem::replace(&mut reply.body, Body::Full(Bytes::new()));
    let mut stream = match body {
        Body::Full(bytes) => {
            if scope.is_some() {
                ResponseOptions::apply(&mut reply);
            }
            out.send(reply.status, &reply.headers, bytes);
            return;
        }
        Body::Stream(stream) => stream,
    };
    // Take whatever the stream has without waiting. A body that ends here
    // skips the executor, and a single chunk is written without a copy.
    let mut only = None;
    let mut ready = Vec::new();
    let mut take_ready = || loop {
        match stream.next().now_or_never() {
            Some(Some(chunk)) if only.is_none() && ready.is_empty() => {
                only = Some(chunk);
            }
            Some(Some(chunk)) => {
                if let Some(first) = only.take() {
                    ready.extend_from_slice(&first);
                }
                ready.extend_from_slice(&chunk);
            }
            Some(None) => break true,
            None => break false,
        }
    };
    let ended = match scope {
        Some(scope) => scope.owner.with(take_ready),
        None => take_ready(),
    };
    if ended {
        if scope.is_some() {
            ResponseOptions::apply(&mut reply);
        }
        let body = only.unwrap_or_else(|| ready.into());
        out.send(reply.status, &reply.headers, body);
        return;
    }
    if let Some(first) = only {
        ready.extend_from_slice(&first);
    }
    let buffer = RefCell::new(ready);
    let reply = RefCell::new(reply);
    let out = RefCell::new(out);
    let flush = |force: bool| {
        let mut buffer = buffer.borrow_mut();
        let mut out = out.borrow_mut();
        if buffer.is_empty() && !force {
            return;
        }
        if !out.started() {
            let mut reply = reply.borrow_mut();
            if scope.is_some() {
                ResponseOptions::apply(&mut reply);
            }
            out.start(reply.status, &reply.headers);
        }
        out.write(&buffer);
        buffer.clear();
    };
    let finished = exec::drive(
        scope.as_ref().map(|scope| &scope.owner),
        async {
            while let Some(chunk) = stream.next().await {
                buffer.borrow_mut().extend_from_slice(&chunk);
            }
        },
        || flush(false),
    );
    if finished.is_none() && !out.borrow().started() {
        let mut out = out.borrow_mut();
        let error = internal_error();
        out.send(
            error.status,
            &error.headers,
            Bytes::from_static(b"Internal error"),
        );
        return;
    }
    if finished.is_some() && !out.borrow().started() {
        let mut reply = reply.into_inner();
        if scope.is_some() {
            ResponseOptions::apply(&mut reply);
        }
        let body = Bytes::from(buffer.into_inner());
        out.into_inner().send(reply.status, &reply.headers, body);
        drop(stream);
        return;
    }
    flush(true);
    if finished.is_some() {
        out.borrow_mut().end();
    }
    drop(stream);
}

#[cfg(all(test, feature = "wasi"))]
mod tests;
