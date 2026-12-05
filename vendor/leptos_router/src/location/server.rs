use super::{Url, BASE};
use crate::params::ParamsMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestUrl(Arc<str>);

impl RequestUrl {
    /// Creates a server-side request URL from a path.
    pub fn new(path: &str) -> Self {
        Self(path.into())
    }
}

impl AsRef<str> for RequestUrl {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Default for RequestUrl {
    fn default() -> Self {
        Self::new("/")
    }
}

impl RequestUrl {
    pub fn parse(&self) -> Result<Url, url::ParseError> {
        match self.parse_plain() {
            Some(url) => Ok(url),
            None => self.parse_with_base(BASE),
        }
    }

    /// Splits an origin-form target (`/path?query`) without the `url`
    /// crate. Only taken when every byte is one the full parser would copy
    /// through unchanged; anything else returns `None`.
    fn parse_plain(&self) -> Option<Url> {
        fn unreserved(byte: u8) -> bool {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~')
        }
        let (path, search) = match self.0.split_once('?') {
            Some((path, search)) => (path, search),
            None => (&*self.0, ""),
        };
        let plain_path = path.starts_with('/')
            && !path.starts_with("//")
            && !path.contains("/.")
            && path.bytes().all(|b| unreserved(b) || matches!(b, b'/' | b'.'));
        let plain_search = search
            .bytes()
            .all(|b| unreserved(b) || matches!(b, b'.' | b'=' | b'&'));
        if !plain_path || !plain_search {
            return None;
        }
        let search_params = if search.is_empty() {
            ParamsMap::default()
        } else {
            url::form_urlencoded::parse(search.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect::<ParamsMap>()
        };
        Some(Url {
            origin: BASE.to_string(),
            path: path.to_string(),
            search: search.to_string(),
            search_params,
            hash: Default::default(),
        })
    }

    pub fn parse_with_base(&self, base: &str) -> Result<Url, url::ParseError> {
        let base = url::Url::parse(base)?;
        let url = url::Url::options().base_url(Some(&base)).parse(&self.0)?;

        let search_params = url
            .query_pairs()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<ParamsMap>();

        Ok(Url {
            origin: url.origin().unicode_serialization(),
            path: url.path().to_string(),
            search: url.query().unwrap_or_default().to_string(),
            search_params,
            hash: Default::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::RequestUrl;

    #[test]
    pub fn plain_parse_matches_full_parse() {
        let plain = [
            "/",
            "/foo/bar",
            "/foo/bar/",
            "/a.b/c-d_e~f",
            "/foo?",
            "/foo?a=1&b=2",
            "/foo?a=&=b&c&&d=1.5",
            "/foo//bar",
        ];
        for target in plain {
            let req = RequestUrl::new(target);
            assert_eq!(
                req.parse_plain(),
                Some(req.parse_with_base(super::BASE).unwrap()),
                "{target}"
            );
        }
        let not_plain = [
            "",
            "foo",
            "//host/foo",
            "/../foo",
            "/foo/./bar",
            "/foo/.hidden",
            "/a%20b",
            "/a b",
            "/caf\u{e9}",
            "/foo?a=b+c",
            "/foo?a=%20",
            "/foo#hash",
            "/foo?a=1#hash",
            "https://www.example.com/foo",
        ];
        for target in not_plain {
            assert_eq!(RequestUrl::new(target).parse_plain(), None, "{target}");
        }
    }

    #[test]
    pub fn should_parse_url_without_origin() {
        let url = RequestUrl::new("/foo/bar").parse().unwrap();
        assert_eq!(url.path(), "/foo/bar");
    }

    #[test]
    pub fn should_not_parse_url_without_slash() {
        let url = RequestUrl::new("foo/bar").parse().unwrap();
        assert_eq!(url.path(), "/foo/bar");
    }

    #[test]
    pub fn should_parse_with_base() {
        let url = RequestUrl::new("https://www.example.com/foo/bar")
            .parse()
            .unwrap();
        assert_eq!(url.origin(), "https://www.example.com");
        assert_eq!(url.path(), "/foo/bar");
    }
}
