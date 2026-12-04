//! Native static files: `--assets /pkg=target/site/pkg`.
//!
//! Every regular file under the directory is read into memory at startup,
//! keyed by its relative path. A request under the prefix is percent-decoded
//! once and looked up exactly, so only files that existed at startup can be
//! served and no request path ever reaches the filesystem. These requests
//! never enter the guest.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};

struct File {
    bytes: Vec<u8>,
    content_type: &'static str,
    etag: String,
}

pub(crate) struct Mount {
    prefix: String,
    files: HashMap<String, File>,
}

#[derive(Clone, Default)]
pub(crate) struct Assets {
    mounts: Arc<[Mount]>,
    cache_control: Option<Arc<str>>,
}

impl Assets {
    /// Parses `--assets` values of the form `/prefix=dir`.
    pub(crate) fn load(
        specs: &[String],
        cache_control: Option<String>,
    ) -> Result<Self> {
        let mut mounts = Vec::new();
        for spec in specs {
            let (prefix, dir) = spec.split_once('=').with_context(|| {
                format!("--assets {spec}: expected /prefix=dir")
            })?;
            let prefix = prefix.trim_end_matches('/');
            if !prefix.starts_with('/') {
                bail!("--assets {spec}: prefix must start with /");
            }
            let root = Path::new(dir)
                .canonicalize()
                .with_context(|| format!("--assets {spec}: {dir}"))?;
            let mut files = HashMap::new();
            walk(&root, &root, &mut files, &mut HashSet::new())?;
            eprintln!(
                "serving {} files under {prefix}/ from {}",
                files.len(),
                root.display()
            );
            mounts.push(Mount {
                prefix: prefix.to_owned(),
                files,
            });
        }
        Ok(Self {
            mounts: mounts.into(),
            cache_control: cache_control.map(Into::into),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.mounts.is_empty()
    }

    /// Writes the response for `target` if it is under a mount.
    pub(crate) fn respond(
        &self,
        method: &[u8],
        target: &[u8],
        headers: &[u8],
        out: &mut Vec<u8>,
    ) -> bool {
        let path = target
            .split(|byte| *byte == b'?')
            .next()
            .unwrap_or_default();
        let Some((mount, rest)) = self.mounts.iter().find_map(|mount| {
            let rest = path.strip_prefix(mount.prefix.as_bytes())?;
            Some((mount, rest.strip_prefix(b"/")?))
        }) else {
            return false;
        };
        let head = method == b"HEAD";
        if method != b"GET" && !head {
            simple(out, 405, "Method not allowed");
            return true;
        }
        let file = decode(rest).and_then(|key| mount.files.get(&key));
        let Some(file) = file else {
            simple(out, 404, "Not found");
            return true;
        };
        let fresh = header(headers, "if-none-match").is_some_and(|value| {
            value.split(',').map(str::trim).any(|candidate| {
                candidate == "*"
                    || candidate.trim_start_matches("W/") == file.etag
            })
        });
        let status = if fresh { "304 Not Modified" } else { "200 OK" };
        let _ = write!(
            out,
            "HTTP/1.1 {status}\r\ncontent-type: {}\r\nx-content-type-options: nosniff\r\netag: {}\r\n",
            file.content_type, file.etag
        );
        if let Some(value) = &self.cache_control {
            let _ = write!(out, "cache-control: {value}\r\n");
        }
        if fresh {
            out.extend_from_slice(b"\r\n");
            return true;
        }
        let _ = write!(out, "content-length: {}\r\n\r\n", file.bytes.len());
        if !head {
            out.extend_from_slice(&file.bytes);
        }
        true
    }
}

fn walk(
    root: &Path,
    dir: &Path,
    files: &mut HashMap<String, File>,
    seen: &mut HashSet<PathBuf>,
) -> Result<()> {
    // A symlink back to a directory already walked would loop forever.
    if !seen.insert(dir.to_path_buf()) {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let path: PathBuf = entry?.path().canonicalize()?;
        // A symlink that leads outside the root is skipped.
        if !path.starts_with(root) {
            continue;
        }
        if path.is_dir() {
            walk(root, &path, files, seen)?;
        } else if path.is_file() {
            let Some(key) = path
                .strip_prefix(root)
                .ok()
                .and_then(|relative| relative.to_str())
                .map(|relative| relative.replace('\\', "/"))
            else {
                continue;
            };
            let bytes = std::fs::read(&path)?;
            let etag = etag_of(&bytes);
            let content_type = content_type(&key);
            files.insert(
                key,
                File {
                    bytes,
                    content_type,
                    etag,
                },
            );
        }
    }
    Ok(())
}

fn simple(out: &mut Vec<u8>, status: u16, message: &str) {
    let _ = write!(
        out,
        "HTTP/1.1 {status} {}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\n\r\n{message}",
        crate::imports::reason(status),
        message.len()
    );
}

fn header<'a>(headers: &'a [u8], name: &str) -> Option<&'a str> {
    headers.split(|byte| *byte == b'\n').find_map(|line| {
        let line = std::str::from_utf8(line).ok()?;
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// One percent-decoding pass, refusing malformed escapes and non-UTF-8.
fn decode(input: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            let high = char::from(*input.get(i + 1)?).to_digit(16)?;
            let low = char::from(*input.get(i + 2)?).to_digit(16)?;
            out.push(u8::try_from(high * 16 + low).ok()?);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn etag_of(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("\"{hash:016x}-{:x}\"", bytes.len())
}

fn content_type(path: &str) -> &'static str {
    let ext = path
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "wasm" => "application/wasm",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount() -> Assets {
        let mut files = HashMap::new();
        for (key, bytes) in [("app.js", &b"js"[..]), ("a b/c.wasm", b"\0asm")] {
            files.insert(
                key.to_owned(),
                File {
                    bytes: bytes.to_vec(),
                    content_type: content_type(key),
                    etag: etag_of(bytes),
                },
            );
        }
        Assets {
            mounts: Arc::from(vec![Mount {
                prefix: "/pkg".to_owned(),
                files,
            }]),
            cache_control: Some("public, max-age=60".into()),
        }
    }

    fn get(
        assets: &Assets,
        method: &str,
        target: &str,
        headers: &str,
    ) -> Option<String> {
        let mut out = Vec::new();
        assets
            .respond(
                method.as_bytes(),
                target.as_bytes(),
                headers.as_bytes(),
                &mut out,
            )
            .then(|| String::from_utf8_lossy(&out).into_owned())
    }

    #[cfg(unix)]
    #[test]
    fn symlink_loop_is_walked_once() {
        let dir = std::env::temp_dir()
            .join(format!("lean-assets-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/app.js"), "js").unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("sub/up")).unwrap();
        let root = dir.canonicalize().unwrap();
        let mut files = HashMap::new();
        walk(&root, &root, &mut files, &mut HashSet::new()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(files.keys().collect::<Vec<_>>(), ["sub/app.js"]);
    }

    #[test]
    fn serves_files_with_headers() {
        let assets = mount();
        let out = get(&assets, "GET", "/pkg/app.js?v=1", "").unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n"), "{out}");
        assert!(
            out.contains("content-type: text/javascript; charset=utf-8\r\n")
        );
        assert!(out.contains("x-content-type-options: nosniff\r\n"));
        assert!(out.contains("cache-control: public, max-age=60\r\n"));
        assert!(out.ends_with("content-length: 2\r\n\r\njs"), "{out}");
        let out = get(&assets, "GET", "/pkg/a%20b/c.wasm", "").unwrap();
        assert!(out.contains("application/wasm"));
    }

    #[test]
    fn head_and_revalidation() {
        let assets = mount();
        let out = get(&assets, "HEAD", "/pkg/app.js", "").unwrap();
        assert!(out.ends_with("content-length: 2\r\n\r\n"), "{out}");
        let etag = etag_of(b"js");
        let out = get(
            &assets,
            "GET",
            "/pkg/app.js",
            &format!("If-None-Match: {etag}\r\n"),
        )
        .unwrap();
        assert!(out.starts_with("HTTP/1.1 304"), "{out}");
        assert!(out.ends_with("\r\n\r\n"));
    }

    #[test]
    fn only_known_files_under_the_prefix() {
        let assets = mount();
        assert!(get(&assets, "GET", "/pkgx/app.js", "").is_none());
        assert!(get(&assets, "GET", "/", "").is_none());
        for target in [
            "/pkg/../app.js",
            "/pkg/%2e%2e/app.js",
            "/pkg/a%2fb",
            "/pkg/%",
            "/pkg/",
        ] {
            let out = get(&assets, "GET", target, "").unwrap();
            assert!(out.starts_with("HTTP/1.1 404"), "{target}: {out}");
        }
        let out = get(&assets, "POST", "/pkg/app.js", "").unwrap();
        assert!(out.starts_with("HTTP/1.1 405"));
    }

    #[test]
    fn loads_a_directory_and_skips_escaping_symlinks() {
        let root = std::env::temp_dir()
            .join(format!("lean-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("site/nested")).unwrap();
        std::fs::write(root.join("site/nested/x.css"), "body{}").unwrap();
        std::fs::write(root.join("secret.txt"), "no").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            root.join("secret.txt"),
            root.join("site/leak.txt"),
        )
        .unwrap();
        let spec = format!("/pkg={}", root.join("site").display());
        let assets = Assets::load(&[spec], None).unwrap();
        assert!(
            get(&assets, "GET", "/pkg/nested/x.css", "")
                .unwrap()
                .ends_with("body{}")
        );
        assert!(
            get(&assets, "GET", "/pkg/leak.txt", "")
                .unwrap()
                .starts_with("HTTP/1.1 404")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
