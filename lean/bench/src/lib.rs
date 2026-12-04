use bytes::Bytes;
use http::{HeaderValue, StatusCode, header::SET_COOKIE};
use leptos::prelude::*;
use leptos_router::{
    SsrMode,
    components::{Route, Router, Routes},
    path,
};
use leptos_wasi_lean::{
    App as Lean, Assets, IncomingRequest, Reply, ResponseOutparam, host,
    use_response,
};
use serde::{Deserialize, Serialize};
use server_fn::{
    ContentType, Decodes, Encodes, Format, FormatType,
    codec::{GetUrl, Json as JsonCodec, Post},
};
use std::time::Duration;
use std::{convert::Infallible, string::FromUtf8Error};
use wasi::exports::wasi::http::incoming_handler::Guest;

pub struct PlainEncoding;

impl ContentType for PlainEncoding {
    const CONTENT_TYPE: &'static str = "text/plain; charset=utf-8";
}

impl FormatType for PlainEncoding {
    const FORMAT_TYPE: Format = Format::Text;
}

impl Encodes<String> for PlainEncoding {
    type Error = Infallible;
    fn encode(value: &String) -> Result<Bytes, Self::Error> {
        Ok(Bytes::copy_from_slice(value.as_bytes()))
    }
}

impl Decodes<String> for PlainEncoding {
    type Error = FromUtf8Error;
    fn decode(bytes: Bytes) -> Result<String, Self::Error> {
        String::from_utf8(bytes.to_vec())
    }
}

#[derive(Serialize, Deserialize)]
pub struct Message {
    message: String,
}

#[server(input = GetUrl, output = Post<PlainEncoding>, prefix = "", endpoint = "plain")]
pub async fn plain() -> Result<String, ServerFnError> {
    Ok("Hello, World!".to_owned())
}

#[server(input = GetUrl, output = JsonCodec, prefix = "", endpoint = "json")]
pub async fn json() -> Result<Message, ServerFnError> {
    Ok(Message {
        message: "Hello, World!".to_owned(),
    })
}

/// Waits on the host clock: exercises the host-I/O path.
#[server(input = GetUrl, output = Post<PlainEncoding>, prefix = "", endpoint = "sleep")]
pub async fn sleep() -> Result<String, ServerFnError> {
    host::sleep(Duration::from_millis(20)).await;
    Ok("slept".to_owned())
}

/// Never returns: checks that the host stops a guest stuck on the CPU.
#[server(input = GetUrl, output = Post<PlainEncoding>, prefix = "", endpoint = "spin")]
pub async fn spin() -> Result<String, ServerFnError> {
    let mut n = 0u64;
    loop {
        n = std::hint::black_box(n.wrapping_add(1));
    }
}

/// Calls another HTTP server through `wasi:http/outgoing-handler`.
#[server(input = GetUrl, output = Post<PlainEncoding>, prefix = "", endpoint = "fetch")]
pub async fn fetch(url: String) -> Result<String, ServerFnError> {
    let (status, body) = host::get(&url)
        .await
        .map_err(|error| ServerFnError::new(format!("{error:?}")))?;
    Ok(format!("{status} {}", String::from_utf8_lossy(&body)))
}

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Router>
            <Routes fallback=|| "Not found">
                <Route path=path!("") view=Home />
                <Route path=path!("cached") view=Home />
                <Route path=path!("async") view=Home ssr=SsrMode::Async />
                <Route path=path!("slow") view=Slow />
                <Route path=path!("old") view=Old />
                <Route path=path!("teapot") view=Teapot />
            </Routes>
        </Router>
    }
}

#[component]
fn Home() -> impl IntoView {
    view! { <main><h1>"Leptos HTTP parity"</h1><p id="ssr-marker">"simple SSR page"</p></main> }
}

/// The shell is flushed first; the suspended part follows 50 ms later.
#[component]
fn Slow() -> impl IntoView {
    let late = Resource::new(
        || (),
        |()| async {
            host::sleep(Duration::from_millis(50)).await;
            "late content".to_owned()
        },
    );
    view! {
        <p id="early">"early content"</p>
        <Suspense fallback=|| "loading">
            {move || Suspend::new(async move { view! { <p id="late">{late.await}</p> } })}
        </Suspense>
    }
}

#[component]
fn Old() -> impl IntoView {
    use_response().redirect("/");
    view! { <p>"moved"</p> }
}

#[component]
fn Teapot() -> impl IntoView {
    let response = use_response();
    response.set_status(StatusCode::IM_A_TEAPOT);
    for cookie in ["a=1", "b=2"] {
        response.append_header(SET_COOKIE, HeaderValue::from_static(cookie));
    }
    view! { <p>"teapot"</p> }
}

fn shell() -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head><meta charset="utf-8" /><title>"Leptos HTTP parity"</title></head>
            <body>{if option_env!("NO_ROUTER").is_some() { leptos::either::Either::Left(view!{<Home />}) } else { leptos::either::Either::Right(view!{<App />}) }}</body>
        </html>
    }
}

thread_local! {
    static APP: Lean = Lean::new()
        .server_fn::<Plain>()
        .server_fn::<Json>()
        .server_fn::<Sleep>()
        .server_fn::<Fetch>()
        .server_fn::<Spin>()
        .get("/users", |id| {
            (!id.is_empty() && !id.contains('/'))
                .then(|| Reply::text(id.to_owned()))
        })
        .assets(
            "/pkg",
            Assets::embedded(&[(
                "app.js",
                b"console.log(\"Hello, World!\");\n",
            )]),
        )
        .cache_ssr(&["/cached"])
        .ssr(shell);
}

struct Parity;

impl Guest for Parity {
    fn handle(request: IncomingRequest, response: ResponseOutparam) {
        APP.with(|app| app.handle(request, response));
    }
}

wasi::http::proxy::export!(Parity with_types_in wasi);
