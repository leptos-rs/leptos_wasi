use leptos_wasi::wasip2::prelude::{
    Handler, IncomingRequest, Mode, ResponseOutparam, init_wasip2_executor,
};
use wasi::{
    exports::wasi::http::incoming_handler::Guest, http::types::ErrorCode,
};

use crate::{
    ROUTES,
    routes::{Json, Plain, shell, user_route},
};

struct ParityApp;

impl Guest for ParityApp {
    fn handle(request: IncomingRequest, response: ResponseOutparam) {
        let Ok(executor) = init_wasip2_executor(Mode::Stalled) else {
            ResponseOutparam::set(
                response,
                Err(ErrorCode::InternalError(None)),
            );
            return;
        };
        let result = executor.run_until(async move {
            let handler = Handler::build(request, response)?
                .with_server_fn::<Plain>()
                .with_server_fn::<Json>()
                .static_files_handler_with("/users", user_route)?
                .generate_routes_from(&ROUTES.with(Clone::clone)?)?;
            handler.handle_with_context(shell, || {}).await?;
            Ok::<(), Box<dyn std::error::Error>>(())
        });
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("request failed: {error}"),
            Err(error) => eprintln!("Preview 2 executor failed: {error}"),
        }
    }
}

wasi::http::proxy::export!(ParityApp with_types_in wasi);
