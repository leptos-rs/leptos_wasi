mod routes;

#[cfg(feature = "p2")]
mod p2;
#[cfg(feature = "p3")]
mod p3;

#[cfg(all(feature = "p2", feature = "p3"))]
compile_error!("build one HTTP component ABI at a time");

use leptos_wasi::{RegistrationError, RouteTable};

thread_local! {
    static ROUTES: Result<RouteTable, RegistrationError> = RouteTable::discover(routes::App, None, || {});
}
