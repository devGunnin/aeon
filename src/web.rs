//! The web app's files: built into the binary, or read from `--web DIR` while working on it.

use std::borrow::Cow;
use std::path::Path;

use anyhow::{Context, Result};
use axum::http::header;
use axum::response::{IntoResponse, Response};

// A policy source cannot name an IPv6 address; the daemon listens on 127.0.0.1 only.
const CSP: &str = "default-src 'self'; connect-src 'self' ws://127.0.0.1:* ws://localhost:*; \
img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

macro_rules! embed {
    ($name:literal) => {
        ($name, include_bytes!(concat!("../web/", $name)) as &[u8])
    };
}

const FILES: &[(&str, &[u8])] = &[
    embed!("index.html"),
    embed!("favicon.svg"),
    embed!("base.css"),
    embed!("chat.css"),
    embed!("agents.css"),
    embed!("board.css"),
    embed!("theme.js"),
    embed!("app.js"),
    embed!("api.js"),
    embed!("dom.js"),
    embed!("state.js"),
    embed!("markdown.js"),
    embed!("commands.js"),
    embed!("composer.js"),
    embed!("chat.js"),
    embed!("agents.js"),
    embed!("queue.js"),
    embed!("item.js"),
    embed!("notes.js"),
];

/// The file `name` with its headers, from `dir` when given, else built in; `None` if unknown.
pub async fn file(dir: Option<&Path>, name: &str) -> Result<Option<Response>> {
    if !is_plain_name(name) {
        return Ok(None);
    }
    let bytes = match dir {
        Some(dir) => read(&dir.join(name)).await?.map(Cow::Owned),
        None => embedded(name).map(Cow::Borrowed),
    };
    Ok(bytes.map(|bytes| respond(name, bytes)))
}

/// A flat file name that cannot leave its directory.
fn is_plain_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    !name.is_empty() && !name.starts_with('.') && name.chars().all(plain)
}

fn embedded(name: &str) -> Option<&'static [u8]> {
    FILES.iter().find(|(file, _)| *file == name).map(|(_, bytes)| *bytes)
}

async fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("could not read {}", path.display())),
    }
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("json") => "application/json",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn respond(name: &str, bytes: Cow<'static, [u8]>) -> Response {
    debug_assert!(is_plain_name(name), "only checked names are served");
    let headers = [
        (header::CONTENT_TYPE, content_type(name)),
        (header::CACHE_CONTROL, "no-cache"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    let mut response = (headers, bytes).into_response();
    if name == "index.html" {
        let policy = header::HeaderValue::from_static(CSP);
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::{FILES, is_plain_name};

    #[test]
    fn every_file_of_the_web_app_is_built_in() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
        for entry in std::fs::read_dir(dir).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(FILES.iter().any(|(file, _)| *file == name), "{name} is not embedded");
            assert!(is_plain_name(&name), "{name} could not be served");
        }
    }

    #[test]
    fn only_plain_names_are_looked_up() {
        for name in ["", ".", "..", ".env", "../app.js", "a/b", "a\\b", "app js", "é.js"] {
            assert!(!is_plain_name(name), "{name:?}");
        }
        assert!(is_plain_name("app-2_x.min.js"));
    }
}
