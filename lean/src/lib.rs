//! A Leptos adapter for `wasi:http` (Preview 2) built around one rule:
//! cross the guest/host boundary as few times as possible.
//!
//! A buffered `GET` costs 8 host calls: `path-with-query`, `method`,
//! `fields.from-list`, `outgoing-response`, `outgoing-response.body`,
//! `outgoing-body.write`, `response-outparam.set`, one
//! `blocking-write-and-flush` and `outgoing-body.finish`.
//!
//! Request headers and body are only read from the host when a handler
//! needs them, and the route table is built once per component instance.
//!
//! Futures are polled inside the guest. A response that is ready without
//! waiting is sent in one write. A handler that waits on the host (see
//! [`host`]) costs one `poll` per wait, and whatever body has been produced
//! by then is flushed first, so slow responses stream.

mod exec;
pub mod host;
mod io;

use axum::body::Body as AxumBody;
use bytes::Bytes;
use futures::{FutureExt, Stream, StreamExt};
use http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode,
    header,
};
use io::{Sink, Source};
use leptos::prelude::*;
use leptos_router::location::RequestUrl;
use server_fn::{ServerFn, axum::AxumServerFnBackend};
use std::{
    cell::RefCell,
    collections::HashMap,
    future::{Future, ready},
    pin::Pin,
};
pub use wasi::http::types::{IncomingRequest, ResponseOutparam};

const HTML: &str = "text/html; charset=utf-8";

/// A response body: already in memory, or produced over time.
pub enum Body {
    Full(Bytes),
    Stream(Pin<Box<dyn Stream<Item = Bytes>>>),
}

/// A response.
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
}

impl Reply {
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

    pub fn text(body: impl Into<Bytes>) -> Self {
        Self::new(StatusCode::OK, "text/plain; charset=utf-8", body)
    }

    pub fn with_status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }
}

#[derive(Default)]
struct Overrides {
    status: Option<StatusCode>,
    headers: HeaderMap,
}

/// Lets a server function or a component change the response status and
/// headers. For a streamed page, changes made after the first flush are
/// too late to apply.
#[derive(Clone, Copy, Default)]
pub struct ResponseOptions(());

thread_local! {
    // Per-request state lives here, not in the reactive owner, so a request
    // that never changes its response allocates nothing for it.
    static OVERRIDES: RefCell<Option<Overrides>> = const { RefCell::new(None) };
}

impl ResponseOptions {
    fn edit(&self, change: impl FnOnce(&mut Overrides)) {
        OVERRIDES.with_borrow_mut(|overrides| {
            change(overrides.get_or_insert_with(Overrides::default))
        });
    }

    pub fn set_status(&self, status: StatusCode) {
        self.edit(|o| o.status = Some(status));
    }

    /// Replaces any header with this name.
    pub fn insert_header(&self, name: HeaderName, value: HeaderValue) {
        self.edit(|o| {
            o.headers.insert(name, value);
        });
    }

    /// Adds a header, keeping existing ones (for `set-cookie`).
    pub fn append_header(&self, name: HeaderName, value: HeaderValue) {
        self.edit(|o| {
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

    fn clear() {
        OVERRIDES.with_borrow_mut(|overrides| *overrides = None);
    }

    fn apply(reply: &mut Reply) {
        let Some(mut o) = OVERRIDES.with_borrow_mut(Option::take) else {
            return;
        };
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
}

/// The [`ResponseOptions`] of the request being handled.
pub fn use_response() -> ResponseOptions {
    ResponseOptions(())
}

/// The reactive scope a streamed reply must be polled in.
struct Scope {
    owner: Owner,
}

impl Scope {
    fn new() -> Self {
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
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RequestHeaders {
    /// Only for requests that carry a body. `GET` handlers see no headers.
    WithBody,
    /// For every request handled by a server function.
    Always,
}

/// The application: built once per component instance, reused per request.
pub struct App {
    server_fns: HashMap<(&'static str, Method), ServerFnHandler>,
    prefixes: Vec<(&'static str, RawHandler)>,
    shell: Option<Box<dyn Fn() -> AnyView>>,
    headers: RequestHeaders,
    cached: RefCell<Vec<(&'static str, Option<Bytes>)>>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        exec::init();
        Self {
            server_fns: HashMap::new(),
            prefixes: Vec::new(),
            shell: None,
            headers: RequestHeaders::WithBody,
            cached: RefCell::new(Vec::new()),
        }
    }

    pub fn request_headers(mut self, mode: RequestHeaders) -> Self {
        self.headers = mode;
        self
    }

    /// Registers a `#[server]` function at its own path and method.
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
    pub fn get(
        mut self,
        prefix: &'static str,
        handler: impl Fn(&str) -> Option<Reply> + 'static,
    ) -> Self {
        self.prefixes.push((prefix, Box::new(handler)));
        self
    }

    /// Renders every other `GET` with this Leptos shell.
    pub fn ssr<V: IntoView + 'static>(
        mut self,
        shell: impl Fn() -> V + 'static,
    ) -> Self {
        self.shell = Some(Box::new(move || shell().into_any()));
        self
    }

    /// Renders each of these exact targets once per component instance and
    /// serves the stored HTML afterwards. Only for pages whose output does
    /// not depend on the request, the time, or any other state;
    /// [`ResponseOptions`] are not applied to them.
    pub fn cache_ssr(self, targets: &[&'static str]) -> Self {
        self.cached
            .borrow_mut()
            .extend(targets.iter().map(|target| (*target, None)));
        self
    }

    /// Handles one request.
    pub fn handle(&self, request: IncomingRequest, out: ResponseOutparam) {
        let target = request.path_with_query().unwrap_or_default();
        let method = io::method(&request);
        let answer = self.respond(&request, &target, method);
        drop(request);
        let mut sink = Sink::new(out);
        match answer {
            Some((reply, scope)) => deliver(reply, scope, &mut sink),
            None => deliver(internal_error(), None, &mut sink),
        }
        exec::reset();
    }

    fn respond(
        &self,
        request: &dyn Source,
        target: &str,
        method: Method,
    ) -> Option<(Reply, Option<Scope>)> {
        ResponseOptions::clear();
        let path = target.split('?').next().unwrap_or_default();
        if let Some(handler) =
            self.server_fns.get(&(path, method.clone())).copied()
        {
            let has_body = !matches!(method, Method::GET | Method::HEAD);
            let mut req = Request::new(if has_body {
                AxumBody::from(request.body()?)
            } else {
                AxumBody::empty()
            });
            if has_body || self.headers == RequestHeaders::Always {
                *req.headers_mut() = request.headers();
            }
            *req.uri_mut() = target.parse().ok()?;
            *req.method_mut() = method;
            let scope = Scope::new();
            let response =
                exec::drive(Some(&scope.owner), handler(req), || {})?;
            let (parts, body) = response.into_parts();
            let mut chunks = body.into_data_stream();
            // A body that is one ready chunk needs no stream at all.
            let mut ready_chunks = Vec::new();
            let ended = scope.owner.with(|| {
                loop {
                    match chunks.next().now_or_never() {
                        Some(Some(chunk)) => ready_chunks.extend(chunk.ok()),
                        Some(None) => break true,
                        None => break false,
                    }
                }
            });
            let body = if ended && ready_chunks.len() <= 1 {
                Body::Full(ready_chunks.pop().unwrap_or_default())
            } else {
                let rest = chunks.filter_map(|chunk| ready(chunk.ok()));
                Body::Stream(Box::pin(
                    futures::stream::iter(ready_chunks).chain(rest),
                ))
            };
            let reply = Reply {
                status: parts.status,
                headers: parts.headers,
                body,
            };
            return Some((reply, Some(scope)));
        }
        if method != Method::GET {
            let reply = Reply::text("Method not allowed")
                .with_status(StatusCode::METHOD_NOT_ALLOWED);
            return Some((reply, None));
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
        let shell = self.shell.as_ref()?;
        let scope = Scope::new();
        let mut html = scope.owner.with(|| {
            provide_context(RequestUrl::new(target));
            shell().to_html_stream_in_order()
        });
        let Some(slot) = slot else {
            let mut reply = Reply::new(StatusCode::OK, HTML, Bytes::new());
            reply.body = Body::Stream(Box::pin(html.map(Bytes::from)));
            return Some((reply, Some(scope)));
        };
        let page = exec::drive(
            Some(&scope.owner),
            async {
                let mut page = String::new();
                while let Some(chunk) = html.next().await {
                    page.push_str(&chunk);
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

fn internal_error() -> Reply {
    Reply::text("Internal error").with_status(StatusCode::INTERNAL_SERVER_ERROR)
}

/// Where a reply's head and body go.
trait Output {
    fn started(&self) -> bool;
    fn start(&mut self, status: StatusCode, headers: &HeaderMap);
    fn write(&mut self, bytes: &[u8]);
    fn end(&mut self);
}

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
fn deliver(mut reply: Reply, scope: Option<Scope>, out: &mut dyn Output) {
    let body = std::mem::replace(&mut reply.body, Body::Full(Bytes::new()));
    let mut stream = match body {
        Body::Full(bytes) => {
            if scope.is_some() {
                ResponseOptions::apply(&mut reply);
            }
            out.start(reply.status, &reply.headers);
            out.write(&bytes);
            out.end();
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
    let ended = match &scope {
        Some(scope) => scope.owner.with(take_ready),
        None => take_ready(),
    };
    if ended {
        if scope.is_some() {
            ResponseOptions::apply(&mut reply);
        }
        out.start(reply.status, &reply.headers);
        out.write(only.as_deref().unwrap_or(&ready));
        out.end();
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
        out.start(error.status, &error.headers);
        out.write(b"Internal error");
        out.end();
        return;
    }
    flush(true);
    if finished.is_some() {
        out.borrow_mut().end();
    }
    drop(stream);
}

#[cfg(test)]
mod tests;
