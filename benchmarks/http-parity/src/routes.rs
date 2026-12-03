use bytes::Bytes;
use http::{Request, Uri};
use leptos::prelude::*;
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

#[derive(Clone)]
pub struct UserId(String);

pub fn user_route<T>(request: &mut Request<T>) -> Option<UserId> {
    let id = request.uri().path().strip_prefix("/users/")?;
    if id.is_empty() || id.contains('/') {
        return None;
    }
    let id = UserId(id.to_owned());
    *request.uri_mut() = Uri::from_static("/users");
    Some(id)
}

#[server(input = GetUrl, output = PlainText, prefix = "", endpoint = "users")]
pub async fn user() -> Result<String, ServerFnError> {
    use_context::<UserId>()
        .map(|id| id.0)
        .ok_or_else(|| ServerFnError::new("missing user path parameter"))
}
