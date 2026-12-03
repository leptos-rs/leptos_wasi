mod routes;

use leptos::prelude::provide_context;
use leptos_wasi::wasip3::prelude::{
    Handler, HandlerError, init_wasip3_spawner,
};
use routes::{Json, Plain, User, user_route};
use wasip3::http::types::{ErrorCode, Request, Response};

struct ParityApp;

impl wasip3::exports::http::handler::Guest for ParityApp {
    async fn handle(request: Request) -> Result<Response, ErrorCode> {
        init_wasip3_spawner().map_err(|_| ErrorCode::InternalError(None))?;
        let mut request = wasip3::http_compat::http_from_wasi_request(request)?;
        let user = user_route(&mut request);
        Handler::build(request)
            .await
            .map_err(HandlerError::into_error_code)?
            .with_server_fn::<Plain>()
            .with_server_fn::<Json>()
            .with_server_fn::<User>()
            .handle_with_context(
                || (),
                move || {
                    if let Some(user) = user.clone() {
                        provide_context(user);
                    }
                },
            )
            .await
            .map_err(HandlerError::into_error_code)
    }
}

wasip3::http::service::export!(ParityApp);
