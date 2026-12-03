//! A Leptos adapter for `wasi:http` (Preview 2) built around one rule:
//! cross the guest/host boundary as few times as possible.
//!
//! A buffered `GET` costs 8 host calls: `path-with-query`, `method`,
//! `fields.from-list`, `outgoing-response`, `outgoing-response.body`,
//! `outgoing-body.write`, `response-outparam.set`, one
//! `blocking-write-and-flush` and `outgoing-body.finish`.
//!
//! Request headers and body are only read from the host when a handler
//! needs them, futures are polled inline before any pollable is created,
//! and the route table is built once per component instance.

mod exec;
mod io;

use axum::body::Body;
use bytes::Bytes;
use futures::StreamExt;
use http::{
    HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header,
};
use http_body_util::BodyExt;
use leptos::prelude::*;
use leptos_router::location::RequestUrl;
use server_fn::{ServerFn, axum::AxumServerFnBackend};
use std::{cell::RefCell, collections::HashMap, future::Future, pin::Pin};
pub use wasi::http::types::{IncomingRequest, ResponseOutparam};

/// A response that is already fully in memory.
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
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
            body: body.into(),
        }
    }

    pub fn text(body: impl Into<Bytes>) -> Self {
        Self::new(StatusCode::OK, "text/plain; charset=utf-8", body)
    }
}

type ServerFnHandler =
    fn(Request<Body>) -> Pin<Box<dyn Future<Output = Response<Body>> + Send>>;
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
    /// not depend on the request, the time, or any other state.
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
        let path = target.split('?').next().unwrap_or_default();
        let reply = self
            .dispatch(&request, &target, path, method)
            .unwrap_or_else(|| {
                Reply::text("Internal error")
                    .with_status(StatusCode::INTERNAL_SERVER_ERROR)
            });
        drop(request);
        io::send(out, reply);
    }

    fn dispatch(
        &self,
        request: &IncomingRequest,
        target: &str,
        path: &str,
        method: Method,
    ) -> Option<Reply> {
        if let Some((_, handler)) = self
            .server_fns
            .get_key_value(&(path, method.clone()))
            .map(|(k, v)| (k, *v))
        {
            let has_body = !matches!(method, Method::GET | Method::HEAD);
            let mut req = Request::new(if has_body {
                Body::from(io::read_body(request)?)
            } else {
                Body::empty()
            });
            if has_body || self.headers == RequestHeaders::Always {
                *req.headers_mut() = io::read_headers(request);
            }
            *req.uri_mut() = target.parse().ok()?;
            *req.method_mut() = method;
            let owner = Owner::new();
            let response = exec::block_on(&owner, async move {
                let (parts, body) = handler(req).await.into_parts();
                let body = body
                    .collect()
                    .await
                    .map(|b| b.to_bytes())
                    .unwrap_or_default();
                Reply {
                    status: parts.status,
                    headers: parts.headers,
                    body,
                }
            });
            drop(owner);
            return response;
        }
        if method != Method::GET {
            return Some(
                Reply::text("Method not allowed")
                    .with_status(StatusCode::METHOD_NOT_ALLOWED),
            );
        }
        for (prefix, handler) in &self.prefixes {
            if let Some(rest) = path.strip_prefix(prefix) {
                let rest = rest.strip_prefix('/').unwrap_or(rest);
                if let Some(reply) = handler(rest) {
                    return Some(reply);
                }
            }
        }
        const HTML: &str = "text/html; charset=utf-8";
        let slot = self.cached.borrow().iter().position(|(t, _)| *t == target);
        if let Some(slot) = slot
            && let Some(html) = &self.cached.borrow()[slot].1
        {
            return Some(Reply::new(StatusCode::OK, HTML, html.clone()));
        }
        let shell = self.shell.as_ref()?;
        let owner = Owner::new();
        let html = owner.with(|| {
            provide_context(RequestUrl::new(target));
            shell().to_html_stream_in_order()
        });
        let html = exec::block_on(&owner, html.collect::<String>());
        drop(owner);
        let html = Bytes::from(html?);
        if let Some(slot) = slot {
            self.cached.borrow_mut()[slot].1 = Some(html.clone());
        }
        Some(Reply::new(StatusCode::OK, HTML, html))
    }
}

impl Reply {
    pub fn with_status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }
}
