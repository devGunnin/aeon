//! Serves what agents published, from an origin of its own. Agent-written HTML and JavaScript run
//! there without Aeon's authority: this listener knows no API, and the API refuses its origin.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::stream;
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::assets::{self, Kind, Owner};
use crate::chat_images;
use crate::daemon::Ctx;
use crate::origin::{self, AllowedOrigin, is_loopback_host};

/// A fixed distance from the API's port, so that a proxy or a tunnel can be pointed at it.
const PORT_OFFSET: u16 = 10_000;
const CHUNK_BYTES: usize = 64 * 1024;
/// Ends every animation and transition of a page at once, where it would have come to rest. The
/// first layer of a page wins over whatever it marks important itself.
const STILL: &str = "<style>@layer aeon-still{*,::before,::after,::backdrop{\
    animation-duration:0s!important;animation-delay:0s!important;\
    animation-iteration-count:1!important;animation-timeline:auto!important;\
    transition-duration:0s!important;transition-delay:0s!important}}</style>";
/// How far into a page its doctype is looked for.
const DOCTYPE_WITHIN: u64 = 4 * 1024;
const SEC_FETCH_DEST: header::HeaderName = header::HeaderName::from_static("sec-fetch-dest");
/// Closes what a policy cannot: `preconnect` and the lookups that go before a refused request.
const CONNECTION_ALLOWLIST: header::HeaderName =
    header::HeaderName::from_static("connection-allowlist");

/// The origins of agent files: a loopback port and, for a proxied app, configured ones.
pub(crate) struct Site {
    port: u16,
    origins: Vec<AllowedOrigin>,
    /// Pages that may frame and read agent files: the app's own addresses.
    app_origins: Vec<String>,
}

impl Site {
    pub(crate) fn new(
        port: u16,
        app_port: u16,
        mut origins: Vec<AllowedOrigin>,
        allow_origins: &[AllowedOrigin],
    ) -> Site {
        assert_ne!(port, app_port, "agent files need an origin of their own");
        origins.retain(|origin| {
            let separate = !is_loopback_host(origin.host_name())
                && !allow_origins.iter().any(|app| app.is_same(origin));
            if !separate {
                eprintln!("aeon: ignoring asset_origin `{origin}`; use a separate proxy origin for agent files");
            }
            separate
        });
        let loopback = ["127.0.0.1", "localhost"].map(|name| format!("http://{name}:{app_port}"));
        let app_origins =
            loopback.into_iter().chain(allow_origins.iter().map(ToString::to_string)).collect();
        Site { port, origins, app_origins }
    }

    pub(crate) fn is_asset(&self, origin: &AllowedOrigin) -> bool {
        self.origins.iter().any(|asset| asset.is_same(origin))
    }

    /// Whether a proxy is set to serve agent files, as opposed to this machine alone.
    pub(crate) fn has_proxy_origin(&self) -> bool {
        !self.origins.is_empty()
    }

    /// Where the app opened at `host` finds agent files; `None` when no proxy serves them.
    pub(crate) fn origin_for(&self, host: &str) -> Option<String> {
        if is_loopback_host(host) {
            let name = Some(origin::host_name(host)).filter(|name| *name == "127.0.0.1");
            return Some(format!("http://{}:{}", name.unwrap_or("localhost"), self.port));
        }
        let name = origin::host_name(host);
        let same_host =
            self.origins.iter().find(|origin| origin.host_name().eq_ignore_ascii_case(name));
        same_host.or(self.origins.first()).map(ToString::to_string)
    }

    /// Whether a request's `Origin` is this site, which must never reach the API.
    pub(crate) fn is_origin(&self, scheme: &str, authority: &str) -> bool {
        (is_loopback_host(authority) && origin::port_of(authority) == Some(self.port))
            || self.origins.iter().any(|origin| origin.matches(scheme, authority))
    }

    /// The origin a request to this site was made to; `None` for a rebound or foreign host.
    fn requested(&self, headers: &HeaderMap) -> Option<String> {
        let host = only(headers, header::HOST)?;
        if is_loopback_host(host) {
            return Some(format!("http://{host}"));
        }
        self.origins.iter().find(|origin| origin.matches_host(host)).map(ToString::to_string)
    }
}

/// The header's value when it was sent exactly once, as text.
fn only(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Where agent files go for an app on `app_port`; 0, any free port, stays 0.
fn port_beside(app_port: u16) -> u16 {
    match app_port {
        0 => 0,
        port => port.checked_add(PORT_OFFSET).unwrap_or_else(|| port - PORT_OFFSET),
    }
}

pub(crate) async fn bind(app_port: u16) -> Result<TcpListener> {
    let wanted = port_beside(app_port);
    let listener = match TcpListener::bind(("127.0.0.1", wanted)).await {
        Err(err) if err.kind() == io::ErrorKind::AddrInUse && wanted != 0 => {
            eprintln!("aeon: port {wanted} is taken, agent files are served from a free port");
            TcpListener::bind(("127.0.0.1", 0)).await
        }
        bound => bound,
    };
    let listener = listener.with_context(|| format!("could not bind 127.0.0.1:{wanted}"))?;
    assert!(listener.local_addr()?.ip().is_loopback(), "agent files are only for this machine");
    Ok(listener)
}

pub(crate) async fn serve(
    listener: TcpListener,
    ctx: Arc<Ctx>,
    mut stopped: watch::Receiver<bool>,
) {
    let app = Router::new().route("/{owner}/{*path}", get(asset)).with_state(ctx);
    let shutdown = async move {
        // An error means the daemon handle is gone, which also ends the server.
        let _ = stopped.wait_for(|stop| *stop).await;
    };
    if let Err(err) = axum::serve(listener, app).with_graceful_shutdown(shutdown).await {
        eprintln!("aeon: the asset server stopped: {err}");
    }
}

#[derive(Deserialize)]
struct Wanted {
    /// The version the URL was made for.
    v: Option<String>,
    download: Option<String>,
    /// For a page in the middle of something else: shown without its animations.
    still: Option<String>,
}

async fn asset(
    State(ctx): State<Arc<Ctx>>,
    Path((owner, path)): Path<(String, String)>,
    Query(wanted): Query<Wanted>,
    headers: HeaderMap,
) -> Response {
    let Some(site) = ctx.site.requested(&headers) else {
        return (StatusCode::FORBIDDEN, "request Host is not allowed").into_response();
    };
    let home = ctx.home.clone();
    let opened = tokio::task::spawn_blocking(move || Opened::find(&home, &owner, &path));
    let mut response = match opened.await.context("opening the file stopped") {
        Ok(Ok(Some(file))) => file.respond(&wanted, only(&headers, header::RANGE)),
        Ok(Ok(None)) => (StatusCode::NOT_FOUND, "no such asset").into_response(),
        Ok(Err(err)) => unreadable(&err.into()),
        Err(err) => unreadable(&err),
    };
    let talk = if wanted.still.as_deref() == Some("talk") {
        let local = only(&headers, header::HOST).is_some_and(is_loopback_host);
        Some(ctx.talk.frame_parent(local).await.unwrap_or_else(|| "'none'".into()))
    } else {
        None
    };
    protect(&mut response, &site, &ctx.site.app_origins, &headers, talk.as_deref());
    response
}

fn unreadable(err: &anyhow::Error) -> Response {
    eprintln!("aeon: could not serve an asset: {err:#}");
    (StatusCode::INTERNAL_SERVER_ERROR, "the asset could not be read").into_response()
}

struct Opened {
    file: File,
    size: u64,
    version: String,
    mime: &'static str,
    /// The address is never given to other bytes.
    permanent: bool,
}

impl Opened {
    fn find(home: &std::path::Path, owner: &str, path: &str) -> io::Result<Option<Opened>> {
        let permanent = owner == chat_images::DIR;
        let file = match Owner::parse(owner) {
            _ if permanent => chat_images::open(home, path)?,
            Some(owner) => assets::open(home, owner, path)?,
            None => None,
        };
        let Some(mut file) = file else { return Ok(None) };
        let found = file.metadata()?;
        let mime = match known_mime(path) {
            Some(mime) => mime,
            None => {
                let kind = Kind::of_content(&assets::read_head(&mut file)?);
                file.seek(SeekFrom::Start(0))?;
                if kind == Kind::Text { PLAIN } else { UNKNOWN }
            }
        };
        let version = assets::version(&found)?;
        Ok(Some(Opened { size: found.len(), version, file, mime, permanent }))
    }

    fn respond(mut self, wanted: &Wanted, range: Option<&str>) -> Response {
        if wanted.still.is_some() && self.mime == HTML {
            return self.respond_still(wanted).unwrap_or_else(|err| unreadable(&err.into()));
        }
        let (status, part) = match range.map(|range| parse_range(range, self.size)) {
            None | Some(Asked::Everything) => (StatusCode::OK, 0..self.size),
            Some(Asked::Part(part)) => (StatusCode::PARTIAL_CONTENT, part),
            Some(Asked::Nothing) => {
                let total = [(header::CONTENT_RANGE, format!("bytes */{}", self.size))];
                return (StatusCode::RANGE_NOT_SATISFIABLE, total).into_response();
            }
        };
        if let Err(err) = self.file.seek(SeekFrom::Start(part.start)) {
            return unreadable(&err.into());
        }
        let length = part.end - part.start;
        let headers = [
            (header::CONTENT_TYPE, self.mime.to_owned()),
            (header::CONTENT_LENGTH, length.to_string()),
            (header::ACCEPT_RANGES, "bytes".into()),
            (header::CACHE_CONTROL, self.cache_rule(wanted).into()),
        ];
        let body = body_of(tokio::fs::File::from_std(self.file).take(length));
        let mut response = (status, headers, body).into_response();
        let set = response.headers_mut();
        if status == StatusCode::PARTIAL_CONTENT {
            let text = format!("bytes {}-{}/{}", part.start, part.end - 1, self.size);
            set.insert(header::CONTENT_RANGE, text.parse().expect("digits are a header value"));
        }
        // Native PDF viewers can submit form input outside the page's network policy.
        if wanted.download.is_some() || matches!(self.mime, UNKNOWN | PDF) {
            set.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
        }
        response
    }

    /// The whole page with `STILL` in it.
    fn respond_still(mut self, wanted: &Wanted) -> io::Result<Response> {
        let mut start = Vec::new();
        (&mut self.file).take(DOCTYPE_WITHIN).read_to_end(&mut start)?;
        let at = after_doctype(&start);
        start.splice(at..at, STILL.bytes());
        let length = self.size + STILL.len() as u64;
        let headers = [
            (header::CONTENT_TYPE, HTML.to_owned()),
            (header::CONTENT_LENGTH, length.to_string()),
            (header::CACHE_CONTROL, self.cache_rule(wanted).into()),
        ];
        let rest = tokio::fs::File::from_std(self.file);
        let page = AsyncReadExt::chain(io::Cursor::new(start), rest).take(length);
        Ok((headers, body_of(page)).into_response())
    }

    fn cache_rule(&self, wanted: &Wanted) -> &'static str {
        let current = self.permanent || wanted.v.as_deref() == Some(self.version.as_str());
        if self.mime == PDF {
            "no-store"
        } else if current {
            "private, max-age=31536000, immutable"
        } else {
            "no-cache"
        }
    }
}

/// Where the first element of a page may go. Before its doctype the page would lose its layout.
fn after_doctype(page: &[u8]) -> usize {
    let start = if page.starts_with(b"\xef\xbb\xbf") { 3 } else { 0 };
    let mut at = start;
    loop {
        at += page[at..].iter().take_while(|byte| byte.is_ascii_whitespace()).count();
        let rest = &page[at..];
        let doctype = rest.get(..9).is_some_and(|word| word.eq_ignore_ascii_case(b"<!doctype"));
        let end: &[u8] = if doctype {
            b">"
        } else if rest.starts_with(b"<!--") {
            b"-->"
        } else {
            return start;
        };
        let Some(length) = rest.windows(end.len()).position(|bytes| bytes == end) else {
            return start;
        };
        at += length + end.len();
        if doctype {
            return at;
        }
    }
}

fn body_of(bytes: impl AsyncRead + Send + Unpin + 'static) -> Body {
    Body::from_stream(stream::try_unfold(bytes, async |mut bytes| {
        let mut chunk = Vec::with_capacity(CHUNK_BYTES);
        let read = (&mut bytes).take(CHUNK_BYTES as u64).read_to_end(&mut chunk).await?;
        Ok::<_, io::Error>((read > 0).then_some((chunk, bytes)))
    }))
}

#[derive(Debug, PartialEq)]
enum Asked {
    Everything,
    Part(Range<u64>),
    Nothing,
}

/// One byte range, as media players ask for. Anything else gets the whole file, as RFC 9110 allows.
fn parse_range(header: &str, size: u64) -> Asked {
    let Some((first, last)) = header.strip_prefix("bytes=").and_then(|range| range.split_once('-'))
    else {
        return Asked::Everything;
    };
    let range = match (first.trim().parse::<u64>(), last.trim()) {
        (Ok(first), "") => first..size,
        (Ok(first), last) => match last.parse::<u64>() {
            Ok(last) if last >= first => first..last.saturating_add(1).min(size),
            _ => return Asked::Everything,
        },
        (Err(_), last) if first.trim().is_empty() => match last.parse::<u64>() {
            Ok(tail) => size.saturating_sub(tail)..size,
            Err(_) => return Asked::Everything,
        },
        _ => return Asked::Everything,
    };
    if range.is_empty() { Asked::Nothing } else { Asked::Part(range) }
}

const PLAIN: &str = "text/plain; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const PDF: &str = "application/pdf";
const UNKNOWN: &str = "application/octet-stream";

/// Types a browser may act on are named here; `nosniff` keeps it from guessing others.
fn known_mime(path: &str) -> Option<&'static str> {
    Some(match assets::extension(path).as_str() {
        "png" | "apng" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "pdf" => PDF,
        "html" | "htm" => HTML,
        "md" | "markdown" | "diff" | "patch" => PLAIN,
        "json" => "application/json",
        // What a page with files beside it loads.
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        _ => return None,
    })
}

/// What the bytes may do in a browser. This is what keeps a rendered asset powerless.
fn protect(
    response: &mut Response,
    site: &str,
    app_origins: &[String],
    asked: &HeaderMap,
    talk: Option<&str>,
) {
    let mime = response.headers().get(header::CONTENT_TYPE).and_then(|mime| mime.to_str().ok());
    let framed_by = format!("frame-ancestors {}", app_origins.join(" "));
    let policy = match mime {
        // `sandbox` without allow-same-origin: scripts run in an origin that is nobody's. Only
        // files beside the page load. Connection-Allowlist also covers speculative connections.
        Some(HTML) => {
            // `frame-src` of the app keeps a framed page here. Alone in a tab it could leave.
            let alone = only(asked, SEC_FETCH_DEST) == Some("document");
            // Talk may frame a static view only. It never gets CORS read access.
            let scripts = if alone || talk.is_some() { "" } else { " allow-scripts" };
            let framed_by = match talk {
                Some(parent) => format!("frame-ancestors {parent}"),
                None => framed_by,
            };
            format!(
                "sandbox{scripts}; default-src {site} data: blob: 'unsafe-inline' 'unsafe-eval'; \
                 connect-src 'none'; form-action 'none'; webrtc 'block'; {framed_by}"
            )
        }
        // SVG can carry script; here it, and everything else, runs none.
        _ => format!(
            "sandbox; default-src 'none'; img-src {site} data:; media-src {site}; \
             style-src 'unsafe-inline'; font-src data:; {framed_by}"
        ),
    };
    let headers = response.headers_mut();
    if talk.is_some() {
        // The parent can change when the companion restarts.
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    let policy = HeaderValue::from_str(&policy).expect("origins are validated");
    headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    headers.insert(CONNECTION_ALLOWLIST, HeaderValue::from_static("(response-origin)"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::VARY, HeaderValue::from_static("Origin, Sec-Fetch-Dest"));
    // Only the app may read the bytes. A sandboxed page asks as `null` and gets nothing.
    let asking = only(asked, header::ORIGIN);
    if let Some(app) = asking.and_then(|asking| app_origins.iter().find(|app| *app == asking)) {
        let app = HeaderValue::from_str(app).expect("origins are validated");
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, app);
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("connection-allowlist"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origins(list: &str) -> Vec<AllowedOrigin> {
        AllowedOrigin::parse_list(list).unwrap()
    }

    #[test]
    fn a_range_is_clipped_to_the_file_and_refused_past_its_end() {
        assert_eq!(parse_range("bytes=0-", 10), Asked::Part(0..10));
        assert_eq!(parse_range("bytes=2-4", 10), Asked::Part(2..5));
        assert_eq!(parse_range("bytes=2-99", 10), Asked::Part(2..10));
        assert_eq!(parse_range("bytes=-3", 10), Asked::Part(7..10));
        assert_eq!(parse_range("bytes=-99", 10), Asked::Part(0..10));
        for empty in ["bytes=10-", "bytes=12-14", "bytes=-0"] {
            assert_eq!(parse_range(empty, 10), Asked::Nothing, "{empty}");
        }
        assert_eq!(parse_range("bytes=0-", 0), Asked::Nothing);
        for other in ["bytes=4-2", "bytes=0-1,3-4", "bytes=x-", "items=0-1", "bytes=-", ""] {
            assert_eq!(parse_range(other, 10), Asked::Everything, "{other}");
        }
    }

    #[test]
    fn a_still_page_keeps_its_doctype_first() {
        for (before, after) in [
            ("<!DOCTYPE html>", "<html lang=en><p>x"),
            ("\u{feff}\n<!-- a > b -->\n<!doctype html>", "\n<p>x"),
            ("", "<p>no doctype"),
            ("\u{feff}", "<p>no doctype"),
            ("", "<!-- never closed"),
            ("", "<!doctype html"),
            ("", ""),
        ] {
            let page = format!("{before}{after}");
            assert_eq!(&page[..after_doctype(page.as_bytes())], before, "{page}");
        }
    }

    #[test]
    fn every_app_port_has_one_beside_it() {
        for (app, files) in
            [(0, 0), (80, 10_080), (7420, 17_420), (55_536, 45_536), (65_535, 55_535)]
        {
            assert_eq!(port_beside(app), files, "{app}");
        }
    }

    #[test]
    fn agent_files_never_share_an_origin_with_the_app() {
        let app = origins("https://aeon.example.ts.net");
        for same in [
            "https://aeon.example.ts.net",
            "https://AEON.example.ts.net:443",
            "http://localhost:7420",
            "http://127.0.0.1",
        ] {
            let site = Site::new(17420, 7420, origins(same), &app);
            assert_eq!(site.origin_for("aeon.example.ts.net"), None, "{same}");
            assert_eq!(
                site.origin_for("localhost:7420").as_deref(),
                Some("http://localhost:17420")
            );
        }
        let v6 = origins("http://[fd00::1]:7420");
        for same in ["http://[fd00:0:0::1]:7420", "http://[FD00::1]:7420"] {
            assert!(Site::new(17420, 7420, origins(same), &v6).origins.is_empty(), "{same}");
        }
        let files = "https://aeon.example.ts.net:8443, https://files.example";
        let site = Site::new(17420, 7420, origins(files), &app);
        for (host, origin) in [
            ("127.0.0.1:7420", "http://127.0.0.1:17420"),
            ("localhost:7420", "http://localhost:17420"),
            ("[::1]:7420", "http://localhost:17420"),
            ("aeon.example.ts.net", "https://aeon.example.ts.net:8443"),
            ("other.example", "https://aeon.example.ts.net:8443"),
        ] {
            assert_eq!(site.origin_for(host).as_deref(), Some(origin), "{host}");
        }
        assert!(site.is_origin("http", "localhost:17420"));
        assert!(site.is_origin("https", "files.example"));
        assert!(!site.is_origin("http", "localhost:7420"));
        assert!(site.has_proxy_origin());
        let site = Site::new(17420, 7420, Vec::new(), &app);
        assert!(!site.has_proxy_origin(), "loopback alone is not a proxy");
        assert_eq!(site.origin_for("aeon.example.ts.net"), None, "never the app's own origin");
    }
}
