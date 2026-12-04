//! Redirects for server functions called by plain HTML forms.
//!
//! A `<form method="post">` without JavaScript navigates to the server
//! function's URL, so a successful call should send the browser back to the
//! page it came from. Only same-origin paths are ever used as a target.

use http::{HeaderMap, HeaderValue, StatusCode, Uri, header};

/// Whether `Accept` lists HTML with a quality above zero.
pub(crate) fn accepts_html(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|range| {
            let mut fields = range.split(';');
            let media = fields.next().unwrap_or_default().trim();
            let quality = fields
                .filter_map(|field| field.trim().strip_prefix("q="))
                .find_map(|value| value.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            quality > 0.0
                && (media.eq_ignore_ascii_case("text/html")
                    || media.eq_ignore_ascii_case("application/xhtml+xml"))
        })
}

/// The path and query of `value` if it can only mean this origin.
pub(crate) fn same_origin_path(value: &HeaderValue) -> Option<HeaderValue> {
    let uri = value.to_str().ok()?.parse::<Uri>().ok()?;
    let path = uri.path_and_query()?.as_str();
    let backslash =
        path.contains('\\') || path.contains("%5c") || path.contains("%5C");
    (path.starts_with('/') && !path.starts_with("//") && !backslash)
        .then(|| HeaderValue::from_str(path).ok())
        .flatten()
}

/// Rewrites a server function response for an HTML form post:
/// a success without `Location` goes back to the referring page, and every
/// redirect target is reduced to a same-origin path (`/` if it has none).
pub(crate) fn apply(
    status: &mut StatusCode,
    headers: &mut HeaderMap,
    request: &HeaderMap,
) {
    let html = accepts_html(request);
    let referer = request
        .get(header::REFERER)
        .or_else(|| request.get("referrer"));
    let promotable = status.is_success() || status.is_redirection();
    let mut target = None;
    if html
        && promotable
        && !headers.contains_key(header::LOCATION)
        && let Some(referer) = referer
    {
        *status = StatusCode::FOUND;
        target = Some(
            same_origin_path(referer).unwrap_or(HeaderValue::from_static("/")),
        );
    }
    if target.is_none()
        && status.is_redirection()
        && let Some(location) = headers.get(header::LOCATION)
    {
        target = Some(
            same_origin_path(location).unwrap_or(HeaderValue::from_static("/")),
        );
    }
    if let Some(target) = target {
        headers.insert(header::LOCATION, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        status: StatusCode,
        location: Option<&'static str>,
        accept: &'static str,
        referer: Option<&'static str>,
    ) -> (StatusCode, Option<String>) {
        let mut request = HeaderMap::new();
        request.insert(header::ACCEPT, HeaderValue::from_static(accept));
        if let Some(referer) = referer {
            request.insert(header::REFERER, HeaderValue::from_static(referer));
        }
        let mut status = status;
        let mut headers = HeaderMap::new();
        if let Some(location) = location {
            headers
                .insert(header::LOCATION, HeaderValue::from_static(location));
        }
        apply(&mut status, &mut headers, &request);
        let location = headers
            .get(header::LOCATION)
            .map(|value| value.to_str().unwrap_or_default().to_owned());
        (status, location)
    }

    const HTML: &str = "text/html,application/xhtml+xml";

    #[test]
    fn form_post_returns_to_a_same_origin_referer() {
        assert_eq!(
            run(
                StatusCode::OK,
                None,
                HTML,
                Some("https://site.test/todo?x=1")
            ),
            (StatusCode::FOUND, Some("/todo?x=1".into()))
        );
    }

    #[test]
    fn unusable_referers_fall_back_to_root() {
        for referer in
            ["//evil.test/x", "/\\evil.test", "/a%5Cb", "javascript:x"]
        {
            assert_eq!(
                run(StatusCode::OK, None, HTML, Some(referer)),
                (StatusCode::FOUND, Some("/".into())),
                "{referer}"
            );
        }
    }

    #[test]
    fn cross_origin_locations_are_reduced_to_their_path() {
        assert_eq!(
            run(
                StatusCode::FOUND,
                Some("https://evil.test/a?b"),
                "*/*",
                None
            ),
            (StatusCode::FOUND, Some("/a?b".into()))
        );
    }

    #[test]
    fn api_clients_keep_an_explicit_location_and_status() {
        assert_eq!(
            run(
                StatusCode::SEE_OTHER,
                Some("/next"),
                "application/json",
                None
            ),
            (StatusCode::SEE_OTHER, Some("/next".into()))
        );
        assert_eq!(
            run(StatusCode::OK, None, "application/json", Some("/page")),
            (StatusCode::OK, None)
        );
    }

    #[test]
    fn errors_keep_their_status_despite_a_referer() {
        assert_eq!(
            run(StatusCode::INTERNAL_SERVER_ERROR, None, HTML, Some("/page")),
            (StatusCode::INTERNAL_SERVER_ERROR, None)
        );
    }

    #[test]
    fn created_keeps_an_absolute_location() {
        assert_eq!(
            run(
                StatusCode::CREATED,
                Some("https://site.test/item/1"),
                "*/*",
                None
            ),
            (StatusCode::CREATED, Some("https://site.test/item/1".into()))
        );
    }

    #[test]
    fn explicit_root_location_wins_over_referer() {
        assert_eq!(
            run(StatusCode::FOUND, Some("/"), HTML, Some("/page")),
            (StatusCode::FOUND, Some("/".into()))
        );
    }

    #[test]
    fn html_with_zero_quality_is_not_html() {
        let mut headers = HeaderMap::new();
        headers
            .insert(header::ACCEPT, HeaderValue::from_static("text/html;q=0"));
        assert!(!accepts_html(&headers));
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/html;q=0.5"),
        );
        assert!(accepts_html(&headers));
    }

    #[test]
    fn referrer_spelling_is_accepted() {
        let mut request = HeaderMap::new();
        request.insert(header::ACCEPT, HeaderValue::from_static(HTML));
        request.insert("referrer", HeaderValue::from_static("/back"));
        let mut status = StatusCode::OK;
        let mut headers = HeaderMap::new();
        apply(&mut status, &mut headers, &request);
        assert_eq!(headers.get(header::LOCATION).unwrap(), "/back");
    }
}
