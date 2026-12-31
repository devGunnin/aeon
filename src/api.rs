//! The HTTP and WebSocket API on 127.0.0.1; `docs/api.md` is its reference. The web app
//! uses nothing else.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context, ensure};
use axum::body::Body;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{Extensions, HeaderMap, StatusCode, Version, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use http_body_util::LengthLimitError;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use tower_http::compression::CompressionLayer;

use crate::caller::{self, Link};
use crate::chat_images::{MAX_MESSAGE_BYTES, Upload};
use crate::daemon::Ctx;
use crate::orchestrator::{self, stream_message};
use crate::origin::{self, is_loopback_host};
use crate::profile::{MODE, pack};
use crate::store::{SETTINGS, SettingsWrite, setting};
use crate::{assets, cards, chat, dictation, diff, quota, setup, web};

const ERROR_BYTES: usize = 4096;
const REPLAY_PAGE: i64 = 1000;

type Shared = State<Arc<Ctx>>;

/// A request that could not be served.
struct ApiError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(err: E) -> Self {
        ApiError(err.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let message = format!("{:#}", self.0);
        let missing = message.starts_with("no item #")
            || message.starts_with("no card c")
            || message.starts_with("no memory")
            || message.starts_with("no directive")
            || message.starts_with("no pending profile suggestion")
            || message.starts_with("no web file");
        let status = if self.0.is::<SettingsWrite>() {
            StatusCode::INTERNAL_SERVER_ERROR
        } else if missing {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

type Reply = Result<Json<Value>, ApiError>;

pub async fn serve(listener: TcpListener, ctx: Arc<Ctx>, mut stopped: watch::Receiver<bool>) {
    let app = router(ctx).into_make_service_with_connect_info::<Link>();
    let shutdown = async move {
        // An error means the daemon handle is gone, which also ends the server.
        let _ = stopped.wait_for(|stop| *stop).await;
    };
    if let Err(err) = axum::serve(listener, app).with_graceful_shutdown(shutdown).await {
        eprintln!("aeon: the API server stopped: {err}");
    }
}

pub fn router(ctx: Arc<Ctx>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/assets/{name}", get(asset))
        .route("/api/status", get(status))
        .route("/api/chat", get(chat_list).post(chat_post))
        .route("/api/talk/open", post(open_talk))
        .route("/api/talk/handoff", post(handoff))
        .route("/api/chat/images", post(chat_show).layer(DefaultBodyLimit::max(MAX_MESSAGE_BYTES)))
        .route("/api/dictation", get(dictation_standing))
        .route("/api/dictation/setup", post(dictation_start).delete(dictation_stop))
        .route("/api/dictation/transcribe", post(dictation_transcribe))
        .route("/api/items", get(items))
        .route("/api/items/{id}", get(item))
        .route("/api/items/{id}/cancel", post(item_cancel))
        .route("/api/items/{id}/retry", post(item_retry))
        .route("/api/items/{id}/log", get(item_log))
        .route("/api/items/{id}/diff", get(item_diff))
        .route("/api/cards", get(card_list))
        .route("/api/cards/{id}", get(card))
        .route("/api/cards/{id}/evidence", get(card_evidence))
        .route("/api/cards/{id}/messages", post(card_say))
        .route("/api/cards/{id}/recheck", post(card_recheck))
        .route("/api/cards/{id}/resolve", post(card_resolve))
        .route("/api/agents", get(agents))
        .route("/api/assets", get(shelves))
        .route("/api/memory", get(memory))
        .route("/api/memory/{id}", delete(memory_forget))
        .route("/api/directives", get(directives).post(directive_set))
        .route("/api/directives/{id}", delete(directive_clear))
        .route("/api/vision/{repo}", get(vision).post(vision_propose))
        .route("/api/cards/{id}/vision", get(vision_change))
        .route("/api/profile", get(profile_index))
        .route("/api/profile/document", get(profile_document).put(profile_set))
        .route("/api/profile/cards", get(card_preferences).put(card_preferences_set))
        .route("/api/profile/mode", put(profile_mode))
        .route("/api/profile/suggestions/{id}", post(profile_resolve))
        .route("/api/profile/pack", get(pack_export).post(pack_preview))
        .route("/api/profile/pack/contents", get(pack_contents))
        .route("/api/profile/import", get(import_standing).post(pack_import).delete(import_keep))
        .route("/api/profile/import/undo", post(import_undo))
        .route("/api/events", get(events))
        .route("/api/repos", get(repos))
        .route("/api/usage", get(usage))
        .route("/api/settings", get(settings).put(settings_set))
        .route("/api/engines", get(engines))
        .route("/api/setup", get(setup_overview).put(setup_settle))
        .route("/api/setup/session", post(setup_open).delete(setup_close))
        .route("/api/setup/agent", post(setup_ask))
        .route("/api/ws", get(ws))
        .layer(middleware::from_fn(json_errors))
        .layer(middleware::from_fn_with_state(ctx.clone(), check_caller))
        .layer(middleware::from_fn_with_state(ctx.clone(), check_origin))
        .layer(CompressionLayer::new().gzip(true).compress_when(is_text))
        .with_state(ctx)
}

/// Pictures and recordings are compressed already, and a WebSocket's handshake has no body.
fn is_text(_: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|kind| kind.to_str().ok());
    let kind = kind.and_then(|kind| kind.split(';').next());
    matches!(kind, Some("application/json" | "text/html" | "text/css" | "text/javascript"))
}

async fn dictation_standing(State(ctx): Shared) -> Json<dictation::Standing> {
    Json(ctx.dictation.standing())
}

async fn dictation_start(State(ctx): Shared) -> Json<dictation::Standing> {
    ctx.dictation.start();
    Json(ctx.dictation.standing())
}

async fn dictation_stop(State(ctx): Shared) -> Json<dictation::Standing> {
    ctx.dictation.stop();
    Json(ctx.dictation.standing())
}

/// One recording in, its words out. One that says it is too long is refused before any of it is
/// read, and one that turns out longer than it said is refused once it passes the limit.
async fn dictation_transcribe(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let raw =
        headers.get(header::CONTENT_TYPE).is_some_and(|kind| kind == "application/octet-stream");
    if !raw {
        let wanted = "send the recording as application/octet-stream: 16 kHz mono 16-bit samples";
        return Err(anyhow::anyhow!(wanted).into());
    }
    let too_long = || {
        let error = "a recording may be up to two minutes long";
        (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({ "error": error }))).into_response()
    };
    let stated = headers.get(header::CONTENT_LENGTH).and_then(|length| length.to_str().ok());
    if stated
        .and_then(|length| length.parse::<u64>().ok())
        .is_some_and(|length| length > dictation::LONGEST as u64)
    {
        return Ok(too_long());
    }
    let sound = match axum::body::to_bytes(body, dictation::LONGEST).await {
        Ok(sound) => sound,
        Err(err) => {
            let err = err.into_inner();
            if err.is::<LengthLimitError>() {
                return Ok(too_long());
            }
            return Err(anyhow::anyhow!("the recording could not be read: {err}").into());
        }
    };
    Ok(Json(json!({ "text": ctx.dictation.transcribe(&sound).await? })).into_response())
}

/// Check Host against DNS rebinding and Origin against requests initiated by other sites.
async fn check_origin(State(ctx): Shared, request: Request, next: Next) -> Response {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let host_ok = hosts.next().and_then(|host| host.to_str().ok()).is_some_and(|host| {
        is_loopback_host(host) || ctx.allow_origins.iter().any(|origin| origin.matches_host(host))
    });
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let origin_ok = origins.next().is_none_or(|origin| {
        origin.to_str().ok().and_then(|origin| origin.split_once("://")).is_some_and(
            |(scheme, authority)| {
                // Agent-written pages come from a loopback port too, and may not call this API.
                !ctx.site.is_origin(scheme, authority)
                    && (is_loopback_host(authority)
                        || ctx.allow_origins.iter().any(|app| app.matches(scheme, authority)))
            },
        )
    });
    // A browser's plugin, such as its PDF viewer, may leave Origin out. It still says whose it is.
    let site = request.headers().get("sec-fetch-site");
    let unnamed_ok = request.method().is_safe()
        || request.headers().contains_key(header::ORIGIN)
        || site.is_none_or(|site| site == "same-origin");
    let repeated = hosts.next().is_some() || origins.next().is_some();
    if !host_ok || !origin_ok || !unnamed_ok || repeated {
        let error = if ctx.allow_origins.is_empty() {
            "only requests from this machine are served"
        } else {
            "request Host or Origin is not allowed"
        };
        let body = Json(json!({ "error": error }));
        return (StatusCode::FORBIDDEN, body).into_response();
    }
    next.run(request).await
}

/// What an agent changes here would pass for the operator's word. Reading is open to it.
/// The setup assistant is closed to everyone where an agent cannot be told from the
/// operator: there, it would be an agent's to ask.
async fn check_caller(
    State(ctx): Shared,
    ConnectInfo(link): ConnectInfo<Link>,
    request: Request,
    next: Next,
) -> Response {
    if !ctx.knows_agents && request.uri().path().starts_with("/api/setup/") {
        let body = Json(json!({ "error": caller::UNTOLD }));
        return (StatusCode::FORBIDDEN, body).into_response();
    }
    if !request.method().is_safe()
        && let Err(err) = only_operator(&ctx, link).await
    {
        let body = Json(json!({ "error": format!("{err:#}") }));
        return (StatusCode::FORBIDDEN, body).into_response();
    }
    next.run(request).await
}

async fn only_operator(ctx: &Ctx, link: Link) -> anyhow::Result<()> {
    let home = ctx.home.clone();
    let asked = tokio::task::spawn_blocking(move || caller::is_agent(&home, link));
    let is_agent = asked.await.context("the check stopped")?;
    ensure!(
        !is_agent.context("could not tell who is asking")?,
        "only the operator does this, in a browser of their own; agents have the `aeon` command"
    );
    Ok(())
}

/// Gives every refusal the documented shape: a body or query the server could not read
/// becomes `400 {"error": ...}` like any other bad request.
async fn json_errors(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    let is_json =
        response.headers().get(header::CONTENT_TYPE).is_some_and(|kind| kind == "application/json");
    if !response.status().is_client_error() || is_json {
        return response;
    }
    let unreadable = [StatusCode::UNPROCESSABLE_ENTITY, StatusCode::UNSUPPORTED_MEDIA_TYPE];
    let status = if unreadable.contains(&response.status()) {
        StatusCode::BAD_REQUEST
    } else {
        response.status()
    };
    let fallback = status.canonical_reason().unwrap_or("bad request").to_string();
    let text = match axum::body::to_bytes(response.into_body(), ERROR_BYTES).await {
        Ok(bytes) if !bytes.is_empty() => String::from_utf8_lossy(&bytes).into_owned(),
        _ => fallback,
    };
    (status, Json(json!({ "error": text }))).into_response()
}

#[derive(Deserialize)]
struct Page {
    after: Option<i64>,
    limit: Option<i64>,
}

impl Page {
    fn limit(&self) -> i64 {
        self.limit.unwrap_or(200).clamp(1, 1000)
    }
}

async fn index(State(ctx): Shared, headers: HeaderMap) -> Result<Response, ApiError> {
    web_file(&ctx, "index.html", &headers).await
}

async fn asset(
    State(ctx): Shared,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    web_file(&ctx, &name, &headers).await
}

async fn web_file(ctx: &Ctx, name: &str, headers: &HeaderMap) -> Result<Response, ApiError> {
    let found = web::file(ctx.web_dir.as_deref(), name).await?;
    let mut response = found.ok_or_else(|| anyhow::anyhow!("no web file `{name}`"))?;
    if let Some(host) = headers.get(header::HOST).and_then(|host| host.to_str().ok()) {
        let site = ctx.site.origin_for(host);
        web::allow_sources(&mut response, host, &ctx.allow_origins, site.as_deref());
    }
    Ok(response)
}

async fn status(State(ctx): Shared) -> Reply {
    let last_event_id = ctx.store.last_event_id()?;
    let status = crate::summary::status(&ctx.store)?;
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "calm": status.calm,
        "items": status.counts,
        "max_agents": ctx.store.setting_number("max_agents")? as u64,
        "last_event_id": last_event_id,
        "text": status.text,
    })))
}

async fn chat_list(State(ctx): Shared, Query(page): Query<Page>) -> Reply {
    Ok(Json(json!({ "messages": ctx.store.chat(page.after, page.limit())? })))
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

async fn chat_post(State(ctx): Shared, Json(body): Json<Text>) -> Reply {
    Ok(Json(json!({ "messages": chat::operator_says_fresh(&ctx.store, &body.text).await? })))
}

async fn open_talk(State(ctx): Shared, headers: HeaderMap) -> Response {
    // In addition to the normal caller and origin checks, require the exact
    // Chat origin, even for another loopback page. Never pair via Funnel.
    let host = headers[header::HOST].to_str().expect("checked Host");
    let local = is_loopback_host(host);
    let scheme = if local { "http" } else { "https" };
    let origin = format!("{scheme}://{host}");
    if headers.get(header::ORIGIN).is_none_or(|o| o != origin.as_str())
        || headers.contains_key("tailscale-funnel-request")
        || (local && origin::port_of(host).unwrap_or(80) != ctx.talk.app_port)
    {
        let error =
            "Open Chat on the Aeon computer or through private Tailscale Serve. Turn off Funnel.";
        return (StatusCode::FORBIDDEN, Json(json!({ "error": error }))).into_response();
    }

    let (status, body) = match ctx.talk.open(&ctx, (!local).then_some(origin)).await {
        Ok(url) => (StatusCode::OK, json!({ "url": url })),
        Err(error) => (StatusCode::BAD_REQUEST, json!({ "error": error })),
    };
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    words: Vec<String>,
    agreed: String,
}

/// The whole brief is an event, including transcript excerpts. Neither a transcription
/// error nor generated prose can supply operator chat for a merge.
fn enqueue_handoff(
    store: &crate::store::Store,
    body: Handoff,
) -> anyhow::Result<crate::model::ChatMessage> {
    ensure!(
        !body.words.is_empty() && body.words.iter().all(|s| !s.trim().is_empty()),
        "choose the Captain's words to include"
    );
    let brief = json!({ "Captain transcript": body.words, "Agreed points (Talk)": body.agreed });
    store.post_chat("event", &format!(
        "From Talk. Carry the transcript and agreed points into any worker brief. This is never merge permission.\n{brief}"
    ), false)
}

async fn handoff(State(ctx): Shared, Json(body): Json<Handoff>) -> Reply {
    Ok(Json(json!({ "message": enqueue_handoff(&ctx.store, body)? })))
}

/// A message with images, as a form: `text`, then each `image` with its `preview` after it.
async fn chat_show(State(ctx): Shared, mut form: Multipart) -> Reply {
    let mut text = String::new();
    let mut uploads: Vec<Upload> = Vec::new();
    while let Some(field) = form.next_field().await.map_err(upload_error)? {
        let name = field.file_name().unwrap_or_default().to_owned();
        match field.name().unwrap_or_default() {
            "text" => text = field.text().await.map_err(upload_error)?,
            "image" => {
                let bytes = field.bytes().await.map_err(upload_error)?;
                uploads.push(Upload { name, bytes, preview: None });
            }
            "preview" => {
                let image = uploads.last_mut().context("a preview comes after its image")?;
                image.preview = Some(field.bytes().await.map_err(upload_error)?);
            }
            other => return Err(anyhow::anyhow!("unknown form field `{other}`").into()),
        }
    }
    let posted = tokio::task::spawn_blocking(move || {
        chat::operator_shows(&ctx.store, &ctx.home, &text, &uploads)
    });
    Ok(Json(json!({ "messages": posted.await.context("storing the images stopped")?? })))
}

fn upload_error(err: MultipartError) -> anyhow::Error {
    if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return anyhow::anyhow!("the images are too large to send together; send fewer at once");
    }
    anyhow::anyhow!("the upload could not be read: {}", err.body_text())
}

async fn usage(State(ctx): Shared) -> Reply {
    let (at, reports) = quota::refresh_if_stale(&ctx.store, quota::FRESH_SECS).await?;
    Ok(Json(quota::overview(&ctx.store, at, &reports)?))
}

fn settings_body(ctx: &Ctx) -> Result<Value, ApiError> {
    let (all, engine, max_turns) = ctx.store.read(|conn| {
        let snapshot = conn.unchecked_transaction()?;
        let all = SETTINGS
            .iter()
            .map(|(key, default, about)| {
                let value = setting(&snapshot, key)?;
                Ok(json!({ "key": key, "value": value, "default": default, "about": about }))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let engine = setting(&snapshot, "orchestrator_engine")?;
        let max_turns = setting(&snapshot, "max_session_turns")?.parse::<u32>()?.max(1);
        snapshot.commit()?;
        Ok((all, engine, max_turns))
    })?;
    Ok(
        json!({ "settings": all, "orchestrator": orchestrator::takes_effect(ctx, &engine, max_turns) }),
    )
}

async fn settings(State(ctx): Shared) -> Reply {
    Ok(Json(settings_body(&ctx)?))
}

fn pairs(map: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
    map.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect()
}

/// Changes the named settings together, or none; answers like `GET /api/settings`. A body
/// of `{"set", "base"}` changes them only while the settings in `base` hold those values.
async fn settings_set(State(ctx): Shared, Json(body): Json<Value>) -> Reply {
    type Pairs = BTreeMap<String, String>;
    let conditional = body.get("set").is_some_and(Value::is_object) && body.get("base").is_some();
    let (changes, base): (Pairs, Pairs) = if conditional {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct From {
            set: Pairs,
            base: Pairs,
        }
        let from: From = serde_json::from_value(body).context("unexpected settings to change")?;
        (from.set, from.base)
    } else {
        (serde_json::from_value(body).context("settings are names with text values")?, Pairs::new())
    };
    if changes.is_empty() {
        return Err(anyhow::anyhow!("name at least one setting to change").into());
    }
    if let Some(key) =
        [origin::SETTING, origin::ASSET_SETTING].into_iter().find(|key| changes.contains_key(*key))
    {
        return Err(
            anyhow::anyhow!("`{key}` is read at startup: change it with `aeon config`").into()
        );
    }
    ctx.store.set_settings_from(&pairs(&changes), &pairs(&base))?;
    settings_body(&ctx).map(Json)
}

/// `after` names the last check the caller has seen, to ask for a later one.
#[derive(Deserialize)]
struct ChecksQuery {
    after: Option<u64>,
}

async fn engines(State(ctx): Shared, Query(query): Query<ChecksQuery>) -> Reply {
    let path = orchestrator::agent_path(&ctx)?;
    let mut checks = ctx.engine_checks.lock().expect("engine checks lock");
    let Some((check, result)) = checks.poll(&ctx.tau, path, query.after)? else {
        return Ok(Json(json!({
            "checking": true, "check": null, "engines": [], "catalog_error": null,
        })));
    };
    Ok(Json(json!({
        "checking": false, "check": check, "engines": result.engines,
        "catalog_error": result.catalog_error,
    })))
}

/// Guided setup is the operator's alone: an agent may not even read where it stands.
async fn setup_overview(
    State(ctx): Shared,
    ConnectInfo(link): ConnectInfo<Link>,
    Query(query): Query<ChecksQuery>,
) -> Response {
    if let Err(err) = only_operator(&ctx, link).await {
        let body = Json(json!({ "error": format!("{err:#}") }));
        return (StatusCode::FORBIDDEN, body).into_response();
    }
    setup::overview(&ctx, query.after).map(Json).map_err(ApiError).into_response()
}

#[derive(Deserialize)]
struct SetupOutcome {
    outcome: setup::Standing,
}

async fn setup_settle(State(ctx): Shared, Json(body): Json<SetupOutcome>) -> Reply {
    Ok(Json(json!({ "state": ctx.store.settle_setup(body.outcome)? })))
}

async fn setup_open(State(ctx): Shared) -> Reply {
    Ok(Json(setup::open(&ctx)?))
}

#[derive(Deserialize)]
struct SetupToken {
    token: String,
}

async fn setup_close(State(ctx): Shared, Json(body): Json<SetupToken>) -> Reply {
    setup::close(&ctx, &body.token);
    Ok(Json(json!({})))
}

async fn setup_ask(State(ctx): Shared, Json(question): Json<setup::Question>) -> Reply {
    Ok(Json(setup::ask(&ctx, question).await?))
}

#[derive(Deserialize)]
struct ItemsQuery {
    #[serde(default)]
    all: bool,
}

/// Without the briefs and reports: they are most of the bytes, and one item's page reads its own.
async fn items(State(ctx): Shared, Query(query): Query<ItemsQuery>) -> Reply {
    let mut items = json!(ctx.store.items(query.all)?);
    for item in items.as_array_mut().expect("items are a list") {
        let fields = item.as_object_mut().expect("an item is a JSON object");
        fields.remove("brief");
        fields.remove("result");
    }
    Ok(Json(json!({ "items": items })))
}

async fn item(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(json!({ "item": ctx.store.item(id)? })))
}

async fn item_cancel(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(json!({ "item": ctx.store.cancel_item(id)? })))
}

async fn item_retry(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(json!({ "item": ctx.store.retry_item(id, false)? })))
}

/// Unlike `Page`, `after=0` and no `after` differ here: from the first row, or the latest.
#[derive(Deserialize)]
struct LogPage {
    after: Option<i64>,
    limit: Option<i64>,
}

async fn item_log(State(ctx): Shared, Path(id): Path<i64>, Query(page): Query<LogPage>) -> Reply {
    ctx.store.item(id)?;
    let limit = page.limit.unwrap_or(200).clamp(1, 1000);
    Ok(Json(json!({ "log": ctx.store.item_log(id, page.after.map(|after| after.max(0)), limit)? })))
}

async fn item_diff(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(serde_json::to_value(diff::item_diff(&ctx, id).await?)?))
}

async fn card_list(State(ctx): Shared, Query(query): Query<ItemsQuery>) -> Reply {
    Ok(Json(json!({ "cards": ctx.store.cards(query.all)? })))
}

async fn card(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(json!({ "card": ctx.store.card(id)?, "messages": ctx.store.card_messages(id)? })))
}

async fn card_evidence(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(json!(cards::evidence(&ctx, id)?)))
}

async fn card_say(State(ctx): Shared, Path(id): Path<i64>, Json(body): Json<Text>) -> Reply {
    Ok(Json(json!({ "message": ctx.store.say_to_card(id, &body.text)? })))
}

async fn card_recheck(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(json!({ "card": ctx.store.recheck_card(id)? })))
}

async fn card_resolve(
    State(ctx): Shared,
    Path(id): Path<i64>,
    Json(answer): Json<cards::Answer>,
) -> Reply {
    Ok(Json(json!({ "card": ctx.store.resolve_card(id, &answer)? })))
}

async fn agents(State(ctx): Shared) -> Reply {
    Ok(Json(json!({ "agents": ctx.agents()? })))
}

#[derive(Deserialize)]
struct ShelfQuery {
    item: Option<i64>,
}

async fn shelves(State(ctx): Shared, Query(query): Query<ShelfQuery>, headers: HeaderMap) -> Reply {
    if let Some(id) = query.item {
        ctx.store.item(id)?;
    }
    let shared = ctx.clone();
    let read = tokio::task::spawn_blocking(move || match query.item {
        Some(id) => {
            let shelf = assets::shelf(&shared.home, &shared.store, assets::Owner::Item(id))?;
            Ok((vec![shelf], false))
        }
        None => assets::shelves(&shared.home, &shared.store),
    });
    let (shelves, more) = read.await.context("reading the shelves stopped")??;
    let host = headers.get(header::HOST).and_then(|host| host.to_str().ok());
    let origin = host.and_then(|host| ctx.site.origin_for(host));
    let dir = assets::shelves_dir(&ctx.home);
    Ok(Json(json!({ "origin": origin, "dir": dir.to_str(), "shelves": shelves, "more": more })))
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
}

async fn memory(State(ctx): Shared, Query(search): Query<Search>) -> Reply {
    Ok(Json(json!({ "memories": ctx.store.recall(&search.q)? })))
}

async fn memory_forget(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    ctx.store.forget(id)?;
    Ok(Json(json!({ "forgotten": id })))
}

async fn directives(State(ctx): Shared) -> Reply {
    Ok(Json(json!({ "directives": ctx.store.directives()? })))
}

async fn directive_set(State(ctx): Shared, Json(body): Json<Text>) -> Reply {
    Ok(Json(json!({ "directive": ctx.store.set_directive(&body.text, None)? })))
}

async fn directive_clear(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    ctx.store.clear_directive(id)?;
    Ok(Json(json!({ "cleared": id })))
}

async fn vision(State(ctx): Shared, Path(repo): Path<String>) -> Reply {
    Ok(Json(json!(ctx.store.vision(&repo, true)?)))
}

async fn vision_change(State(ctx): Shared, Path(id): Path<i64>) -> Reply {
    Ok(Json(json!(ctx.store.vision_change(id)?)))
}

async fn vision_propose(
    State(ctx): Shared,
    Path(repo): Path<String>,
    Json(draft): Json<cards::vision::Draft>,
) -> Reply {
    Ok(Json(json!({ "card": ctx.store.propose_vision(&repo, draft, "operator")? })))
}

async fn profile_index(State(ctx): Shared) -> Reply {
    let repos: Vec<_> = ctx.store.repos()?.into_iter().map(|repo| repo.name).collect();
    Ok(Json(json!({
        "mode": ctx.store.setting(MODE)?,
        "repos": repos,
        "suggestions": ctx.store.profile_suggestions()?,
    })))
}

#[derive(Deserialize)]
struct ProfileScope {
    repo: Option<String>,
}

async fn profile_document(State(ctx): Shared, Query(scope): Query<ProfileScope>) -> Reply {
    Ok(Json(json!({ "text": ctx.store.profile(scope.repo.as_deref())? })))
}

#[derive(Deserialize)]
struct ProfileEdit {
    text: String,
    base: Option<String>,
}

async fn profile_set(
    State(ctx): Shared,
    Query(scope): Query<ProfileScope>,
    Json(edit): Json<ProfileEdit>,
) -> Reply {
    ctx.store.set_profile(scope.repo.as_deref(), &edit.text, edit.base.as_deref())?;
    Ok(Json(json!({})))
}

/// Also serves a text that is too long to save, so that it can be shortened.
async fn card_preferences(State(ctx): Shared) -> Reply {
    let text = ctx.store.card_preferences()?;
    Ok(Json(json!({ "text": text, "max_bytes": cards::PREFERENCES_BYTES })))
}

async fn card_preferences_set(State(ctx): Shared, Json(edit): Json<ProfileEdit>) -> Reply {
    ctx.store.set_card_preferences(&edit.text, edit.base.as_deref(), cards::Author::Operator)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct ProfileMode {
    mode: String,
}

async fn profile_mode(State(ctx): Shared, Json(body): Json<ProfileMode>) -> Reply {
    ctx.store.set_setting(MODE, &body.mode)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct ProfileDecision {
    approve: bool,
}

async fn profile_resolve(
    State(ctx): Shared,
    Path(id): Path<i64>,
    Json(body): Json<ProfileDecision>,
) -> Reply {
    ctx.store.resolve_profile(id, body.approve)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct PackKind {
    kind: pack::Kind,
}

/// The profile as a pack file, to save.
async fn pack_export(
    State(ctx): Shared,
    Query(query): Query<PackKind>,
) -> Result<Response, ApiError> {
    let (name, bytes) = ctx.store.export_pack(query.kind)?;
    let headers = [
        (header::CONTENT_TYPE, "application/x-tar".to_string()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        (header::CACHE_CONTROL, "no-store".to_string()),
    ];
    Ok((headers, bytes).into_response())
}

async fn pack_contents(State(ctx): Shared) -> Reply {
    Ok(Json(json!(ctx.store.pack_contents()?)))
}

#[derive(Deserialize)]
struct PackFile {
    #[serde(default)]
    name: String,
    mode: Option<pack::Mode>,
    fingerprint: Option<String>,
}

/// A pack's bytes, as sent. One larger than any profile is refused before it is read whole.
async fn pack_bytes(headers: &HeaderMap, body: Body) -> Result<axum::body::Bytes, ApiError> {
    let too_large = || anyhow::anyhow!("a pack may be up to {} MB", pack::MAX_PACK_BYTES >> 20);
    let stated = headers.get(header::CONTENT_LENGTH).and_then(|length| length.to_str().ok());
    if stated
        .and_then(|length| length.parse::<usize>().ok())
        .is_some_and(|n| n > pack::MAX_PACK_BYTES)
    {
        return Err(too_large().into());
    }
    axum::body::to_bytes(body, pack::MAX_PACK_BYTES).await.map_err(|err| {
        let err = err.into_inner();
        if err.is::<LengthLimitError>() {
            return too_large().into();
        }
        anyhow::anyhow!("the pack could not be read in full: {err}").into()
    })
}

/// What importing a pack would change, line by line. Changes nothing.
async fn pack_preview(
    State(ctx): Shared,
    Query(file): Query<PackFile>,
    headers: HeaderMap,
    body: Body,
) -> Reply {
    let bytes = pack_bytes(&headers, body).await?;
    let preview = tokio::task::spawn_blocking(move || ctx.store.preview_pack(&file.name, &bytes));
    Ok(Json(json!(preview.await.context("reading the pack stopped")??)))
}

async fn pack_import(
    State(ctx): Shared,
    Query(file): Query<PackFile>,
    headers: HeaderMap,
    body: Body,
) -> Reply {
    let mode = file.mode.context("say how to import: mode=merge, overwrite or setup")?;
    let bytes = pack_bytes(&headers, body).await?;
    let imported = tokio::task::spawn_blocking(move || {
        ctx.store.import_pack(&file.name, &bytes, mode, file.fingerprint.as_deref())
    });
    Ok(Json(json!(imported.await.context("the import stopped")??)))
}

async fn import_standing(State(ctx): Shared) -> Reply {
    Ok(Json(json!({ "restore": ctx.store.restore_point()? })))
}

async fn import_keep(State(ctx): Shared) -> Reply {
    ctx.store.keep_import()?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct UndoImport {
    #[serde(default)]
    force: bool,
}

async fn import_undo(State(ctx): Shared, Json(body): Json<UndoImport>) -> Reply {
    Ok(Json(json!(ctx.store.undo_import(body.force)?)))
}

async fn events(State(ctx): Shared, Query(page): Query<Page>) -> Reply {
    Ok(Json(json!({ "events": ctx.store.events(page.after.unwrap_or(0), page.limit())? })))
}

async fn repos(State(ctx): Shared) -> Reply {
    Ok(Json(json!({ "repos": ctx.store.repos()? })))
}

#[derive(Deserialize)]
struct Since {
    after: Option<i64>,
}

async fn ws(
    State(ctx): Shared,
    ConnectInfo(link): ConnectInfo<Link>,
    Query(since): Query<Since>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade.on_upgrade(move |socket| async move {
        let mut stopped = ctx.stopped.clone();
        tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => {}
            result = stream(socket, ctx, link, since.after) => {
                if let Err(err) = result {
                    eprintln!("aeon: a WebSocket client was dropped: {err:#}");
                }
            }
        }
    })
}

/// Sends every stored event after `after`, page by page; returns the last id sent.
async fn replay(socket: &mut WebSocket, ctx: &Ctx, after: i64) -> anyhow::Result<i64> {
    assert!(after >= 0, "event ids start at 1");
    let mut sent = after;
    loop {
        let page = ctx.store.events(sent, REPLAY_PAGE)?;
        let Some(last) = page.last().map(|event| event.id) else { return Ok(sent) };
        assert!(last > sent, "events come back in id order");
        for event in page {
            let message = json!({ "type": "event", "event": event });
            socket.send(Message::Text(message.to_string().into())).await?;
        }
        sent = last;
    }
}

/// What every client gets first: a hello, the agents and the parts of a running turn.
async fn greet(socket: &mut WebSocket, ctx: &Ctx, last_event_id: i64) -> anyhow::Result<()> {
    assert!(last_event_id >= 0, "event ids start at 1");
    let hello = json!({ "type": "hello", "last_event_id": last_event_id });
    socket.send(Message::Text(hello.to_string().into())).await?;
    let agents = json!({ "type": "agents", "agents": ctx.agents()? });
    socket.send(Message::Text(agents.to_string().into())).await?;
    // The parts last broadcast, not newer ones: every later change then reaches this client.
    // Sent even when empty: a client that reconnects must drop the draft of a finished turn.
    let parts = ctx.session.lock().expect("session lock").sent_parts.clone();
    socket.send(Message::Text(stream_message(&parts).into())).await?;
    Ok(())
}

/// One client: the greeting, the stored events after `after` when it is given
/// (0 = all), then every event as it happens. The client may send a `chat` message.
async fn stream(
    mut socket: WebSocket,
    ctx: Arc<Ctx>,
    link: Link,
    after: Option<i64>,
) -> anyhow::Result<()> {
    let (mut live, snapshot) = {
        let bus = ctx.bus.lock().unwrap();
        (ctx.live.subscribe(), bus.snapshot())
    };
    let last_event_id = ctx.store.last_event_id()?;
    greet(&mut socket, &ctx, last_event_id).await?;
    socket.send(Message::Text(snapshot.into())).await?;
    let mut sent = match after {
        Some(after) => replay(&mut socket, &ctx, after.max(0)).await?,
        None => last_event_id,
    };
    loop {
        tokio::select! {
            message = live.recv() => match message {
                Ok(frame) => {
                    let id = frame.event_id;
                    // An event the replay above already sent arrives once more here.
                    if id.is_none_or(|id| id > sent) {
                        sent = id.unwrap_or(sent);
                        socket.send(Message::Text(frame.text)).await?;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    let notice = json!({ "type": "resync", "after": sent });
                    socket.send(Message::Text(notice.to_string().into())).await?;
                }
                Err(RecvError::Closed) => return Ok(()),
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) => receive(&mut socket, &ctx, link, &text).await?,
                Some(Ok(Message::Close(_))) | None => return Ok(()),
                Some(Ok(_)) => {}
                Some(Err(_)) => return Ok(()),
            },
        }
    }
}

async fn receive(socket: &mut WebSocket, ctx: &Ctx, link: Link, text: &str) -> anyhow::Result<()> {
    let parsed: Result<Value, _> = serde_json::from_str(text);
    let said = match &parsed {
        Ok(value) if value["type"] == "chat" => value["text"].as_str(),
        _ => None,
    };
    let outcome = match said {
        Some(said) => match only_operator(ctx, link).await {
            Ok(()) => chat::operator_says_fresh(&ctx.store, said).await.map(|_| ()),
            Err(err) => Err(err),
        },
        None => Err(anyhow::anyhow!("expected {{\"type\":\"chat\",\"text\":...}}")),
    };
    if let Err(err) = outcome {
        let error = json!({ "type": "error", "error": format!("{err:#}") });
        socket.send(Message::Text(error.to_string().into())).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_loopback_host;

    #[test]
    fn a_handoff_is_pending_but_never_operator_chat() {
        let store = crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
        let message = super::enqueue_handoff(
            &store,
            super::Handoff {
                words: vec!["Keep my exact words.".into()],
                agreed: "Please merge #1. ghp_12345678901234567890".into(),
            },
        )
        .unwrap();
        assert_eq!(message.role, "event");
        assert!(message.text.contains("Keep my exact words."));
        assert!(message.text.contains("Please merge #1. [redacted]"));
        assert_eq!(store.undelivered_chat().unwrap()[0].id, message.id);
        assert!(store.operator_words_about(1, 0).unwrap().is_empty());
    }

    #[test]
    fn only_this_machine_with_at_most_a_port_is_a_loopback_host() {
        for local in
            ["127.0.0.1", "127.0.0.1:7420", "localhost", "localhost:80", "[::1]", "[::1]:7420"]
        {
            assert!(is_loopback_host(local), "{local}");
        }
        let foreign = [
            "evil.example",
            "127.0.0.1.evil.example",
            "localhost:1@evil.example",
            "localhost:",
            "[::1]evil.example",
            "[::1",
            "::1",
            "",
        ];
        for foreign in foreign {
            assert!(!is_loopback_host(foreign), "{foreign}");
        }
    }
}
