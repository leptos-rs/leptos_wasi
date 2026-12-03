use leptos_wasi::wasip3::prelude::{
    Handler, HandlerError, init_wasip3_spawner,
};
use wasip3::http::types::{ErrorCode, Request, Response};

use crate::{
    ROUTES,
    routes::{Json, Plain, shell, user_route},
};

struct ParityApp;

impl wasip3::exports::http::handler::Guest for ParityApp {
    async fn handle(request: Request) -> Result<Response, ErrorCode> {
        init_wasip3_spawner().map_err(|_| ErrorCode::InternalError(None))?;
        let request = wasip3::http_compat::http_from_wasi_request(request)?;
        let routes = ROUTES
            .with(Clone::clone)
            .map_err(|_| ErrorCode::InternalError(None))?;
        Handler::build(request)
            .await
            .map_err(HandlerError::into_error_code)?
            .with_server_fn::<Plain>()
            .with_server_fn::<Json>()
            .static_files_handler_with("/users", user_route)
            .and_then(|handler| handler.generate_routes_from(&routes))
            .map_err(|_| ErrorCode::InternalError(None))?
            .handle_with_context(shell, || {})
            .await
            .map_err(HandlerError::into_error_code)
    }
}

wasip3::http::service::export!(ParityApp);
