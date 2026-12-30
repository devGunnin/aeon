//! Talk runs independently. Its only Aeon dependency is a running frontend API.
mod access;
mod aeon;
mod agent;
mod dialogue;
mod memory;
mod settings;
mod speech;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use settings::{Catalog, Settings};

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
    origins: Vec<String>,
    pairing: String,
    aeon_local: String,
    aeon_remote: Option<String>,
    aeon: aeon::Aeon,
    memory: memory::Memory,
    settings: Mutex<Settings>,
    catalog: Mutex<Option<Catalog>>,
    pending: Mutex<Option<dialogue::Pending>>,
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
    let app = Arc::new(App {
        aeon: aeon::Aeon::new(args.aeon_port)?,
        aeon_local: format!("http://127.0.0.1:{}", args.aeon_port),
        pairing: access::nonce()?,
        origins,
        aeon_remote,
        memory: memory::Memory::open(&home)?,
        settings: Mutex::new(Settings::load(&home)?),
        catalog: Mutex::default(),
        pending: Mutex::default(),
        agent: agent::Agent::new(&home),
        voice: speech::Speech::new(&home, speech::Mode::Speak),
        hearing: speech::Speech::new(&home, speech::Mode::Hear),
        home,
    });
    for origin in &app.origins {
        eprintln!("Private Talk link (keep it to yourself)  {origin}/#{}", app.pairing);
    }
    axum::serve(listener, router(app)).await?;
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
        .route("/worklet.js", asset!("worklet.js", "text/javascript"))
        .route("/api/settings", post(settings))
        .route("/api/configure", post(configure))
        .route("/api/dialogues", post(dialogues))
        .route("/api/prepare", post(prepare))
        .route("/api/hear", post(hear).layer(DefaultBodyLimit::max(120 * 32000)))
        .route("/api/think", post(think))
        .route("/api/tool", post(tool))
        .route("/api/speak", post(speak))
        .route("/api/updates", post(updates))
        .layer(middleware::from_fn_with_state(app.clone(), authorize))
        .with_state(app)
}

// Keep the link fragment out of HTTP logs, referrers, and other local pages.
// Neither browser-supplied paths nor model output can name a proxy destination.
async fn authorize(State(app): Shared, request: Request, next: Next) -> Response {
    let headers = request.headers();
    // Serve marks what came from the public internet, also when Funnel is turned on after startup.
    if headers.contains_key("tailscale-funnel-request") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let origin = app.origins.iter().find(|o| o.split_once("://").map(|(_, h)| h) == host);
    let Some(origin) = origin else { return StatusCode::FORBIDDEN.into_response() };
    if request.uri().path().starts_with("/api/")
        && (headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) != Some(origin)
            || headers.get("x-talk").and_then(|h| h.to_str().ok()) != Some(&app.pairing))
    {
        return (StatusCode::FORBIDDEN, "Open the private link printed by Talk.").into_response();
    }
    let mut response = next.run(request).await;
    let out = response.headers_mut();
    out.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'none'".parse().unwrap());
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
        settings.model = quick.0.into();
        settings.effort = quick.1.into();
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
}

async fn dialogues(State(app): Shared, Json(request): Json<Library>) -> Reply {
    Ok(Json(match request {
        Library::New => json!({"id":app.memory.start()?}),
        Library::List(query) => json!({"dialogues":app.memory.list(&query)?}),
        Library::Open(id) => json!({"turns":app.memory.history(id,usize::MAX)?}),
        Library::Forget(id) => {
            app.pending.lock().unwrap().take();
            app.memory.forget(id)?;
            json!({})
        }
    }))
}

async fn prepare(State(app): Shared) -> Reply {
    let speech = async {
        // Serialize first use to limit peak memory and disk activity.
        app.hearing.prepare().await?;
        app.voice.prepare().await
    };
    // Whatever keeps the model from starting is told on the turn that needs it.
    let (speech, _) = tokio::join!(speech, app.warm());
    speech?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Hear {
    dialogue: i64,
    ticket: Option<String>,
}
async fn hear(State(app): Shared, Query(query): Query<Hear>, audio: Bytes) -> Reply {
    let text = app.hearing.transcribe(&audio).await?;
    Ok(Json(app.heard(query.dialogue, text, query.ticket).await?))
}

async fn think(State(app): Shared, Json(request): Json<dialogue::Think>) -> Reply {
    Ok(Json(app.think(request).await?))
}

#[derive(Deserialize)]
struct Call {
    dialogue: i64,
    action: aeon::Tool,
}
async fn tool(State(app): Shared, Json(call): Json<Call>) -> Reply {
    Ok(Json(app.tool(call.dialogue, call.action).await?))
}

#[derive(Deserialize)]
struct Speech {
    text: String,
    review: Option<String>,
}
async fn speak(State(app): Shared, Json(speech): Json<Speech>) -> Result<Response, Problem> {
    let wav = app.voice.speak(&speech.text).await?;
    let mut response = ([(header::CONTENT_TYPE, "audio/wav")], wav).into_response();
    if let Some(id) = &speech.review {
        let mut state = app.pending.lock().unwrap();
        let pending = state.as_mut().context("Readback interrupted. Ask again.")?;
        if let Some(ticket) = pending.read(id, &speech.text)? {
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
                    Some(json!(["Orchestrator replied", d["text"]]))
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
    Ok(Json(json!({"after":last,"updates":updates})))
}
