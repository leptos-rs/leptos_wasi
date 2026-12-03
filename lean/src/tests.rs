//! Native tests: the request and the response sink are fakes, so nothing
//! here reaches `wasi:http`. A test that needed the host would panic.

use super::*;
use futures::stream;
use leptos_router::{
    components::{A, Outlet, ParentRoute, Route, Router, Routes},
    hooks::{use_matched, use_params_map, use_query_map},
    path,
};
use server_fn::codec::{GetUrl, PostUrl};
use std::cell::Cell;

struct Fake {
    headers: HeaderMap,
    body: &'static str,
    header_reads: Cell<u32>,
    body_reads: Cell<u32>,
}

impl Fake {
    fn new(body: &'static str) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        Self {
            headers,
            body,
            header_reads: Cell::new(0),
            body_reads: Cell::new(0),
        }
    }
}

impl Source for Fake {
    fn headers(&self) -> HeaderMap {
        self.header_reads.set(self.header_reads.get() + 1);
        self.headers.clone()
    }
    fn body(&self) -> Option<Bytes> {
        self.body_reads.set(self.body_reads.get() + 1);
        Some(Bytes::from_static(self.body.as_bytes()))
    }
}

#[derive(Default)]
struct Recorded {
    head: Option<(StatusCode, HeaderMap)>,
    writes: Vec<Vec<u8>>,
    ended: bool,
}

impl Recorded {
    fn status(&self) -> StatusCode {
        self.head.as_ref().map(|head| head.0).unwrap_or_default()
    }
    fn header(&self, name: HeaderName) -> Vec<String> {
        let Some((_, headers)) = &self.head else {
            return Vec::new();
        };
        headers
            .get_all(name)
            .iter()
            .map(|value| value.to_str().unwrap_or_default().to_owned())
            .collect()
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.writes.concat()).into_owned()
    }
}

impl Output for Recorded {
    fn started(&self) -> bool {
        self.head.is_some()
    }
    fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
        assert!(self.head.is_none(), "response started twice");
        self.head = Some((status, headers.clone()));
    }
    fn write(&mut self, bytes: &[u8]) {
        assert!(self.head.is_some(), "body written before the head");
        self.writes.push(bytes.to_vec());
    }
    fn end(&mut self) {
        assert!(!self.ended, "response ended twice");
        self.ended = true;
    }
}

#[server(input = GetUrl, prefix = "", endpoint = "hello")]
async fn hello() -> Result<String, ServerFnError> {
    Ok("hi".to_owned())
}

#[server(input = PostUrl, prefix = "", endpoint = "echo")]
async fn echo(word: String) -> Result<String, ServerFnError> {
    Ok(word)
}

#[server(input = GetUrl, prefix = "", endpoint = "login")]
async fn login() -> Result<String, ServerFnError> {
    let response = use_response();
    response.append_header(
        header::SET_COOKIE,
        HeaderValue::from_static("session=1"),
    );
    response.redirect("/home");
    Ok(String::new())
}

#[server(input = GetUrl, prefix = "", endpoint = "stuck")]
async fn stuck() -> Result<String, ServerFnError> {
    std::future::pending::<()>().await;
    Ok(String::new())
}

#[component]
fn Teapot() -> impl IntoView {
    let response = use_response();
    response.set_status(StatusCode::IM_A_TEAPOT);
    for cookie in ["a=1", "b=2"] {
        response.append_header(
            header::SET_COOKIE,
            HeaderValue::from_static(cookie),
        );
    }
    view! { <p>"teapot"</p> }
}

#[component]
fn Old() -> impl IntoView {
    use_response().redirect("/");
    view! { <p>"moved"</p> }
}

#[component]
fn Team() -> impl IntoView {
    let params = use_params_map();
    let matched = use_matched();
    view! {
        <section>
            {move || params.read().get("team")} "@" {move || matched.get()} "|"
            <Outlet />
        </section>
    }
}

#[component]
fn Member() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let matched = use_matched();
    view! {
        <p>
            {move || params.read().get("team")} "/" {move || params.read().get("id")} "?"
            {move || query.read().get("tab")} "@" {move || matched.get()}
        </p>
        <A href="edit">"edit"</A>
    }
}

fn shell() -> impl IntoView {
    view! {
        <Router>
            <Routes fallback=|| "Not found">
                <Route path=path!("") view=|| view! { <h1>"home"</h1> } />
                <Route path=path!("teapot") view=Teapot />
                <Route path=path!("old") view=Old />
                <ParentRoute path=path!("teams/:team") view=Team>
                    <Route path=path!("members/:id") view=Member />
                </ParentRoute>
            </Routes>
        </Router>
    }
}

fn app() -> App {
    App::new()
        .server_fn::<Hello>()
        .server_fn::<Echo>()
        .server_fn::<Login>()
        .server_fn::<Stuck>()
        .get("/users", |id| {
            (!id.is_empty() && !id.contains('/'))
                .then(|| Reply::text(id.to_owned()))
        })
        .ssr(shell)
}

fn call(app: &App, method: Method, target: &str, request: &Fake) -> Recorded {
    let mut out = Recorded::default();
    match app.respond(request, target, method) {
        Some((reply, scope)) => deliver(reply, scope, &mut out),
        None => deliver(internal_error(), None, &mut out),
    }
    exec::reset();
    assert!(out.ended, "response was not finished");
    out
}

fn get(app: &App, target: &str) -> Recorded {
    call(app, Method::GET, target, &Fake::new(""))
}

#[test]
fn nested_route_sees_params_query_and_matched_path() {
    let out = get(&app(), "/teams/red/members/7?tab=open");
    assert_eq!(out.status(), StatusCode::OK);
    let text = out.text().replace("<!>", "");
    assert!(text.contains("red@/teams/red|"), "{text}");
    assert!(text.contains("red/7?open@/teams/red/members/7"), "{text}");
    assert!(
        text.contains("href=\"/teams/red/members/7/edit\""),
        "{text}"
    );
}

#[test]
fn get_server_fn_reads_neither_headers_nor_body() {
    let request = Fake::new("");
    let out = call(&app(), Method::GET, "/hello", &request);
    assert_eq!(out.status(), StatusCode::OK);
    assert_eq!(out.text(), "\"hi\"");
    assert_eq!(request.header_reads.get(), 0);
    assert_eq!(request.body_reads.get(), 0);
}

#[test]
fn ready_response_is_sent_in_one_write() {
    let app = app();
    for target in ["/hello", "/users/7", "/"] {
        assert_eq!(get(&app, target).writes.len(), 1, "{target}");
    }
}

#[test]
fn opt_in_reads_headers_for_get() {
    let app = app().request_headers(RequestHeaders::Always);
    let request = Fake::new("");
    call(&app, Method::GET, "/hello", &request);
    assert_eq!(request.header_reads.get(), 1);
    assert_eq!(request.body_reads.get(), 0);
}

#[test]
fn post_server_fn_receives_headers_and_body() {
    let request = Fake::new("word=ping");
    let out = call(&app(), Method::POST, "/echo", &request);
    assert_eq!(out.status(), StatusCode::OK);
    assert_eq!(out.text(), "\"ping\"");
    assert_eq!(request.header_reads.get(), 1);
    assert_eq!(request.body_reads.get(), 1);
}

#[test]
fn server_fn_is_matched_by_method() {
    let out = call(&app(), Method::POST, "/hello", &Fake::new(""));
    assert_eq!(out.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[test]
fn prefix_handler_gets_the_rest_of_the_path() {
    let app = app();
    assert_eq!(get(&app, "/users/12345?x=1").text(), "12345");
    // Declined by the handler: falls through to the Leptos fallback.
    assert!(get(&app, "/users/1/2").text().contains("Not found"));
}

#[test]
fn ssr_renders_the_matched_route() {
    let app = app();
    let out = get(&app, "/");
    assert_eq!(out.status(), StatusCode::OK);
    assert_eq!(out.header(header::CONTENT_TYPE), [HTML]);
    assert!(out.text().contains("<h1>home</h1>"));
    assert!(get(&app, "/missing").text().contains("Not found"));
}

#[test]
fn component_sets_status_and_repeated_headers() {
    let out = get(&app(), "/teapot");
    assert_eq!(out.status(), StatusCode::IM_A_TEAPOT);
    assert_eq!(out.header(header::SET_COOKIE), ["a=1", "b=2"]);
    assert_eq!(out.header(header::CONTENT_TYPE), [HTML]);
}

#[test]
fn component_redirects() {
    let out = get(&app(), "/old");
    assert_eq!(out.status(), StatusCode::FOUND);
    assert_eq!(out.header(header::LOCATION), ["/"]);
}

#[test]
fn server_fn_redirects_and_sets_cookie() {
    let out = get(&app(), "/login");
    assert_eq!(out.status(), StatusCode::FOUND);
    assert_eq!(out.header(header::LOCATION), ["/home"]);
    assert_eq!(out.header(header::SET_COOKIE), ["session=1"]);
}

#[test]
fn response_options_do_not_leak_into_the_next_request() {
    let app = app();
    get(&app, "/teapot");
    let out = get(&app, "/");
    assert_eq!(out.status(), StatusCode::OK);
    assert!(out.header(header::SET_COOKIE).is_empty());
}

#[test]
fn cached_page_is_rendered_once() {
    thread_local!(static RENDERS: Cell<u32> = const { Cell::new(0) });
    let app = App::new().cache_ssr(&["/"]).ssr(|| {
        RENDERS.set(RENDERS.get() + 1);
        view! { <p>"static"</p> }
    });
    let first = get(&app, "/").text();
    assert_eq!(get(&app, "/").text(), first);
    assert_eq!(RENDERS.get(), 1);
    get(&app, "/other");
    get(&app, "/other");
    assert_eq!(RENDERS.get(), 3);
}

#[test]
fn future_that_can_never_finish_is_a_500() {
    let out = get(&app(), "/stuck");
    assert_eq!(out.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[test]
fn no_shell_is_a_500() {
    let out = get(&App::new(), "/");
    assert_eq!(out.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[test]
fn stream_is_flushed_when_it_has_to_wait() {
    exec::init();
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    let mut tx = Some(tx);
    // Second chunk only becomes available after the first poll stalls.
    let late = stream::once(async move {
        let _ = rx.await;
        Bytes::from_static(b"late")
    });
    let body = stream::iter([Bytes::from_static(b"early")]).chain(late);
    let mut reply = Reply::text("");
    reply.body = Body::Stream(Box::pin(body));

    struct Wake<'a>(Recorded, &'a mut dyn FnMut());
    impl Output for Wake<'_> {
        fn started(&self) -> bool {
            self.0.started()
        }
        fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
            self.0.start(status, headers);
        }
        fn write(&mut self, bytes: &[u8]) {
            self.0.write(bytes);
            (self.1)();
        }
        fn end(&mut self) {
            self.0.end();
        }
    }
    // The flush of "early" is what releases "late", standing in for the
    // host: a spawned task keeps the executor from giving up.
    let mut release = || {
        if let Some(tx) = tx.take() {
            any_spawner::Executor::spawn_local(async move {
                let _ = tx.send(());
            });
        }
    };
    let mut out = Wake(Recorded::default(), &mut release);
    deliver(reply, None, &mut out);
    let writes: Vec<_> = out
        .0
        .writes
        .iter()
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    assert_eq!(writes, ["early", "late"]);
    assert!(out.0.ended);
}

/// Not a test: prints native time per uncached SSR request.
/// `cargo test --release -p leptos-wasi-lean -- --ignored --nocapture ssr_cost`
#[test]
#[ignore]
fn ssr_cost() {
    const ROUNDS: u32 = 200_000;
    let routed = app();
    let bare = App::new().ssr(|| view! { <h1>"home"</h1> });
    for (name, app, target) in [
        ("routed /", &routed, "/"),
        ("routed /?a=1", &routed, "/?a=1"),
        ("no router /", &bare, "/"),
    ] {
        let mut best = f64::MAX;
        for _ in 0..5 {
            let start = std::time::Instant::now();
            for _ in 0..ROUNDS {
                std::hint::black_box(get(app, target));
            }
            best = best.min(start.elapsed().as_nanos() as f64 / ROUNDS as f64);
        }
        println!("{name}: {best:.0} ns/request");
    }
}
