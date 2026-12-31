//! Talk runs independently. Its only Aeon dependency is a running frontend API.
mod access;
mod aeon;
mod agent;
mod approval;
#[path = "../../src/caller.rs"]
mod caller;
mod dialogue;
mod inbox;
mod memory;
mod merge;
mod reads;
mod settings;
mod show;
mod speech;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use settings::{Catalog, Settings};
use tokio::sync::watch;

type Segments = HashMap<(i64, String), Segment>;
struct Segment {
    start: Instant,
    stopped: bool,
    upload: Option<(u64, ToolReceipt)>,
}

impl Segment {
    fn new() -> Self {
        Self { start: Instant::now(), stopped: false, upload: None }
    }
}
type ToolReceipt = watch::Receiver<Option<Result<Value, String>>>;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Talk's private directory (defaults to ~/.local/share/aeon-talk)
    #[arg(long)]
    home: Option<PathBuf>,
    #[arg(long, default_value_t = 7422)]
    port: u16,
    /// Port of the existing local Aeon app
    #[arg(long, default_value_t = 7420)]
    aeon_port: u16,
    /// Also allow a dedicated private Tailscale Serve HTTPS route
    #[arg(long)]
    tailscale: bool,
}

struct App {
    home: PathBuf,
    aeon_home: PathBuf,
    aeon_port: u16,
    origins: Vec<String>,
    pairing: String,
    aeon_local: String,
    aeon_remote: Option<String>,
    aeon: aeon::Aeon,
    memory: memory::Memory,
    settings: Mutex<Settings>,
    catalog: Mutex<Option<Catalog>>,
    gate: Mutex<approval::Gate>,
    segments: Mutex<Segments>,
    tool_receipts: Mutex<HashMap<(i64, String), (Instant, ToolReceipt)>>,
    voice: speech::Speech,
    hearing: speech::Speech,
    agent: agent::Agent,
}

impl App {
    fn validate(&self, settings: &Settings) -> Result<()> {
        self.catalog
            .lock()
            .unwrap()
            .as_ref()
            .context("Refresh the model list in Settings first.")?
            .validate(settings)
    }
}

type Shared = State<Arc<App>>;
struct Problem(anyhow::Error);

impl From<anyhow::Error> for Problem {
    fn from(error: anyhow::Error) -> Self {
        Self(error)
    }
}
impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(json!({"error":format!("{:#}",self.0)}))).into_response()
    }
}
type Reply = Result<Json<Value>, Problem>;

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let args = Args::parse();
    let home = match args.home {
        Some(home) => home,
        None => PathBuf::from(std::env::var_os("HOME").context("Set HOME or pass --home")?)
            .join(".local/share/aeon-talk"),
    };
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&home)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await?;
    let port = listener.local_addr()?.port();
    let mut origins = vec![format!("http://127.0.0.1:{port}")];
    let aeon_remote = if args.tailscale {
        let (origin, aeon) = access::discover(port, args.aeon_port).await?;
        origins.push(origin);
        aeon
    } else {
        None
    };
    let aeon_home = std::env::var_os("AEON_TALK_AEON_HOME")
        .or_else(|| std::env::var_os("AEON_HOME"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share/aeon"))
        })
        .context("Set AEON_HOME or HOME")?;
    let app = Arc::new(App {
        aeon_home: aeon_home.canonicalize().unwrap_or(aeon_home),
        aeon_port: args.aeon_port,
        aeon: aeon::Aeon::new(args.aeon_port)?,
        aeon_local: format!("http://127.0.0.1:{}", args.aeon_port),
        pairing: access::nonce()?,
        origins,
        aeon_remote,
        memory: memory::Memory::open(&home)?,
        settings: Mutex::new(Settings::load(&home)?),
        catalog: Mutex::default(),
        gate: Mutex::default(),
        segments: Mutex::default(),
        tool_receipts: Mutex::default(),
        agent: agent::Agent::new(&home),
        voice: speech::Speech::new(&home, speech::Mode::Speak),
        hearing: speech::Speech::new(&home, speech::Mode::Hear),
        home,
    });
    for origin in &app.origins {
        eprintln!("Private Talk link (keep it to yourself)  {origin}/#{}", app.pairing);
    }
    axum::serve(listener, router(app).into_make_service_with_connect_info::<caller::Link>())
        .await?;
    Ok(())
}

fn router(app: Arc<App>) -> Router {
    macro_rules! asset {
        ($file:literal,$mime:literal) => {
            get(|| async {
                ([(header::CONTENT_TYPE, $mime)], include_str!(concat!("../web/", $file)))
            })
        };
    }
    Router::new()
        .route("/", asset!("index.html", "text/html; charset=utf-8"))
        .route("/talk.css", asset!("talk.css", "text/css"))
        .route("/talk.js", asset!("talk.js", "text/javascript"))
        .route("/audio.mjs", asset!("audio.mjs", "text/javascript"))
        .route("/sources.mjs", asset!("sources.mjs", "text/javascript"))
        .route("/wave.mjs", asset!("wave.mjs", "text/javascript"))
        .route("/worklet.js", asset!("worklet.js", "text/javascript"))
        .route("/api/settings", post(settings))
        .route("/api/configure", post(configure))
        .route("/api/dialogues", post(dialogues))
        .route("/api/prepare", post(prepare))
        .route("/api/progress", post(progress))
        .route("/api/hear", post(hear).layer(DefaultBodyLimit::max(120 * 32000)))
        .route("/api/type", post(typed))
        .route("/api/preview", post(preview))
        .route("/api/glance", post(glance))
        .route("/api/session", post(session))
        .route("/api/cancel", post(cancel))
        .route("/api/inbox", post(inbox::list))
        .route("/api/select", post(inbox::select))
        .route("/api/hold", post(hold))
        .route("/api/arm", post(arm))
        .route("/api/confirm", post(confirm).layer(DefaultBodyLimit::max(approval::MAX_AUDIO)))
        .route("/api/commit", post(commit))
        .route("/api/think", post(think))
        .route("/api/tool", post(tool))
        .route("/api/speak", post(speak))
        .route("/api/updates", post(updates))
        .layer(middleware::from_fn_with_state(app.clone(), authorize))
        .with_state(app)
}

// Keep the link fragment out of HTTP logs, referrers, and other local pages.
// Neither browser-supplied paths nor model output can name a proxy destination.
async fn authorize(
    State(app): Shared,
    ConnectInfo(link): ConnectInfo<caller::Link>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    // Serve marks what came from the public internet, also when Funnel is turned on after startup.
    if headers.contains_key("tailscale-funnel-request") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let origin = app.origins.iter().find(|o| o.split_once("://").map(|(_, h)| h) == host);
    let Some(origin) = origin else { return StatusCode::FORBIDDEN.into_response() };
    if !caller::KNOWS_AGENTS {
        return (StatusCode::FORBIDDEN, caller::UNTOLD).into_response();
    }
    // Every origin but the first is a Serve route.
    let serve_ports = app.origins[1..]
        .iter()
        .filter_map(|origin| reqwest::Url::parse(origin).ok()?.port_or_known_default())
        .collect();
    if let Err(error) = caller::only_operator(
        &app.aeon_home,
        link,
        caller::forwarded_source(headers),
        origin != &app.origins[0],
        app.aeon_port,
        serve_ports,
    )
    .await
    {
        return (StatusCode::FORBIDDEN, format!("{error:#}")).into_response();
    }
    if request.uri().path().starts_with("/api/")
        && (headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) != Some(origin)
            || headers.get("x-talk").and_then(|h| h.to_str().ok()) != Some(&app.pairing))
    {
        return (StatusCode::FORBIDDEN, "Tap Talk in the Aeon chat to open it here.")
            .into_response();
    }
    // A typed-only page never claims the mic. Check ownership and invalidate
    // a pending review together so a delayed upload cannot cancel a new call.
    if let Some(lease) = headers.get("x-talk-session") {
        let mut gate = app.gate.lock().unwrap();
        if !gate.owns(lease.to_str().unwrap_or_default()) {
            return (
                StatusCode::CONFLICT,
                "Talk continued on another device. Tap the mic to bring it back here.",
            )
                .into_response();
        }
        if matches!(request.uri().path(), "/api/hear" | "/api/type") {
            gate.clear();
        }
    }
    let mut response = next.run(request).await;
    let out = response.headers_mut();
    out.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; img-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'none'".parse().unwrap());
    out.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    out.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    out.insert(
        "permissions-policy",
        "camera=(), display-capture=(), microphone=(self)".parse().unwrap(),
    );
    response
}

async fn settings(State(app): Shared, headers: axum::http::HeaderMap) -> Reply {
    let catalog = Catalog::fetch(&app.aeon).await?;
    let mut settings = app.settings.lock().unwrap();
    let quick = catalog.suggest(false);
    if settings.model.is_empty() {
        let (model, effort) = catalog.default_choice();
        settings.model = model.into();
        settings.effort = effort.into();
    }
    let aeon = if headers[header::ORIGIN] == app.origins[0] {
        Some(&app.aeon_local)
    } else {
        app.aeon_remote.as_ref()
    };
    let result = json!({"config":*settings,"defaultPrompt":settings::DEFAULT,"catalog":catalog,"quick":quick,"deep":catalog.suggest(true),"aeon":aeon});
    *app.catalog.lock().unwrap() = Some(catalog);
    Ok(Json(result))
}

async fn configure(State(app): Shared, Json(next): Json<Settings>) -> Reply {
    app.validate(&next)?;
    let mut config = app.settings.lock().unwrap();
    next.save(&app.home)?;
    *config = next;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Library {
    New,
    List(String),
    Open(i64),
    Forget(i64),
    Cancel { dialogue: i64, turns: Vec<i64>, segments: Vec<String> },
}

impl App {
    fn cancel(
        &self,
        dialogue: i64,
        mut turns: Vec<i64>,
        segments: Vec<String>,
    ) -> anyhow::Result<()> {
        if segments.is_empty() {
            return self.memory.cancel(dialogue, &turns);
        }
        // A small stop request can overtake its upload. Mark the segment
        // even then. A completed upload already has a turn we can cancel now.
        let mut cache = self.segments.lock().unwrap();
        for segment in segments {
            let entry = cache.entry((dialogue, segment)).or_insert_with(Segment::new);
            entry.stopped = true;
            if let Some((_, receipt)) = &entry.upload
                && let Some(Ok(heard)) = &*receipt.borrow()
                && let Some(turn) = heard["id"].as_i64()
            {
                turns.push(turn);
            }
        }
        self.memory.cancel(dialogue, &turns)
    }
}

async fn dialogues(State(app): Shared, Json(request): Json<Library>) -> Reply {
    Ok(Json(match request {
        Library::New => json!({"id":app.memory.start()?}),
        Library::List(query) => json!({"dialogues":app.memory.list(&query)?}),
        Library::Open(id) => json!({"turns":app.memory.history(id,usize::MAX)?}),
        Library::Forget(id) => {
            app.gate.lock().unwrap().forget(id);
            app.memory.forget(id)?;
            json!({})
        }
        Library::Cancel { dialogue, turns, segments } => {
            app.cancel(dialogue, turns, segments)?;
            json!({})
        }
    }))
}

async fn prepare(State(app): Shared) -> Reply {
    // Explain a blocked subscription before downloading or loading voice models.
    app.warm().await?;
    // A disconnect drops the handle but leaves the serial downloads running.
    tokio::spawn(async move {
        app.hearing.prepare().await?;
        app.voice.prepare().await
    })
    .await
    .context("Voice setup stopped")??;
    Ok(Json(json!({})))
}

async fn progress(State(app): Shared) -> Reply {
    let (done, total) = app.hearing.progress().or_else(|| app.voice.progress()).unwrap_or_default();
    Ok(Json(json!({"done": done, "total": total})))
}

#[derive(Deserialize)]
struct Hear {
    dialogue: i64,
    segment: Option<String>,
}
async fn hear(State(app): Shared, Query(query): Query<Hear>, audio: Bytes) -> Reply {
    save(app, query.dialogue, query.segment, Input::Audio(audio)).await
}

#[derive(Hash)]
enum Input {
    Audio(Bytes),
    Typed(String),
}

impl Input {
    async fn words(self, app: &App) -> Result<String> {
        match self {
            Self::Audio(pcm) => app.hearing.transcribe(&pcm).await,
            Self::Typed(text) => Ok(text),
        }
    }
}

// A stop can arrive before the browser learns the turn ID for either kind of input.
// Replayed saves share one result, without caching the audio.
async fn save(app: Arc<App>, dialogue: i64, segment: Option<String>, input: Input) -> Reply {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let Some(segment) = segment else {
        return Ok(Json(app.heard(dialogue, input.words(&app).await?, false)?));
    };
    let mut hash = DefaultHasher::new();
    input.hash(&mut hash);
    let fingerprint = hash.finish();
    let receipt = {
        let mut cache = app.segments.lock().unwrap();
        cache.retain(|_, entry| {
            entry.start.elapsed().as_secs() < 300
                || entry.upload.as_ref().is_some_and(|(_, result)| result.borrow().is_none())
        });
        let key = (dialogue, segment);
        let entry = cache.entry(key.clone()).or_insert_with(Segment::new);
        let (original, receipt) = entry.upload.get_or_insert_with(|| {
            let (sender, receiver) = watch::channel(None);
            let job = app.clone();
            tokio::spawn(async move {
                let text = input.words(&job).await;
                // Publish the saved ID under the same lock as the stop marker.
                let cache = job.segments.lock().unwrap();
                let result = text.and_then(|text| job.heard(dialogue, text, cache[&key].stopped));
                sender.send_replace(Some(result.map_err(|err| format!("{err:#}"))));
            });
            (fingerprint, receiver)
        });
        if fingerprint != *original {
            return Err(anyhow::anyhow!("Audio changed. Please repeat the last part.").into());
        }
        receipt.clone()
    };
    received(receipt).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Typed {
    dialogue: i64,
    segment: Option<String>,
    text: String,
}
// A typed turn is the Captain's own words, like a heard one. It ends any
// pending review on this device and can never be a confirmation.
async fn typed(State(app): Shared, Json(turn): Json<Typed>) -> Reply {
    let text = turn.text.trim();
    if text.chars().count() > 2000 {
        return Err(anyhow::anyhow!("Keep a typed message under 2,000 characters.").into());
    }
    save(app, turn.dialogue, turn.segment, Input::Typed(text.to_owned())).await
}

#[derive(Deserialize)]
struct Preview {
    item: Option<u64>,
    path: String,
    src: Option<String>,
}

async fn preview(State(app): Shared, Json(image): Json<Preview>) -> Result<Response, Problem> {
    let (mime, bytes) = app.aeon.preview(image.item, &image.path, image.src.as_deref()).await?;
    Ok(([(header::CONTENT_TYPE, mime), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], bytes)
        .into_response())
}

// What is true in Aeon right now, for the resting screen. No model, no history.
async fn glance(State(app): Shared) -> Reply {
    let brief = app.aeon.brief(None).await?;
    Ok(Json(json!({"view":show::view("brief", &brief), "chips":show::chips(&brief),
        "waiting":brief["waiting_on_captain"].as_array().map_or(0, Vec::len)})))
}

async fn think(
    State(app): Shared,
    headers: axum::http::HeaderMap,
    Json(request): Json<dialogue::Think>,
) -> Reply {
    Ok(Json(app.think(request, headers.contains_key("x-talk-session")).await?))
}

#[derive(Deserialize)]
struct Call {
    dialogue: i64,
    action: aeon::Tool,
    #[serde(default)]
    lease: String,
    request_id: Option<String>,
}
async fn tool(State(app): Shared, Json(call): Json<Call>) -> Reply {
    let Call { dialogue, action, request_id, lease } = call;
    let Some(id) =
        request_id.filter(|_| matches!(action, aeon::Tool::Send { .. } | aeon::Tool::Ask { .. }))
    else {
        return Ok(Json(app.tool(dialogue, action, &lease).await?));
    };
    let job = app.clone();
    once(
        &app,
        dialogue,
        format!("tool-{id}"),
        async move { job.tool(dialogue, action, &lease).await },
    )
    .await
}

async fn session(State(app): Shared) -> Reply {
    Ok(Json(app.gate.lock().unwrap().start()?))
}
async fn cancel(State(app): Shared, Json(review): Json<String>) -> Reply {
    app.gate.lock().unwrap().cancel(&review);
    Ok(Json(json!({})))
}
async fn hold(State(app): Shared, Json(key): Json<approval::Key>) -> Reply {
    Ok(Json(app.gate.lock().unwrap().hold(&key)?))
}
async fn arm(State(app): Shared, Json(key): Json<approval::Key>) -> Reply {
    Ok(Json(app.gate.lock().unwrap().arm(&key)?))
}
async fn confirm(State(app): Shared, Query(key): Query<approval::Key>, audio: Bytes) -> Reply {
    Ok(Json(app.confirm(key, &audio).await?))
}
async fn commit(State(app): Shared, Json(key): Json<approval::Key>) -> Reply {
    let job = app.clone();
    once(
        &app,
        key.dialogue,
        format!("decision-{}", key.ticket),
        async move { job.commit(key).await },
    )
    .await
}

async fn once(
    app: &Arc<App>,
    dialogue: i64,
    id: String,
    run: impl Future<Output = Result<Value>> + Send + 'static,
) -> Reply {
    // Chromium can replay a POST on a reused connection after delivery but before
    // response headers. Keep the same outcome for the browser's 15-second deadline.
    let receipt = {
        let mut receipts = app.tool_receipts.lock().unwrap();
        receipts.retain(|_, (started, _)| started.elapsed() < Duration::from_secs(60));
        receipts
            .entry((dialogue, id))
            .or_insert_with(|| {
                let (sender, receiver) = watch::channel(None);
                // The first HTTP connection may disappear while the action is running.
                tokio::spawn(async move {
                    let result = run.await.map_err(|err| format!("{err:#}"));
                    sender.send_replace(Some(result));
                });
                (Instant::now(), receiver)
            })
            .1
            .clone()
    };
    received(receipt).await
}

async fn received(mut receipt: ToolReceipt) -> Reply {
    let result = receipt
        .wait_for(Option::is_some)
        .await
        .context("Talk action interrupted")?
        .as_ref()
        .unwrap()
        .clone();
    Ok(Json(result.map_err(anyhow::Error::msg)?))
}

#[derive(Deserialize)]
struct Speech {
    text: String,
    review: Option<String>,
}
async fn speak(State(app): Shared, Json(speech): Json<Speech>) -> Result<Response, Problem> {
    let wav = app.voice.speak(&speech.text).await?;
    // speech.py emits a standard WAV with a 44-byte PCM header.
    let rate =
        u32::from_le_bytes(wav.get(28..32).context("Invalid voice sample")?.try_into().unwrap());
    let duration =
        Duration::from_secs_f64(wav.len().saturating_sub(44) as f64 / rate.max(1) as f64);
    let mut response = ([(header::CONTENT_TYPE, "audio/wav")], wav).into_response();
    if let Some(id) = &speech.review {
        let mut gate = app.gate.lock().unwrap();
        if let Some(ticket) = gate.read(id, &speech.text, duration)? {
            response.headers_mut().insert("x-confirm", ticket.parse().expect("hex ticket"));
        }
    }
    Ok(response)
}

#[derive(Deserialize)]
struct Cursor {
    after: Option<u64>,
}
async fn updates(State(app): Shared, Json(cursor): Json<Cursor>) -> Reply {
    let Some(after) = cursor.after else {
        let status = app.aeon.get("status").await?;
        return Ok(Json(json!({"after":status["last_event_id"],"updates":[]})));
    };
    let data = app.aeon.get(&format!("events?after={after}")).await?;
    let events = data["events"].as_array().context("Check that Aeon is up to date")?;
    let updates = events
        .iter()
        .filter_map(|e| {
            let d = &e["data"];
            match e["kind"].as_str()? {
                "chat" if d["role"] == "orchestrator" => {
                    Some(json!(["Latest reply", d["text"], d["id"]]))
                }
                "card_message" if d["role"] == "agent" => {
                    Some(json!([format!("Card {} replied", d["card_id"]), d["text"]]))
                }
                "card" if d["state"] == "open" => {
                    Some(json!([format!("Card {} updated", d["id"]), d["question"]]))
                }
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    let last = events.last().and_then(|e| e["id"].as_u64()).unwrap_or(after);
    let changed = events.iter().any(|e| e["kind"] == "card");
    Ok(Json(
        json!({"after":last,"updates":updates,"cardsChanged":changed,"changed":!events.is_empty()}),
    ))
}
