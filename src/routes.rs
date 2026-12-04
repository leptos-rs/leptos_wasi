//! The app's route table, discovered once per component instance by
//! rendering the shell in Leptos' route-listing mode.

use leptos::prelude::*;
use leptos_router::{PathSegment, RouteList, SsrMode, location::RequestUrl};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Static(String),
    Param,
    Optional,
    Splat,
}

/// How a matched route is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Mode {
    /// Stream HTML as it is rendered; suspended parts follow later
    /// (Leptos `SsrMode::OutOfOrder` and `PartiallyBlocked`).
    OutOfOrder,
    /// Stream HTML in document order (`SsrMode::InOrder`).
    InOrder,
    /// Wait for every resource, then send the page (`SsrMode::Async`).
    Async,
}

#[derive(Debug)]
struct Route {
    segments: Vec<Segment>,
    mode: Mode,
}

/// A route the table cannot serve.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RouteError {
    /// `SsrMode::Static` needs a build step this adapter does not run.
    Static(String),
    /// Two routes match exactly the same paths.
    Duplicate(String),
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Static(path) => {
                write!(
                    f,
                    "route {path} uses SsrMode::Static, which is not supported"
                )
            }
            Self::Duplicate(path) => write!(f, "route {path} is defined twice"),
        }
    }
}

impl std::error::Error for RouteError {}

#[derive(Debug, Default)]
pub(crate) struct Table {
    routes: Vec<Route>,
    errors: Vec<RouteError>,
}

impl Table {
    /// Renders `shell` once to list its routes. An app without a
    /// `<Router>` has no table: every path is rendered.
    pub(crate) fn discover(shell: &dyn Fn() -> AnyView) -> Option<Self> {
        let owner = Owner::new();
        let list = owner.with(|| {
            provide_context(RequestUrl::new("/"));
            RouteList::generate(shell)
        });
        drop(owner);
        let list = list?;
        let mut table = Self::default();
        for listing in list.iter() {
            let segments = segments(listing.path());
            let shown = display(&segments);
            let mode = match listing.mode() {
                SsrMode::InOrder => Mode::InOrder,
                SsrMode::Async => Mode::Async,
                SsrMode::OutOfOrder | SsrMode::PartiallyBlocked => {
                    Mode::OutOfOrder
                }
                SsrMode::Static(_) => {
                    table.errors.push(RouteError::Static(shown));
                    continue;
                }
            };
            if table
                .routes
                .iter()
                .any(|route| same_shape(&route.segments, &segments))
            {
                table.errors.push(RouteError::Duplicate(shown));
                continue;
            }
            table.routes.push(Route { segments, mode });
        }
        Some(table)
    }

    /// The mode of the first route that matches `path`.
    pub(crate) fn find(&self, path: &str) -> Option<Mode> {
        self.routes
            .iter()
            .find(|route| matches(&route.segments, parts(path)))
            .map(|route| route.mode)
    }

    pub(crate) fn errors(&self) -> &[RouteError] {
        &self.errors
    }
}

fn segments(path: &[PathSegment]) -> Vec<Segment> {
    let mut out = Vec::new();
    for segment in path {
        match segment {
            PathSegment::Unit => {}
            PathSegment::Static(text) => out.extend(
                text.split('/')
                    .filter(|part| !part.is_empty())
                    .map(|part| Segment::Static(part.to_owned())),
            ),
            PathSegment::Param(_) => out.push(Segment::Param),
            PathSegment::OptionalParam(_) => out.push(Segment::Optional),
            PathSegment::Splat(_) => out.push(Segment::Splat),
        }
    }
    out
}

fn display(segments: &[Segment]) -> String {
    let mut out = String::new();
    for segment in segments {
        out.push('/');
        out.push_str(match segment {
            Segment::Static(text) => text,
            Segment::Param => ":param",
            Segment::Optional => ":param?",
            Segment::Splat => "*",
        });
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// Routes that differ only in parameter names match the same paths.
fn same_shape(a: &[Segment], b: &[Segment]) -> bool {
    a == b
}

fn parts(path: &str) -> impl Iterator<Item = &str> + Clone {
    path.split('/').filter(|part| !part.is_empty())
}

fn matches<'a>(
    segments: &[Segment],
    mut parts: impl Iterator<Item = &'a str> + Clone,
) -> bool {
    match segments.split_first() {
        None => parts.next().is_none(),
        Some((Segment::Splat, _)) => true,
        Some((Segment::Static(text), rest)) => {
            parts.next() == Some(text.as_str()) && matches(rest, parts)
        }
        Some((Segment::Param, rest)) => {
            parts.next().is_some() && matches(rest, parts)
        }
        Some((Segment::Optional, rest)) => {
            let skipped = parts.clone();
            (parts.next().is_some() && matches(rest, parts))
                || matches(rest, skipped)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(paths: &[&[Segment]]) -> Table {
        Table {
            routes: paths
                .iter()
                .map(|segments| Route {
                    segments: segments.to_vec(),
                    mode: Mode::OutOfOrder,
                })
                .collect(),
            errors: Vec::new(),
        }
    }

    fn s(text: &str) -> Segment {
        Segment::Static(text.to_owned())
    }

    #[test]
    fn matches_static_param_optional_and_splat() {
        let t = table(&[
            &[],
            &[s("users"), Segment::Param],
            &[s("posts"), Segment::Optional, s("edit")],
            &[s("files"), Segment::Splat],
        ]);
        for hit in [
            "/",
            "/users/7",
            "/users/7/",
            "/posts/edit",
            "/posts/3/edit",
            "/files",
            "/files/a/b",
        ] {
            assert!(t.find(hit).is_some(), "{hit}");
        }
        for miss in ["/users", "/users/7/x", "/posts/3/4/edit", "/nope"] {
            assert!(t.find(miss).is_none(), "{miss}");
        }
    }
}
