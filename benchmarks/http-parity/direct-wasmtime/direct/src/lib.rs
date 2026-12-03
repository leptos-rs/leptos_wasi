use wasi::{
    exports::wasi::http::incoming_handler::Guest,
    http::types::{
        ErrorCode, Fields, IncomingRequest, Method, OutgoingBody, OutgoingResponse,
        ResponseOutparam,
    },
};

const PLAIN: &str = "text/plain; charset=utf-8";

fn route<'a>(method: &Method, path_and_query: &'a str) -> (u16, &'static str, &'a [u8]) {
    if !matches!(method, Method::Get) {
        return (405, PLAIN, b"Method not allowed");
    }
    let path = path_and_query.split('?').next().unwrap_or_default();
    match path {
        "/plain" => (200, PLAIN, b"Hello, World!"),
        "/json" => (200, "application/json", br#"{"message":"Hello, World!"}"#),
        _ => path
            .strip_prefix("/users/")
            .filter(|id| !id.is_empty() && !id.contains('/'))
            .map_or((404, PLAIN, &b"Not found"[..]), |id| {
                (200, PLAIN, id.as_bytes())
            }),
    }
}

fn prepare(status: u16, content_type: &str) -> Result<(OutgoingResponse, OutgoingBody), ErrorCode> {
    let internal = |_| ErrorCode::InternalError(None);
    let headers = Fields::new();
    headers
        .set("content-type", &[content_type.as_bytes().to_vec()])
        .map_err(|_| ErrorCode::InternalError(None))?;
    let response = OutgoingResponse::new(headers);
    if status != 200 {
        response.set_status_code(status).map_err(internal)?;
    }
    let body = response.body().map_err(internal)?;
    Ok((response, body))
}

struct Direct;

impl Guest for Direct {
    fn handle(request: IncomingRequest, response: ResponseOutparam) {
        let path = request.path_with_query().unwrap_or_default();
        let (status, content_type, bytes) = route(&request.method(), &path);
        let (outgoing, body, output) =
            match prepare(status, content_type).and_then(|(outgoing, body)| {
                let output = body.write().map_err(|_| ErrorCode::InternalError(None))?;
                Ok((outgoing, body, output))
            }) {
                Ok(parts) => parts,
                Err(error) => {
                    ResponseOutparam::set(response, Err(error));
                    return;
                }
            };
        ResponseOutparam::set(response, Ok(outgoing));
        let result = output.blocking_write_and_flush(bytes);
        drop(output);
        if result.is_ok() {
            let _ = OutgoingBody::finish(body, None);
        }
    }
}

wasi::http::proxy::export!(Direct with_types_in wasi);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_the_shared_endpoints() {
        assert_eq!(
            route(&Method::Get, "/plain"),
            (200, PLAIN, &b"Hello, World!"[..])
        );
        assert_eq!(
            route(&Method::Get, "/json"),
            (
                200,
                "application/json",
                &br#"{"message":"Hello, World!"}"#[..]
            )
        );
        assert_eq!(
            route(&Method::Get, "/users/67890?x=y"),
            (200, PLAIN, &b"67890"[..])
        );
    }

    #[test]
    fn rejects_wrong_methods_and_unmatched_paths() {
        assert_eq!(route(&Method::Post, "/plain").0, 405);
        for path in ["/", "/users/", "/users/12/34", "/json/0"] {
            assert_eq!(route(&Method::Get, path).0, 404);
        }
    }
}
