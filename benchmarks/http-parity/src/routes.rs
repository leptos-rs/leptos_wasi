use bytes::Bytes;
use http::{Response, header};
use leptos::prelude::*;
use leptos_router::{
    components::{Route, Router, Routes},
    path,
};
use leptos_wasi::{StaticRequest, response::Body};
use serde::{Deserialize, Serialize};
use server_fn::{
    ContentType, Decodes, Encodes, Format, FormatType,
    codec::{GetUrl, Json as JsonCodec, Post},
};
use std::{convert::Infallible, string::FromUtf8Error};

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

type PlainText = Post<PlainEncoding>;

#[derive(Serialize, Deserialize)]
pub struct Message {
    message: String,
}

#[server(input = GetUrl, output = PlainText, prefix = "", endpoint = "plain")]
pub async fn plain() -> Result<String, ServerFnError> {
    Ok("Hello, World!".to_owned())
}

#[server(input = GetUrl, output = JsonCodec, prefix = "", endpoint = "json")]
pub async fn json() -> Result<Message, ServerFnError> {
    Ok(Message {
        message: "Hello, World!".to_owned(),
    })
}

pub fn user_route(request: StaticRequest<'_>) -> Option<Response<Body>> {
    let id = request.path();
    if id.is_empty() || id.contains('/') {
        return None;
    }
    let mut response =
        Response::new(Body::Sync(Bytes::copy_from_slice(id.as_bytes())));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(PlainEncoding::CONTENT_TYPE),
    );
    Some(response)
}

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Router>
            <Routes fallback=|| "Not found">
                <Route path=path!("") view=Home />
            </Routes>
        </Router>
    }
}

#[component]
fn Home() -> impl IntoView {
    view! { <main><h1>"Leptos HTTP parity"</h1><p id="ssr-marker">"simple SSR page"</p></main> }
}

pub fn shell() -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head><meta charset="utf-8" /><title>"Leptos HTTP parity"</title></head>
            <body><App /></body>
        </html>
    }
}
