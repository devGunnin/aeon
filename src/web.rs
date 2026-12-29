//! The web app's files: built into the binary, or read from `--web DIR` while working on it.

use std::borrow::Cow;
use std::path::Path;

use anyhow::{Context, Result};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use tokio::io::AsyncReadExt;

use crate::origin::AllowedOrigin;

const CSP_CONNECT: &str =
    "default-src 'self'; connect-src 'self' ws://127.0.0.1:* ws://localhost:*";
const CSP_REST: &str = "; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

macro_rules! embed {
    ($name:literal) => {
        ($name, include_bytes!(concat!("../web/", $name)) as &[u8])
    };
}

const FILES: &[(&str, &[u8])] = &[
    embed!("index.html"),
    embed!("favicon.svg"),
    embed!("apple-touch-icon.png"),
    embed!("manifest.webmanifest"),
    embed!("icon-192.png"),
    embed!("icon-512.png"),
    embed!("base.css"),
    embed!("chat.css"),
    embed!("images.css"),
    embed!("inbox.css"),
    embed!("agents.css"),
    embed!("board.css"),
    embed!("profile.css"),
    embed!("usage.css"),
    embed!("shelf.css"),
    embed!("orchestrator.css"),
    embed!("dictation.css"),
    embed!("setup.css"),
    embed!("packs.css"),
    embed!("loading.js"),
    embed!("theme.js"),
    embed!("app.js"),
    embed!("api.js"),
    embed!("dom.js"),
    embed!("state.js"),
    embed!("markdown.js"),
    embed!("commands.js"),
    embed!("composer.js"),
    embed!("dictation.js"),
    embed!("dictation-session.js"),
    embed!("dictation-setup.js"),
    embed!("dictation-mic.js"),
    embed!("dictation-worklet.js"),
    embed!("chat.js"),
    embed!("chat-assets.js"),
    embed!("chat-images.js"),
    embed!("attach.js"),
    embed!("shrink.js"),
    embed!("inbox.js"),
    embed!("card.js"),
    embed!("canvas.js"),
    embed!("card-talk.js"),
    embed!("facets.js"),
    embed!("proof.js"),
    embed!("evidence.js"),
    embed!("agents.js"),
    embed!("queue.js"),
    embed!("item.js"),
    embed!("notes.js"),
    embed!("profile.js"),
    embed!("vision.js"),
    embed!("packs.js"),
    embed!("usage.js"),
    embed!("usage-charts.js"),
    embed!("shelf.js"),
    embed!("shelf-grid.js"),
    embed!("stage.js"),
    embed!("place.js"),
    embed!("asset.js"),
    embed!("diff.js"),
    embed!("json.js"),
    embed!("orchestrator.js"),
    embed!("setup.js"),
    embed!("setup-assistant.js"),
    embed!("setup-draft.js"),
    embed!("setup-lines.js"),
    embed!("setup-pack.js"),
    embed!("setup-save.js"),
    embed!("setup-standing.js"),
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

/// Reads a regular file. A link at the end of `path` is not followed: it could lead out
/// of the directory. Such a link, like a missing file or a directory, is `None`.
async fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let unreadable = || format!("could not read {}", path.display());
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW);
    let mut file = match options.open(path).await {
        Ok(file) => file,
        Err(err) => match err.raw_os_error() {
            Some(libc::ENOENT | libc::ELOOP | libc::EISDIR | libc::ENAMETOOLONG) => {
                return Ok(None);
            }
            _ => return Err(err).with_context(unreadable),
        },
    };
    if !file.metadata().await.with_context(unreadable)?.is_file() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).await.with_context(unreadable)?;
    Ok(Some(bytes))
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("json") => "application/json",
        Some("webmanifest") => "application/manifest+json",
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
        set_policy(&mut response, "", None);
    }
    response
}

/// `site` is the origin of agent files: the page shows them, and never runs them as its own.
fn set_policy(response: &mut Response, sockets: &str, site: Option<&str>) {
    let media = match site {
        Some(site) => {
            format!(" {site}; img-src 'self' data: {site}; media-src {site}; frame-src {site}")
        }
        None => "; img-src 'self' data:".into(),
    };
    let policy = format!("{CSP_CONNECT}{sockets}{media}{CSP_REST}");
    let value = header::HeaderValue::from_str(&policy).expect("CSP sources are validated");
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, value);
}

pub(crate) fn allow_sources(
    response: &mut Response,
    host: &str,
    origins: &[AllowedOrigin],
    site: Option<&str>,
) {
    if !response.headers().contains_key(header::CONTENT_SECURITY_POLICY) {
        return;
    }
    // Some browsers require an explicit WebSocket source even for same-origin connections.
    let mut sources = String::new();
    for origin in origins.iter().filter(|origin| origin.matches_host(host)) {
        sources.push(' ');
        sources.push_str(&origin.websocket_source());
    }
    set_policy(response, &sources, site);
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
