//! Native tests: the request and the response sink are fakes, so nothing
//! here reaches `wasi:http`. A test that needed the host would panic.
#![expect(clippy::unused_async, reason = "`#[server]` functions are async")]
#![expect(
    clippy::items_after_statements,
    reason = "a test's helper types sit next to the code that uses them"
)]

use super::*;
use futures::stream;
use leptos_router::{
    components::{A, Outlet, ParentRoute, Redirect, Route, Router, Routes},
    hooks::{use_matched, use_params_map, use_query_map},
    path,
};
use request::Source;
use request::{BodyPolicy, Refused};
use server_fn::codec::{GetUrl, PostUrl};
use std::{cell::Cell, rc::Rc};

struct Fake {
    headers: HeaderMap,
    body: &'static str,
    header_reads: Cell<u32>,
    header_probes: Cell<u32>,
    body_reads: Cell<u32>,
}

impl Fake {
    fn new(body: &'static str) -> Rc<Self> {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        Rc::new(Self {
            headers,
            body,
            header_reads: Cell::new(0),
            header_probes: Cell::new(0),
            body_reads: Cell::new(0),
        })
    }

    /// A browser form post from `/form`, without JavaScript.
    fn form(body: &'static str) -> Rc<Self> {
        let mut fake = Rc::into_inner(Self::new(body)).expect("fresh fake");
        fake.headers
            .insert(header::ACCEPT, HeaderValue::from_static("text/html"));
        fake.headers.insert(
            header::REFERER,
            HeaderValue::from_static("http://localhost/form?x=1"),
        );
        Rc::new(fake)
    }

    #[cfg_attr(
        not(feature = "islands-router"),
        expect(dead_code, reason = "only islands-router tests send headers")
    )]
    fn with_header(name: &'static str, value: &'static str) -> Rc<Self> {
        let mut fake = Rc::into_inner(Self::new("")).expect("fresh fake");
        fake.headers.insert(name, HeaderValue::from_static(value));
        Rc::new(fake)
    }
}

impl Source for Fake {
    fn headers(&self) -> HeaderMap {
        self.header_reads.set(self.header_reads.get() + 1);
        self.headers.clone()
    }
    fn has_header(&self, name: &str) -> bool {
        self.header_probes.set(self.header_probes.get() + 1);
        self.headers.contains_key(name)
    }
    fn body(&self, policy: BodyPolicy) -> Result<Bytes, Refused> {
        self.body_reads.set(self.body_reads.get() + 1);
        if self.body.len() > policy.max_bytes {
            return Err(Refused::TooLarge);
        }
        Ok(Bytes::from_static(self.body.as_bytes()))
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

#[server(input = PostUrl, prefix = "", endpoint = "signin")]
async fn signin() -> Result<String, ServerFnError> {
    let response = use_response();
    response.append_header(
        header::SET_COOKIE,
        HeaderValue::from_static("session=1"),
    );
    response.set_status(StatusCode::SEE_OTHER);
    response.redirect("/home");
    Ok(String::new())
}

#[server(input = PostUrl, prefix = "", endpoint = "create")]
async fn create() -> Result<String, ServerFnError> {
    let response = use_response();
    response.set_status(StatusCode::CREATED);
    response.append_header(
        header::SET_COOKIE,
        HeaderValue::from_static("flash=created"),
    );
    Ok(String::new())
}

#[server(input = PostUrl, prefix = "", endpoint = "invalid")]
async fn invalid() -> Result<String, ServerFnError> {
    use_response().set_status(StatusCode::BAD_REQUEST);
    Ok("name is required".to_owned())
}

#[server(input = PostUrl, prefix = "", endpoint = "fails")]
async fn fails() -> Result<String, ServerFnError> {
    Err(ServerFnError::new("boom"))
}

#[server(input = PostUrl, prefix = "", endpoint = "away")]
async fn away() -> Result<String, ServerFnError> {
    use_response().redirect("https://evil.example/steal");
    Ok(String::new())
}

#[server(input = GetUrl, prefix = "", endpoint = "away-get")]
async fn away_get() -> Result<String, ServerFnError> {
    use_response().redirect("//evil.example/steal");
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
                <Route path=path!("gone") view=|| view! { <Redirect path="/teapot" /> } />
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
        .server_fn::<Invalid>()
        .server_fn::<Signin>()
        .server_fn::<Create>()
        .server_fn::<Fails>()
        .server_fn::<Away>()
        .server_fn::<AwayGet>()
        .get("/users", |id| {
            (!id.is_empty() && !id.contains('/'))
                .then(|| Reply::text(id.to_owned()))
        })
        .ssr(shell)
}

fn call(
    app: &App,
    method: Method,
    target: &str,
    request: &Rc<Fake>,
) -> Recorded {
    let mut out = Recorded::default();
    request::begin(Held::Fake(Rc::<Fake>::clone(request)));
    app.serve(target, method, &mut out);
    exec::reset();
    drop(request::end());
    assert!(out.ended, "response was not finished");
    out
}

fn call_inline(
    app: &App,
    method: Method,
    target: &str,
    request: &Rc<Fake>,
    headers: Option<&'static [u8]>,
    body: Option<&'static [u8]>,
) -> Recorded {
    let mut out = Recorded::default();
    request::begin_direct(
        Held::Fake(Rc::<Fake>::clone(request)),
        headers,
        body,
    );
    app.serve(target, method, &mut out);
    exec::reset();
    drop(request::end());
    assert!(out.ended, "response was not finished");
    out
}

fn get(app: &App, target: &str) -> Recorded {
    call(app, Method::GET, target, &Fake::new(""))
}

/// Drops `islands-router` branch markers (`<!--bo-…-->`, `<!--bc-…-->`).
fn without_branch_markers(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<!--b") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match rest.find("-->") {
            Some(end) => rest = &rest[end + 3..],
            None => break,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(feature = "islands-router")]
#[test]
fn branch_markers_keep_the_type_id_format() {
    // The vendored tachys caches these ids; the client compares them.
    let text = get(&app(), "/teapot").text();
    let id = format!("{:?}", std::any::TypeId::of::<()>());
    assert!(id.starts_with("TypeId(0x"), "{id}");
    assert!(text.contains("<!--bo-TypeId(0x"), "{text}");
    assert_eq!(
        text.matches("<!--bo-").count(),
        text.matches("<!--bc-").count()
    );
}

#[test]
fn document_starts_with_the_doctype() {
    // A comment before `<!DOCTYPE html>` puts browsers in quirks mode.
    let app = App::new().ssr(|| {
        view! {
            <!DOCTYPE html>
            <html><body><p>"page"</p></body></html>
        }
    });
    let text = get(&app, "/").text();
    assert!(text.starts_with("<!DOCTYPE html>"), "{text}");
}

#[test]
fn nested_route_sees_params_query_and_matched_path() {
    let out = get(&app(), "/teams/red/members/7?tab=open");
    assert_eq!(out.status(), StatusCode::OK);
    let text = without_branch_markers(&out.text().replace("<!>", ""));
    assert!(text.contains("red@/teams/red|"), "{text}");
    assert!(text.contains("red/7?open@/teams/red/members/7"), "{text}");
    assert!(
        text.contains("href=\"/teams/red/members/7/edit\""),
        "{text}"
    );
}

#[test]
fn server_outlet_works_inside_suspense_and_multiple_outlets() {
    #[component]
    fn SuspenseLayout() -> impl IntoView {
        // Avoid `Resource`: it spawns onto shared executor state across
        // parallel test threads. `Suspend` + `YieldOnce` exercises both the
        // `Suspense` dry-resolve pass and the final resolve pass deterministically.
        let tag = RwSignal::new("loaded");
        view! {
            <Suspense fallback=|| "loading">
                {Suspend::new(async {
                    YieldOnce(false).await;
                })}
                {move || view! { <div>{tag.get()}":"<Outlet /></div> }}
            </Suspense>
        }
    }

    #[component]
    fn DualOutletLayout() -> impl IntoView {
        view! {
            <section><Outlet /></section>
            <aside><Outlet /></aside>
        }
    }

    #[component]
    fn Member() -> impl IntoView {
        let params = use_params_map();
        move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <span>"member="{id}</span> }
        }
    }

    let app = App::new().ssr(|| {
        view! {
            <Router>
                <Routes fallback=|| "not found">
                    <ParentRoute path=path!("/suspense") view=SuspenseLayout>
                        <Route path=path!("/members/:id") view=Member />
                    </ParentRoute>
                    <ParentRoute path=path!("/dual") view=DualOutletLayout>
                        <Route path=path!("/members/:id") view=Member />
                    </ParentRoute>
                </Routes>
            </Router>
        }
    });

    let suspense_out = get(&app, "/suspense/members/7");
    assert_eq!(suspense_out.status(), StatusCode::OK);
    let suspense_html =
        without_branch_markers(&suspense_out.text().replace("<!>", ""));
    assert!(
        suspense_html.contains("loaded:<span>member=7</span>"),
        "{suspense_html}"
    );

    let dual_out = get(&app, "/dual/members/9");
    assert_eq!(dual_out.status(), StatusCode::OK);
    let dual_html = without_branch_markers(&dual_out.text().replace("<!>", ""));
    assert_eq!(
        dual_html.matches("<span>member=9</span>").count(),
        2,
        "{dual_html}"
    );
}

#[test]
fn lazy_route_preserves_preloaded_data_when_view_yields() {
    use leptos_router::{Lazy, LazyRoute};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SNAPSHOTS: AtomicUsize = AtomicUsize::new(0);

    struct PendingLazyRoute {
        snapshot: usize,
    }

    impl LazyRoute for PendingLazyRoute {
        fn data() -> Self {
            let snapshot = SNAPSHOTS.fetch_add(1, Ordering::SeqCst) + 1;
            Self { snapshot }
        }

        async fn view(this: Self) -> AnyView {
            leptos::task::tick().await;
            view! { <p>"snapshot="{this.snapshot}</p> }.into_any()
        }
    }

    SNAPSHOTS.store(0, Ordering::SeqCst);
    let app = App::new().ssr(|| {
        let lazy = Lazy::<PendingLazyRoute>::new();
        view! {
            <Router>
                <Routes fallback=|| "not found">
                    <Route path=path!("/lazy") view=lazy />
                </Routes>
            </Router>
        }
    });

    let out = get(&app, "/lazy");
    assert_eq!(out.status(), StatusCode::OK);
    let html = without_branch_markers(&out.text().replace("<!>", ""));
    assert!(html.contains("<p>snapshot=1</p>"), "{html}");
    assert_eq!(SNAPSHOTS.load(Ordering::SeqCst), 1);
}

#[test]
fn lazy_route_sees_params_before_after_yield_and_during_render() {
    use leptos_router::{Lazy, LazyRoute};

    struct MemberLazyRoute;

    impl LazyRoute for MemberLazyRoute {
        fn data() -> Self {
            Self
        }

        async fn view(_this: Self) -> AnyView {
            let before = use_params_map().read().get("id").unwrap_or_default();
            leptos::task::tick().await;
            let after = use_params_map().read().get("id").unwrap_or_default();
            let params = use_params_map();
            view! {
                <p>
                    "before="{before}"|after="{after}"|render="
                    {move || params.read().get("id").unwrap_or_default()}
                </p>
            }
            .into_any()
        }
    }

    let app = App::new().ssr(|| {
        let lazy = Lazy::<MemberLazyRoute>::new();
        view! {
            <Router>
                <Routes fallback=|| "not found">
                    <Route path=path!("/members/:id") view=lazy />
                </Routes>
            </Router>
        }
    });

    let out = get(&app, "/members/7");
    assert_eq!(out.status(), StatusCode::OK);
    let html = without_branch_markers(&out.text().replace("<!>", ""));
    assert!(html.contains("<p>before=7|after=7|render=7</p>"), "{html}");
}

#[test]
fn dual_outlet_lazy_child_preserves_per_outlet_preloaded_snapshots() {
    use leptos_router::{Lazy, LazyRoute};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DUAL_SNAPSHOTS: AtomicUsize = AtomicUsize::new(0);

    #[component]
    fn DualLayout() -> impl IntoView {
        view! {
            <section><Outlet /></section>
            <aside><Outlet /></aside>
        }
    }

    struct DualLazyChild {
        snapshot: usize,
    }

    impl LazyRoute for DualLazyChild {
        fn data() -> Self {
            let snapshot = DUAL_SNAPSHOTS.fetch_add(1, Ordering::SeqCst) + 1;
            Self { snapshot }
        }

        async fn view(this: Self) -> AnyView {
            leptos::task::tick().await;
            view! { <p>"snapshot="{this.snapshot}</p> }.into_any()
        }
    }

    DUAL_SNAPSHOTS.store(0, Ordering::SeqCst);
    let app = App::new().ssr(|| {
        let lazy = Lazy::<DualLazyChild>::new();
        view! {
            <Router>
                <Routes fallback=|| "not found">
                    <ParentRoute path=path!("/dual-lazy") view=DualLayout>
                        <Route path=path!("/child") view=lazy />
                    </ParentRoute>
                </Routes>
            </Router>
        }
    });

    let out = get(&app, "/dual-lazy/child");
    assert_eq!(out.status(), StatusCode::OK);
    let html = without_branch_markers(&out.text().replace("<!>", ""));
    assert!(html.contains("<p>snapshot=1</p>"), "{html}");
    assert!(html.contains("<p>snapshot=2</p>"), "{html}");
    assert!(!html.contains("<p>snapshot=3</p>"), "{html}");
    assert_eq!(DUAL_SNAPSHOTS.load(Ordering::SeqCst), 2);
}

#[test]
fn empty_server_outlet_emits_option_placeholder_before_sibling() {
    #[component]
    fn LeafWithOutlet() -> impl IntoView {
        view! {
            <main><Outlet /><footer>"end"</footer></main>
        }
    }

    let app = App::new().ssr(|| {
        view! {
            <Router>
                <Routes fallback=|| "not found">
                    <Route path=path!("/leaf") view=LeafWithOutlet />
                </Routes>
            </Router>
        }
    });

    let out = get(&app, "/leaf");
    assert_eq!(out.status(), StatusCode::OK);
    let html = out.text();
    // `Option::None` delegates to `()`, which emits `<!>` (and branch markers
    // when `islands-router` is enabled) so client hydration finds the
    // placeholder before the sibling `<footer>`.
    let stripped = without_branch_markers(&html);
    assert!(
        stripped.contains("<main><!><footer>end</footer></main>"),
        "{html}"
    );
    #[cfg(feature = "islands-router")]
    assert!(
        html.contains(
            "<main><!--bo-1--><!><!--bc-1--><footer>end</footer></main>"
        ),
        "{html}"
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
fn router_redirect_component_redirects() {
    let out = get(&app(), "/gone");
    assert_eq!(out.status(), StatusCode::FOUND);
    assert_eq!(out.header(header::LOCATION), ["/teapot"]);
}

#[test]
fn server_fn_redirects_and_sets_cookie() {
    let out = get(&app(), "/login");
    assert_eq!(out.status(), StatusCode::FOUND);
    assert_eq!(out.header(header::LOCATION), ["/home"]);
    assert_eq!(out.header(header::SET_COOKIE), ["session=1"]);
}

#[test]
fn form_post_success_goes_back_to_the_form() {
    let out = call(&app(), Method::POST, "/echo", &Fake::form("word=hi"));
    assert_eq!(out.status(), StatusCode::FOUND);
    assert_eq!(out.header(header::LOCATION), ["/form?x=1"]);
}

#[test]
fn inline_html_navigation_headers_do_not_redirect_default_get_server_fn() {
    let request = Fake::new("");
    let nav_headers =
        b"Accept: text/html,application/xhtml+xml\r\nReferer: http://localhost/about\r\n";
    let out = call_inline(
        &app(),
        Method::GET,
        "/hello",
        &request,
        Some(nav_headers),
        Some(b""),
    );
    assert_eq!(out.status(), StatusCode::OK);
    assert_eq!(out.text(), "\"hi\"");
    assert_eq!(out.header(header::LOCATION), Vec::<String>::new());
    assert_eq!(request.header_reads.get(), 0);
    assert_eq!(request.body_reads.get(), 0);

    // Inline form POSTs still redirect back to the referring page.
    let form_headers = b"Content-Type: application/x-www-form-urlencoded\r\nAccept: text/html\r\nReferer: http://localhost/form?x=1\r\n";
    let out = call_inline(
        &app(),
        Method::POST,
        "/echo",
        &request,
        Some(form_headers),
        Some(b"word=hi"),
    );
    assert_eq!(out.status(), StatusCode::FOUND);
    assert_eq!(out.header(header::LOCATION), ["/form?x=1"]);
    assert_eq!(request.header_reads.get(), 0);
    assert_eq!(request.body_reads.get(), 0);
}

#[test]
fn form_post_keeps_a_status_the_function_set() {
    let out = call(&app(), Method::POST, "/invalid", &Fake::form(""));
    assert_eq!(out.status(), StatusCode::BAD_REQUEST);
    assert_eq!(out.header(header::LOCATION), Vec::<String>::new());
    assert!(out.text().contains("name is required"), "{}", out.text());
}

#[test]
fn form_post_keeps_the_function_redirect_and_headers() {
    let out = call(&app(), Method::POST, "/signin", &Fake::form(""));
    assert_eq!(out.header(header::LOCATION), ["/home"]);
    assert_eq!(out.header(header::SET_COOKIE), ["session=1"]);
    assert!(out.status().is_redirection(), "{}", out.status());
}

#[test]
fn form_post_success_status_becomes_a_redirect_keeping_headers() {
    let out = call(&app(), Method::POST, "/create", &Fake::form(""));
    assert_eq!(out.status(), StatusCode::FOUND);
    assert_eq!(out.header(header::LOCATION), ["/form?x=1"]);
    assert_eq!(out.header(header::SET_COOKIE), ["flash=created"]);
}

#[test]
fn form_post_error_goes_back_to_the_form_with_the_error() {
    let out = call(&app(), Method::POST, "/fails", &Fake::form(""));
    assert_eq!(out.status(), StatusCode::FOUND);
    let location = out.header(header::LOCATION);
    assert!(location[0].starts_with("/form?x=1&__path=%2Ffails&__err="));
}

#[test]
fn server_fn_error_without_a_form_is_a_500() {
    let out = call(&app(), Method::POST, "/fails", &Fake::new(""));
    assert_eq!(out.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(out.text().contains("boom"), "{}", out.text());
}

#[test]
fn server_fn_redirect_is_reduced_to_a_same_origin_path() {
    for request in [Fake::form(""), Fake::new("")] {
        let out = call(&app(), Method::POST, "/away", &request);
        assert_eq!(out.status(), StatusCode::FOUND);
        assert_eq!(out.header(header::LOCATION), ["/steal"]);
    }
    // A GET reads no headers; the target is checked all the same.
    let request = Fake::new("");
    let out = call(&app(), Method::GET, "/away-get", &request);
    assert_eq!(request.header_reads.get(), 0);
    assert_eq!(out.header(header::LOCATION), ["/"]);
}

#[test]
fn response_options_do_not_leak_into_the_next_request() {
    let app = app();
    get(&app, "/teapot");
    let out = get(&app, "/");
    assert_eq!(out.status(), StatusCode::OK);
    assert_eq!(out.header(header::SET_COOKIE), Vec::<String>::new());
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
    // One more render discovers the route table, once per instance.
    assert_eq!(RENDERS.get(), 4);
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

#[test]
fn oversized_body_is_a_413_before_the_server_fn_runs() {
    let request = Fake::new("word=pingpongpingpong");
    let out = call(&app().max_body(4), Method::POST, "/echo", &request);
    assert_eq!(out.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[test]
fn head_sends_the_get_head_without_a_body() {
    let app = app();
    let get = get(&app, "/hello");
    let head = call(&app, Method::HEAD, "/hello", &Fake::new(""));
    assert_eq!(head.status(), get.status());
    assert_eq!(
        head.header(header::CONTENT_TYPE),
        get.header(header::CONTENT_TYPE)
    );
    assert_eq!(head.writes, Vec::<Vec<u8>>::new());
    let page = call(&app, Method::HEAD, "/", &Fake::new(""));
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(page.writes, Vec::<Vec<u8>>::new());
}

#[test]
fn unmatched_page_is_a_404_with_the_fallback() {
    let app = app();
    let out = get(&app, "/missing");
    assert_eq!(out.status(), StatusCode::NOT_FOUND);
    assert!(out.text().contains("Not found"));
    assert_eq!(get(&app, "/teams/red/members/7").status(), StatusCode::OK);
}

#[test]
fn shell_without_router_answers_every_path() {
    let app = App::new().ssr(|| view! { <p>"flat"</p> });
    assert_eq!(get(&app, "/anything").status(), StatusCode::OK);
}

#[test]
fn routes_validate() {
    assert!(app().validate_routes().is_ok());
}

/// Pending once, so `<Suspense>` takes its async path.
struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();
    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.0 {
            return std::task::Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    }
}

/// A suspended part that sets the status once it loads.
#[component]
fn Late() -> impl IntoView {
    view! {
        <Suspense fallback=|| "loading">
            {Suspend::new(async {
                YieldOnce(false).await;
                use_response().set_status(StatusCode::CREATED);
                view! { <b>"late"</b> }
            })}
        </Suspense>
    }
}

fn modes_shell() -> impl IntoView {
    use leptos_router::SsrMode;
    view! {
        <Router>
            <Routes fallback=|| "Not found">
                <Route path=path!("ooo") view=Late />
                <Route path=path!("blocked") view=Late ssr=SsrMode::PartiallyBlocked />
                <Route path=path!("inorder") view=Late ssr=SsrMode::InOrder />
                <Route path=path!("async") view=Late ssr=SsrMode::Async />
            </Routes>
        </Router>
    }
}

/// Reads the location first in a scope that is gone before the render.
#[component]
fn ScopedLocation() -> impl IntoView {
    use leptos_router::hooks::use_location;
    let scope = Owner::new();
    let _first = scope.with(use_location);
    drop(scope);
    let pathname = use_location().pathname;
    view! { <p>{move || pathname.get()}</p> }
}

#[test]
fn location_outlives_the_scope_that_first_read_it() {
    let app = App::new().ssr(|| view! { <Router><ScopedLocation /></Router> });
    let text = get(&app, "/here").text();
    assert!(text.contains("<p>/here</p>"), "{text}");
}

/// A link whose target is only known once the data before it has loaded.
/// A signal stands in for the resource: a `Resource` spawns onto state the
/// parallel test threads share.
#[component]
fn LateLink() -> impl IntoView {
    let user = RwSignal::new(None::<u32>);
    let href = move || {
        user.get()
            .map_or_else(|| "/".to_owned(), |id| format!("/users/{id}"))
    };
    view! {
        <Suspense fallback=|| "loading">
            {Suspend::new(async move {
                YieldOnce(false).await;
                user.set(Some(42));
            })}
            <A href=href>"profile"</A>
        </Suspense>
    }
}

#[test]
fn link_to_late_data_renders_the_loaded_target() {
    use leptos_router::SsrMode;
    let app = App::new().ssr(|| {
        view! {
            <Router>
                <Routes fallback=|| "Not found">
                    <Route path=path!("") view=LateLink ssr=SsrMode::Async />
                </Routes>
            </Router>
        }
    });
    let text = get(&app, "/").text();
    assert!(text.contains("href=\"/users/42\""), "{text}");
}

fn is_out_of_order(text: &str) -> bool {
    let fallback = text.find("loading");
    let template = text.find("<template");
    let late = text.find("<b>late</b>");
    fallback.is_some() && template.is_some() && late > template
}

#[test]
fn out_of_order_routes_stream_the_fallback_first() {
    let app = App::new().ssr(modes_shell);
    for target in ["/ooo", "/blocked"] {
        let text = get(&app, target).text();
        assert!(is_out_of_order(&text), "{target}: {text}");
    }
}

#[test]
fn in_order_route_waits_in_place() {
    let text = get(&App::new().ssr(modes_shell), "/inorder").text();
    assert!(text.contains("<b>late</b>"), "{text}");
    assert!(!text.contains("loading") && !text.contains("<template"));
}

#[test]
fn async_route_is_one_write_with_late_headers() {
    let out = get(&App::new().ssr(modes_shell), "/async");
    let text = out.text();
    assert!(text.contains("<b>late</b>"), "{text}");
    assert!(!text.contains("loading") && !text.contains("<template"));
    assert_eq!(out.writes.len(), 1);
    assert_eq!(out.status(), StatusCode::CREATED);
}

#[test]
fn app_mode_applies_without_a_router() {
    let flat = || view! { <Late /> };
    assert!(is_out_of_order(&get(&App::new().ssr(flat), "/").text()));
    let text = get(&App::new().mode(Mode::InOrder).ssr(flat), "/").text();
    assert!(text.contains("<b>late</b>") && !text.contains("<template"));
}

#[test]
fn cached_page_renders_in_order() {
    let app = App::new().cache_ssr(&["/ooo"]).ssr(modes_shell);
    for _ in 0..2 {
        let text = get(&app, "/ooo").text();
        assert!(text.contains("<b>late</b>") && !text.contains("<template"));
    }
}

#[test]
fn route_validation_rejects_static_and_duplicate_routes() {
    use leptos_router::{SsrMode, static_routes::StaticRoute};
    let shell = || {
        view! {
            <Router>
                <Routes fallback=|| "Not found">
                    <Route path=path!("users/:id") view=|| "a" />
                    <Route path=path!("users/:name") view=|| "b" />
                    <Route
                        path=path!("blog")
                        view=|| "c"
                        ssr=SsrMode::Static(StaticRoute::new())
                    />
                </Routes>
            </Router>
        }
    };
    let errors = App::new().ssr(shell).validate_routes().err().unwrap();
    assert_eq!(
        errors,
        [
            RouteError::Duplicate("/users/:param".into()),
            RouteError::Static("/blog".into()),
        ]
    );
    let app = App::new().ssr(shell);
    assert_eq!(get(&app, "/blog").status(), StatusCode::NOT_FOUND);
    assert_eq!(without_branch_markers(&get(&app, "/users/1").text()), "a");
}

#[test]
fn page_request_reads_no_headers() {
    let request = Fake::new("");
    call(&app(), Method::GET, "/", &request);
    assert_eq!(request.header_reads.get(), 0);
    assert_eq!(request.body_reads.get(), 0);
}

#[test]
fn request_header_is_fetched_once_and_only_when_asked() {
    #[server(input = GetUrl, prefix = "", endpoint = "kind")]
    async fn kind() -> Result<String, ServerFnError> {
        let first = request_header(header::CONTENT_TYPE);
        let again = request_header(header::CONTENT_TYPE);
        assert_eq!(first, again);
        Ok(first
            .map(|v| v.to_str().unwrap_or_default().to_owned())
            .unwrap_or_default())
    }
    let app = App::new().server_fn::<Kind>();
    let request = Fake::new("");
    let out = call(&app, Method::GET, "/kind", &request);
    assert_eq!(out.text(), "\"application/x-www-form-urlencoded\"");
    assert_eq!(request.header_reads.get(), 1);
}

#[test]
fn provided_parts_carry_method_uri_and_headers() {
    #[server(input = GetUrl, prefix = "", endpoint = "parts")]
    async fn parts() -> Result<String, ServerFnError> {
        let parts = use_context::<http::request::Parts>()
            .ok_or_else(|| ServerFnError::new("no parts"))?;
        Ok(format!(
            "{} {} {}",
            parts.method,
            parts.uri,
            parts.headers.len()
        ))
    }
    let app = App::new().server_fn::<Parts>().provide_parts();
    let out = call(&app, Method::GET, "/parts?x=1", &Fake::new(""));
    assert_eq!(out.text(), "\"GET /parts?x=1 1\"");
}

#[test]
fn assets_are_served_under_their_prefix_only() {
    let app = app().assets(
        "/pkg",
        Assets::embedded(&[
            ("app.js", b"console.log(1)"),
            ("app.wasm", b"\0asm"),
        ]),
    );
    let request = Fake::new("");
    let out = call(&app, Method::GET, "/pkg/app.js", &request);
    assert_eq!(out.status(), StatusCode::OK);
    assert_eq!(out.text(), "console.log(1)");
    assert_eq!(
        out.header(header::CONTENT_TYPE),
        ["text/javascript; charset=utf-8"]
    );
    assert_eq!(out.header(header::X_CONTENT_TYPE_OPTIONS), ["nosniff"]);
    assert_eq!(request.header_reads.get(), 0);
    let head = call(&app, Method::HEAD, "/pkg/app.wasm", &Fake::new(""));
    assert_eq!(head.header(header::CONTENT_LENGTH), ["4"]);
    assert_eq!(head.writes, Vec::<Vec<u8>>::new());
    assert_eq!(
        get(&app, "/pkg/%2e%2e/secret").status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(get(&app, "/pkg/missing.js").status(), StatusCode::NOT_FOUND);
    assert_eq!(
        call(&app, Method::POST, "/pkg/app.js", &Fake::new("")).status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    // `/pkgx` is not under `/pkg`.
    assert_eq!(get(&app, "/pkgx/app.js").status(), StatusCode::NOT_FOUND);
    assert_eq!(get(&app, "/").status(), StatusCode::OK);
}

#[test]
fn asset_revalidation_answers_304() {
    let app = App::new().assets(
        "/pkg",
        Assets::embedded(&[("a.css", b"body{}")]).revalidate(),
    );
    let first = get(&app, "/pkg/a.css");
    let etag = HeaderValue::from_str(&first.header(header::ETAG)[0]).unwrap();
    let mut fake = Rc::try_unwrap(Fake::new("")).ok().unwrap();
    fake.headers.insert(header::IF_NONE_MATCH, etag);
    let out = call(&app, Method::GET, "/pkg/a.css", &Rc::new(fake));
    assert_eq!(out.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(out.text(), "");
}

#[cfg(feature = "meta")]
#[test]
fn meta_tags_are_injected_into_head() {
    use leptos_meta::{Meta, Stylesheet, Title, provide_meta_context};
    let app = App::new().meta().ssr(|| {
        provide_meta_context();
        view! {
            <html>
                <head><meta charset="utf-8" /></head>
                <body>
                    <Title text="Hello" />
                    <Meta name="description" content="lean" />
                    <Stylesheet href="/pkg/app.css" />
                    <p>"body"</p>
                </body>
            </html>
        }
    });
    let request = Fake::new("");
    let out = call(&app, Method::GET, "/", &request);
    let text = out.text();
    let head = &text[..text.find("</head>").expect("head")];
    assert!(head.contains("<title>Hello</title>"), "{text}");
    assert!(head.contains("name=\"description\""), "{text}");
    assert!(head.contains("href=\"/pkg/app.css\""), "{text}");
    assert!(text.contains("<p>body</p>"), "{text}");
    assert_eq!(
        out.writes.len(),
        1,
        "a ready page still goes out in one write"
    );
    assert_eq!(request.header_reads.get(), 0);
}

#[cfg(feature = "nonce")]
#[test]
fn csp_header_carries_the_page_nonce() {
    let app = App::new()
        .csp("script-src 'self' 'nonce-{nonce}'")
        .cache_ssr(&["/static"])
        .ssr(|| {
            let nonce = leptos::nonce::use_nonce().map(|n| n.to_string());
            let options = leptos::config::LeptosOptions::builder()
                .output_name("app")
                .build();
            view! {
                <HydrationScripts options />
                <script nonce=nonce.clone()>"1"</script>
                <p>{nonce}</p>
            }
        });
    let first = get(&app, "/");
    let policy = first.header(header::CONTENT_SECURITY_POLICY);
    assert_eq!(policy.len(), 1);
    let nonce = policy[0]
        .strip_prefix("script-src 'self' 'nonce-")
        .and_then(|rest| rest.strip_suffix('\''))
        .expect("policy")
        .to_owned();
    assert!(nonce.len() >= 22, "{nonce}");
    assert!(
        first.text().contains(&format!("nonce=\"{nonce}\"")),
        "{}",
        first.text()
    );
    let html = first.text();
    assert!(
        !html.contains(&format!("crossorigin=\"{nonce}\"")),
        "{html}"
    );
    assert_eq!(
        html.matches(&format!("crossorigin=\"\" nonce=\"{nonce}\""))
            .count(),
        2,
        "{html}"
    );
    assert_eq!(
        html.matches(&format!("nonce=\"{nonce}\"")).count(),
        4,
        "{html}"
    );
    let second = get(&app, "/");
    assert_ne!(second.header(header::CONTENT_SECURITY_POLICY), policy);
    let cached = get(&app, "/static");
    assert_eq!(
        cached.header(header::CONTENT_SECURITY_POLICY),
        Vec::<String>::new()
    );
    assert!(!cached.text().contains("nonce="), "{}", cached.text());
}

// The registration is process-wide, so this is the only test that makes one.
#[cfg(feature = "external-hydration")]
#[test]
fn registered_hydration_scripts_are_external_and_others_stay_inline() {
    fn options(name: &str) -> leptos::config::LeptosOptions {
        leptos::config::LeptosOptions::builder()
            .output_name(name)
            .build()
    }
    let root = "https://example.test/café";
    let app = App::new()
        // Unservable root is ignored (stays inline and does not claim the slot).
        .external_hydration_scripts(
            &options("bad"),
            Hydration::Full,
            "relative/base",
        )
        .external_hydration_scripts(&options("ext"), Hydration::Full, root)
        .ssr(move || {
            view! {
                <HydrationScripts options=options("bad") root="relative/base" />
                <HydrationScripts options=options("ext") root=root />
                <HydrationScripts options=options("other") />
            }
        });
    let html = get(&app, "/").text();
    let url = html
        .split_once("src=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(url, _)| url.to_owned())
        .expect("external script");
    let hash = url
        .strip_prefix("/caf%C3%A9/__leptos_hydration.")
        .and_then(|rest| rest.strip_suffix(".js"))
        .expect(&url);
    assert_eq!(hash.len(), 16, "{url}");
    assert_eq!(html.matches(" src=").count(), 1, "{html}");
    // Each bootstrap names its own files: only the unregistered/unservable ones are inline.
    assert!(html.contains("\"bad\""), "{html}");
    assert!(!html.contains("\"ext\""), "{html}");
    assert!(html.contains("\"other\""), "{html}");

    // The `src` has no host, so whatever host `root` names, the browser asks
    // the page's own origin, and sends the path exactly as emitted. Served
    // without rendering the shell.
    let cold = App::new().ssr(|| -> () { panic!("rendered the shell") });
    let script = get(&cold, &url);
    assert_eq!(script.status(), StatusCode::OK);
    assert_eq!(
        script.header(header::CACHE_CONTROL),
        ["public, max-age=31536000, immutable"]
    );
    assert!(
        script.text().contains("\"https://example.test/café\""),
        "{}",
        script.text()
    );
    assert!(script.text().contains("\"ext\""), "{}", script.text());
    let with_host = format!("{root}/__leptos_hydration.{hash}.js");
    assert!(leptos::hydration::external_hydration_script(&with_host).is_none());

    // Any other name, an older build's hash included, is not the script.
    let stale = get(&app, "/caf%C3%A9/__leptos_hydration.0000000000000000.js");
    assert_eq!(stale.header(header::CACHE_CONTROL), Vec::<String>::new());
}

#[cfg(feature = "external-hydration")]
#[test]
fn external_hydration_root_serialization_and_rejection() {
    use leptos::hydration::external_hydration_request_prefix as prefix;

    for (root, expected) in [
        ("", ""),
        ("/base", "/base"),
        ("/café", "/caf%C3%A9"),
        ("/caf%C3%A9", "/caf%C3%A9"),
        ("/my app", "/my%20app"),
        ("https://example.test", ""),
        ("https://example.test/base", "/base"),
        ("https://example.test/café", "/caf%C3%A9"),
        ("http://example.test:8080/app", "/app"),
        ("//cdn.example.test/base", "/base"),
    ] {
        assert_eq!(prefix(root).as_deref(), Some(expected), "{root}");
    }

    for root in [
        "/",
        "relative",
        "relative/base",
        "/base?v=1",
        "/base#frag",
        "/a/../b",
        "https://cdn.example.test//assets",
        "https://cdn.example.test/",
        "//cdn.example.test//assets",
        "/a/./b",
        "/base\\sub",
        "https://",
        "https://example.test?v=1",
        "ftp://example.test/base",
        "data:text/javascript,",
    ] {
        assert_eq!(prefix(root), None, "{root}");
    }
}

const SPLIT_MANIFEST: &str =
    r#"{"lazy_a": ["chunk_1", "chunk_2"], "lazy_b": ["chunk_2"]}"#;

fn split_shell(ids: &'static [&'static str]) -> impl IntoView {
    for id in ids {
        leptos::prefetch_lazy_fn_on_server(id);
    }
    view! {
        <html>
            <head><title>"t"</title></head>
            <body><p>"body"</p></body>
        </html>
    }
}

#[test]
fn split_preloads_go_before_head_end() {
    let app = App::new()
        .split_manifest("/pkg/", SPLIT_MANIFEST)
        .ssr(|| split_shell(&["lazy_a", "lazy_b"]));
    let html = get(&app, "/").text();
    let head = html.split("</head>").next().unwrap();
    assert_eq!(head.matches("rel=\"preload\"").count(), 2, "{html}");
    assert!(head.contains(
        "<link rel=\"preload\" href=\"/pkg/chunk_1.wasm\" as=\"fetch\" \
         type=\"application/wasm\" crossorigin=\"\">"
    ));
    assert!(head.contains("href=\"/pkg/chunk_2.wasm\""));
    assert!(head.contains(&format!(
        "<link rel=\"modulepreload\" href=\"/pkg/{DEFAULT_SPLIT_LOADER}\" \
         crossorigin=\"\">"
    )));
}

#[test]
fn split_without_prefetch_or_manifest_adds_nothing() {
    let none = App::new()
        .split_manifest("/pkg", SPLIT_MANIFEST)
        .ssr(|| split_shell(&[]));
    assert!(!get(&none, "/").text().contains("<link"));
    let unknown = App::new()
        .split_manifest("/pkg", SPLIT_MANIFEST)
        .ssr(|| split_shell(&["missing"]));
    assert!(!get(&unknown, "/").text().contains("<link"));
    let no_manifest = App::new().ssr(|| split_shell(&["lazy_a"]));
    assert!(!get(&no_manifest, "/").text().contains("<link"));
}

#[test]
#[should_panic(expected = "invalid split manifest")]
fn split_manifest_must_parse() {
    _ = App::new().split_manifest("/pkg", "not json");
}

#[cfg(feature = "nonce")]
#[test]
fn split_preloads_carry_the_nonce() {
    let app = App::new()
        .nonce()
        .split_manifest("/pkg", SPLIT_MANIFEST)
        .ssr(|| split_shell(&["lazy_b"]));
    let html = get(&app, "/").text();
    let nonce = html
        .split("nonce=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("nonce")
        .to_owned();
    assert_eq!(
        html.matches(&format!("crossorigin=\"\" nonce=\"{nonce}\""))
            .count(),
        2,
        "{html}"
    );
    assert!(!html.contains(&format!("crossorigin=\"{nonce}\"")));
}

#[test]
fn rewrite_fixes_crossorigin_only_until_head_ends() {
    let mut rewrite = Rewrite {
        split: None,
        crossorigin: Some(("crossorigin=\"n\"".into(), "nonce=\"n\"".into())),
        nonce: Some("n".into()),
    };
    assert_eq!(
        rewrite.chunk("<a crossorigin=\"n\"><b crossorigin=\"n\">".into()),
        "<a nonce=\"n\"><b nonce=\"n\">"
    );
    assert_eq!(
        rewrite.chunk("crossorigin=\"n\"</head>crossorigin=\"n\"".into()),
        "nonce=\"n\"</head>crossorigin=\"n\""
    );
    assert_eq!(
        rewrite.chunk("crossorigin=\"n\"".into()),
        "crossorigin=\"n\""
    );
}

#[cfg(feature = "islands-router")]
fn islands_router_shell() -> impl IntoView {
    let navigation =
        use_context::<leptos::hydration::IslandsRouterNavigation>().is_some();
    view! {
        <p>{if navigation { "navigation" } else { "full" }}</p>
        <Late />
    }
}

#[cfg(feature = "islands-router")]
#[test]
fn islands_router_navigation_is_detected_with_one_probe() {
    let app = App::new().ssr(islands_router_shell);
    let request = Fake::with_header("islands-router", "true");
    let out = call(&app, Method::GET, "/", &request);
    let text = out.text();
    assert!(text.contains("<p>navigation</p>"), "{text}");
    assert!(text.contains("<!--bo-"), "branch markers: {text}");
    assert!(
        !text.contains("loading") && !text.contains("<template"),
        "{text}"
    );
    assert_eq!(request.header_probes.get(), 1);
    assert_eq!(request.header_reads.get(), 0);
}

#[cfg(feature = "islands-router")]
#[test]
fn islands_router_full_request_streams_out_of_order() {
    let app = App::new().ssr(islands_router_shell);
    let request = Fake::new("");
    let out = call(&app, Method::GET, "/", &request);
    let text = out.text();
    assert!(text.contains("<p>full</p>"), "{text}");
    assert!(
        text.contains("loading") && text.contains("<template"),
        "{text}"
    );
    assert_eq!(request.header_reads.get(), 0);
}

#[cfg(feature = "islands-router")]
#[test]
fn islands_router_cached_page_skips_the_probe() {
    let app = App::new().cache_ssr(&["/"]).ssr(islands_router_shell);
    for _ in 0..2 {
        let request = Fake::with_header("islands-router", "true");
        let out = call(&app, Method::GET, "/", &request);
        assert!(out.text().contains("<p>full</p>"));
        assert_eq!(request.header_probes.get(), 0);
    }
}

#[test]
fn page_without_islands_router_never_probes_headers() {
    let app = App::new().ssr(|| view! { <p>"x"</p> });
    let request = Fake::new("");
    call(&app, Method::GET, "/", &request);
    #[cfg(not(feature = "islands-router"))]
    assert_eq!(request.header_probes.get(), 0);
    assert_eq!(request.header_reads.get(), 0);
}

/// Not a test: prints native time per uncached SSR request.
/// `cargo test --release -p leptos-wasi-lean -- --ignored --nocapture ssr_cost`
#[test]
#[ignore = "timing probe: run with --ignored --nocapture"]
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
            let nanos = start.elapsed().as_secs_f64() * 1e9;
            best = best.min(nanos / f64::from(ROUNDS));
        }
        println!("{name}: {best:.0} ns/request");
    }
}

/// Records span names with their fields, and `response` statuses.
#[cfg(feature = "tracing")]
#[derive(Default)]
struct Recorder(
    std::sync::Mutex<Vec<String>>,
    std::sync::OnceLock<std::thread::ThreadId>,
);

#[cfg(feature = "tracing")]
impl Recorder {
    fn push(&self, line: String) {
        if self.1.get() == Some(&std::thread::current().id()) {
            self.0.lock().expect("recorder").push(line);
        }
    }
}

#[cfg(feature = "tracing")]
struct Fields(String);

#[cfg(feature = "tracing")]
impl tracing::field::Visit for Fields {
    fn record_debug(
        &mut self,
        field: &tracing::field::Field,
        value: &dyn std::fmt::Debug,
    ) {
        if field.name() != "message" {
            use std::fmt::Write;
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }
}

#[cfg(feature = "tracing")]
impl tracing::Subscriber for &'static Recorder {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::Id {
        let mut fields = Fields(span.metadata().name().to_owned());
        span.record(&mut fields);
        self.push(fields.0);
        static NEXT: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(1);
        tracing::Id::from_u64(
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        )
    }
    fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields("event".to_owned());
        event.record(&mut fields);
        self.push(fields.0);
    }
    fn enter(&self, _: &tracing::Id) {}
    fn exit(&self, _: &tracing::Id) {}
}

#[cfg(feature = "tracing")]
#[test]
fn tracing_records_request_render_and_server_fn_spans() {
    // A scoped subscriber misses callsites other test threads are
    // registering at the same time, so this one is global and keeps
    // only this thread's lines.
    let recorder: &'static Recorder = Box::leak(Box::default());
    let _ = recorder.1.set(std::thread::current().id());
    tracing::subscriber::set_global_default(recorder).expect("subscriber");
    let app = app();
    get(&app, "/teams/red/members/7?secret=1");
    get(&app, "/hello");
    let lines = recorder.0.lock().expect("recorder").clone();
    assert_eq!(
        lines,
        [
            "request method=GET path=\"/teams/red/members/7\"",
            "render mode=OutOfOrder",
            "event status=200",
            "request method=GET path=\"/hello\"",
            "server_fn path=\"/hello\"",
            "event status=200",
        ],
    );
}
