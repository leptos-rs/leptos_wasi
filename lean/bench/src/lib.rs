use bytes::Bytes;
use leptos::prelude::*;
use leptos_router::{
    components::{Route, Router, Routes},
    path,
};
use leptos_wasi_lean::{App as Lean, IncomingRequest, Reply, ResponseOutparam};
use serde::{Deserialize, Serialize};
use server_fn::{
    ContentType, Decodes, Encodes, Format, FormatType,
    codec::{GetUrl, Json as JsonCodec, Post},
};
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

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Router>
            <Routes fallback=|| "Not found">
                <Route path=path!("") view=Home />
                <Route path=path!("cached") view=Home />
            </Routes>
        </Router>
    }
}

#[component]
fn Home() -> impl IntoView {
    view! { <main><h1>"Leptos HTTP parity"</h1><p id="ssr-marker">"simple SSR page"</p></main> }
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
        .get("/users", |id| (!id.is_empty() && !id.contains('/')).then(|| Reply::text(id.to_owned())))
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
