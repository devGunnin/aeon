//! One foreground voice session, one pending review. The model sees none of
//! these tokens. Recognition cannot dispatch a write, even if HTTP is replayed.
use crate::{
    App, access,
    aeon::{Change, Review},
    dialogue::approves,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

// 20 seconds to start, up to 30 total including the correction window.
// Keep the original lease cap and leave room for upload, recognition and echo.
pub const MAX_AUDIO: usize = 30 * 32000;
const AGAIN: &str = "I couldn’t verify that. Nothing recorded. Shall I read it again?";
const NOISY: &str =
    "It’s too noisy to confirm by voice. Nothing recorded. Use Inbox, or shall I read it again?";

#[derive(Default)]
pub struct Gate {
    lease: String,
    pending: Option<Pending>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub dialogue: i64,
    lease: String,
    pub ticket: String,
}

#[derive(PartialEq)]
enum Step {
    Read,
    Capture,
    Checking,
    Echo,
    Ready,
}

struct Pending {
    dialogue: i64,
    change: Change,
    review: String,
    remaining: String,
    ticket: String,
    step: Step,
    earliest: Instant,
    expires: Instant,
}

impl Gate {
    pub fn start(&mut self) -> Result<Value> {
        self.pending = None;
        self.lease = access::nonce()?;
        Ok(json!({"lease":self.lease}))
    }

    pub fn owns(&self, lease: &str) -> bool {
        !lease.is_empty() && self.lease == lease
    }

    pub fn forget(&mut self, dialogue: i64) {
        if self.pending.as_ref().is_some_and(|p| p.dialogue == dialogue) {
            self.clear();
        }
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }

    pub fn cancel(&mut self, review: &str) {
        if self.pending.as_ref().is_some_and(|p| p.review == review) {
            self.clear();
        }
    }

    pub fn prepare(&mut self, dialogue: i64, lease: &str, review: Review) -> Result<Value> {
        ensure!(self.owns(lease), "Another session started. Reconnect and ask again.");
        let id = access::nonce()?;
        let now = Instant::now();
        let ttl = if matches!(review.change, Change::MergeCard(_)) { 120 } else { 600 };
        let merge = match &review.change {
            Change::MergeCard(decision) => decision.summary(),
            _ => Value::Null,
        };
        let answer = match &review.change {
            Change::Answer { preview, .. } => Some(preview),
            _ => None,
        };
        let reply = json!({"say":review.text,"receipt":"Ready for readback","review":id,
            "merge":merge, "ordinary":answer.is_some(), "answer":answer});
        self.pending = Some(Pending {
            dialogue,
            change: review.change,
            review: id,
            remaining: review.text,
            ticket: access::nonce()?,
            step: Step::Read,
            earliest: now,
            expires: now + Duration::from_secs(ttl),
        });
        Ok(reply)
    }

    // Ordered synthesis alone isn't playback. Bound the earliest possible
    // completion using each generated mono PCM wave, including prefetched audio.
    pub fn read(&mut self, id: &str, text: &str, duration: Duration) -> Result<Option<&str>> {
        let p = self.pending.as_mut().context(AGAIN)?;
        ensure!(
            p.review == id
                && !text.is_empty()
                && p.remaining.starts_with(text)
                && matches!(p.step, Step::Read | Step::Echo)
                && Instant::now() < p.expires,
            AGAIN
        );
        p.earliest = p.earliest.max(Instant::now()) + duration;
        p.remaining.drain(..text.len());
        if p.remaining.is_empty() && p.step == Step::Echo {
            p.earliest += Duration::from_millis(1600);
            p.step = Step::Ready;
        }
        Ok(p.remaining.is_empty().then_some(&p.ticket))
    }

    fn check(&mut self, key: &Key, step: Step) -> Result<&mut Pending> {
        let p = self.pending.as_mut().context(AGAIN)?;
        let now = Instant::now();
        ensure!(
            !self.lease.is_empty()
                && self.lease == key.lease
                && p.dialogue == key.dialogue
                && p.ticket == key.ticket
                && p.step == step
                && p.remaining.is_empty()
                && now >= p.earliest
                && now < p.expires,
            AGAIN
        );
        Ok(p)
    }

    pub fn arm(&mut self, key: &Key) -> Result<Value> {
        let p = self.check(key, Step::Read)?;
        p.step = Step::Capture;
        p.earliest = Instant::now();
        p.expires = p.expires.min(Instant::now() + Duration::from_secs(50));
        p.ticket = access::nonce()?;
        Ok(json!({"ticket":p.ticket}))
    }

    // The paired UI reports a continuous hold. Rotate the capture key on
    // pointer-down so a competing voice upload cannot also win this review.
    pub fn hold(&mut self, key: &Key) -> Result<Value> {
        let p = self.check(key, Step::Capture)?;
        ensure!(matches!(p.change, Change::Answer { .. }), "This review needs voice confirmation.");
        p.ticket = access::nonce()?;
        p.step = Step::Ready;
        p.earliest = Instant::now() + Duration::from_millis(1200);
        Ok(json!({"ticket":p.ticket}))
    }

    fn begin(&mut self, key: &Key, bytes: usize) -> Result<Option<Value>> {
        let p = self.check(key, Step::Capture)?;
        p.step = Step::Checking;
        // The browser includes the arm round trip in the recording. Reject
        // implausibly early uploads and stale recordings even within the lease.
        let elapsed = p.earliest.elapsed().as_secs_f64();
        let length = bytes as f64 / 32000.;
        if elapsed + 0.35 >= length && elapsed < length + 4. {
            return Ok(None);
        }
        self.clear();
        let say = if elapsed >= length + 4. {
            "The recording arrived too late. Nothing recorded. Shall I read it again?"
        } else {
            AGAIN
        };
        Ok(Some(json!({"retry":true,"say":say})))
    }

    fn recognized(&mut self, key: &Key, text: &str) -> Result<Value> {
        let p = self.check(key, Step::Checking)?;
        let grant = match &p.change {
            Change::MergeCard(decision) => decision.grant.as_ref(),
            _ => None,
        };
        if !grant.map_or_else(|| approves(text), |g| g.accepts(text)) {
            self.clear();
            let cancelled = matches!(
                text.trim().trim_end_matches(['.', '!']).to_ascii_lowercase().as_str(),
                "no" | "stop" | "cancel" | "skip" | "never mind" | "nevermind" | "not yet"
            );
            return Ok(
                json!({"retry":!cancelled,"say":if cancelled {"Cancelled. Nothing recorded."} else {AGAIN}}),
            );
        }
        p.ticket = access::nonce()?;
        if let Some(g) = grant {
            p.step = Step::Echo;
            p.remaining = format!("About to authorize {}. Say stop to cancel.", g.target());
            return Ok(json!({"say":p.remaining,"review":p.review}));
        }
        p.step = Step::Ready;
        Ok(json!({"ticket":p.ticket}))
    }

    fn take(&mut self, key: &Key) -> Result<Change> {
        self.check(key, Step::Ready)?;
        Ok(self.pending.take().unwrap().change)
    }
}

// Require full 40 ms frames, an unbroken quiet lead and correction window,
// audible speech and no sustained clipping. Refuse noisy captures conservatively.
fn clean(pcm: &[u8]) -> Result<(), &'static str> {
    const FRAME: usize = 1280;
    if !pcm.len().is_multiple_of(FRAME) || !(48 * FRAME..=MAX_AUDIO).contains(&pcm.len()) {
        return Err(AGAIN);
    }
    let mut clipped = 0;
    let levels: Vec<_> = pcm
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|frame| {
            let energy = frame
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    let v = i16::from_le_bytes(*pair) as f64 / 32768.;
                    if v.abs() > 0.999 {
                        clipped += 1;
                    }
                    v * v
                })
                .sum::<f64>();
            (energy / 640.).sqrt()
        })
        .collect();
    if levels[levels.len() - 40..].iter().any(|&v| v >= 0.013) {
        return Err(NOISY);
    }
    if levels[..4].iter().any(|&v| v >= 0.013) {
        return Err(
            "I heard sound too early. Wait a beat after I finish. Nothing recorded. Shall I read it again?",
        );
    }
    // Don't rely on ASR to retain a separate correction after a pause.
    let mut quiet = 0;
    let mut started = false;
    for &level in &levels {
        if level > 0.018 {
            if started && quiet >= 18 {
                return Err(AGAIN);
            }
            started = true;
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    if clipped >= 80 || levels.iter().filter(|&&v| v > 0.022).count() < 3 {
        return Err(AGAIN);
    }
    Ok(())
}

impl App {
    pub async fn confirm(&self, key: Key, audio: &[u8]) -> Result<Value> {
        // Consume even an empty, defective or timed out recording. A newer
        // session, interruption or new turn while waiting invalidates Checking.
        if let Some(retry) = self.gate.lock().unwrap().begin(&key, audio.len())? {
            return Ok(retry);
        }
        if let Err(say) = clean(audio) {
            let mut gate = self.gate.lock().unwrap();
            gate.check(&key, Step::Checking)?;
            gate.clear();
            return Ok(json!({"retry":true,"say":say}));
        }
        let text = self.hearing.transcribe(audio).await?;
        if !text.is_empty() {
            self.memory.append(key.dialogue, "captain", &text)?;
        }
        self.gate.lock().unwrap().recognized(&key, &text)
    }

    pub async fn commit(self: &Arc<Self>, key: Key) -> Result<Value> {
        let change = self.gate.lock().unwrap().take(&key)?;
        self.apply(key.dialogue, change, String::new()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare(gate: &mut Gate) -> (String, Key) {
        let lease = gate.start().unwrap()["lease"].as_str().unwrap().to_owned();
        let review = Review {
            text: "Replace red. With blue.".into(),
            change: Change::Profile(None, json!({})),
        };
        let id = gate.prepare(1, &lease, review).unwrap()["review"].as_str().unwrap().to_owned();
        assert!(gate.read("wrong", "Replace red.", Duration::ZERO).is_err());
        assert!(gate.read(&id, " With blue.", Duration::ZERO).is_err());
        assert!(gate.read(&id, "Replace red.", Duration::ZERO).unwrap().is_none());
        assert!(gate.read(&id, " With green.", Duration::ZERO).is_err());
        let ticket = gate.read(&id, " With blue.", Duration::ZERO).unwrap().unwrap().to_owned();
        (id, Key { dialogue: 1, lease, ticket })
    }

    #[test]
    fn hold_needs_an_armed_ordinary_answer_and_competes_with_speech() {
        let mut gate = Gate::default();
        let (_, mut key) = prepare(&mut gate);
        key.ticket = gate.arm(&key).unwrap()["ticket"].as_str().unwrap().into();
        assert!(gate.hold(&key).is_err()); // profile edit
        for event in ["commit", "cancel", "replace", "voice"] {
            let lease = gate.start().unwrap()["lease"].as_str().unwrap().to_owned();
            let review = Review {
                text: "Morning.".into(),
                change: Change::Answer { id: 44, body: json!({}), preview: json!({}) },
            };
            let reply = gate.prepare(1, &lease, review).unwrap();
            assert_eq!(reply["ordinary"], true);
            let id = reply["review"].as_str().unwrap();
            let ticket = gate.read(id, "Morning.", Duration::ZERO).unwrap().unwrap().into();
            let mut key = Key { dialogue: 1, lease, ticket };
            assert!(gate.hold(&key).is_err());
            key.ticket = gate.arm(&key).unwrap()["ticket"].as_str().unwrap().into();
            if event == "voice" {
                gate.begin(&key, 0).unwrap();
                assert!(gate.hold(&key).is_err());
                continue;
            }
            let receipt = gate.hold(&key).unwrap();
            assert!(gate.hold(&key).is_err());
            assert!(gate.begin(&key, 0).is_err());
            key.ticket = receipt["ticket"].as_str().unwrap().into();
            assert!(gate.take(&key).is_err()); // too early
            gate.pending.as_mut().unwrap().earliest = Instant::now();
            match event {
                "cancel" => gate.cancel(id),
                "replace" => {
                    gate.start().unwrap();
                }
                _ => assert!(matches!(gate.take(&key), Ok(Change::Answer { id: 44, .. }))),
            }
            assert!(gate.take(&key).is_err());
        }
    }

    #[test]
    fn ordered_playback_then_one_utterance_then_one_write() {
        let mut gate = Gate::default();
        let (_, mut key) = prepare(&mut gate);
        assert!(gate.take(&key).is_err());
        gate.pending.as_mut().unwrap().earliest += Duration::from_secs(1);
        assert!(gate.arm(&key).is_err());
        gate.pending.as_mut().unwrap().earliest = Instant::now();
        key.dialogue = 2;
        assert!(gate.arm(&key).is_err());
        key.dialogue = 1;
        let armed = gate.arm(&key).unwrap();
        assert!(gate.arm(&key).is_err());
        key.ticket = armed["ticket"].as_str().unwrap().into();
        gate.begin(&key, 0).unwrap();
        assert!(gate.begin(&key, 0).is_err());
        let receipt = gate.recognized(&key, "Approve.").unwrap();
        assert!(gate.take(&key).is_err());
        key.ticket = receipt["ticket"].as_str().unwrap().into();
        assert!(gate.take(&key).is_ok());
        assert!(gate.take(&key).is_err());
    }

    #[test]
    fn silence_cancellation_expiry_and_a_second_tab_all_invalidate() {
        let mut gate = Gate::default();
        for event in ["", "approve, but wait", "cancel", "mute", "expired", "other tab"] {
            let (id, mut key) = prepare(&mut gate);
            key.ticket = gate.arm(&key).unwrap()["ticket"].as_str().unwrap().into();
            gate.begin(&key, 0).unwrap();
            match event {
                "mute" => gate.cancel(&id),
                "expired" => gate.pending.as_mut().unwrap().expires = Instant::now(),
                "other tab" => {
                    gate.start().unwrap();
                }
                text => assert!(gate.recognized(&key, text).unwrap()["ticket"].is_null()),
            }
            assert!(gate.recognized(&key, "Approve").is_err());
            assert!(gate.take(&key).is_err());
        }
    }

    #[test]
    fn delayed_upload_explains_retry_and_consumes_the_attempt() {
        let mut gate = Gate::default();
        let (_, mut key) = prepare(&mut gate);
        key.ticket = gate.arm(&key).unwrap()["ticket"].as_str().unwrap().into();
        gate.pending.as_mut().unwrap().earliest -= Duration::from_secs(10);
        let retry = gate.begin(&key, 5 * 32000).unwrap().unwrap();
        assert_eq!(retry["retry"], true);
        assert!(retry["say"].as_str().unwrap().contains("too late"));
        assert!(gate.begin(&key, 10 * 32000).is_err());
        assert!(gate.recognized(&key, "Approve").is_err());
        assert!(gate.take(&key).is_err());
    }

    #[test]
    fn reject_cut_noisy_or_clipped_windows() {
        let synthetic = |level: i16| {
            (0..60 * 640)
                .flat_map(|i| {
                    if (640 * 6..640 * 18).contains(&i) { level } else { 0i16 }.to_le_bytes()
                })
                .collect::<Vec<_>>()
        };
        let audio = synthetic(2000);
        clean(&audio).unwrap();
        let mut late = vec![0; MAX_AUDIO - audio.len()];
        late.extend_from_slice(&audio);
        clean(&late).unwrap();
        late.extend_from_slice(&[0; 1280]);
        assert!(clean(&late).is_err());
        assert!(clean(&audio[1280 * 4..]).unwrap_err().contains("too early"));
        assert!(clean(&audio[..1280 * 56]).is_err());
        // Steady noise also fills the lead. Waiting a beat would not help.
        let noisy: Vec<_> = audio
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&b| (i16::from_le_bytes(b) + 500).to_le_bytes())
            .collect();
        assert_eq!(clean(&noisy), Err(NOISY));
        assert!(clean(&audio[1..]).is_err());
        let mut split = audio.clone();
        split.extend_from_slice(&audio);
        assert!(clean(&split).is_err());
        assert!(clean(&synthetic(i16::MAX)).is_err());
        assert!(clean(&synthetic(10)).is_err());
        assert!(clean(&[32; 1280 * 60]).is_err());
    }

    #[tokio::test]
    async fn operator_changes_need_voice_and_send_only_the_reviewed_value() {
        use crate::{
            aeon::{Aeon, Outcome, Tool},
            memory::Memory,
        };
        use axum::{
            Json, Router,
            routing::{delete, get},
        };

        let router = Router::new()
            .route(
                "/api/settings",
                get(async || {
                    Json(json!({"settings":[
                        {"key":"calm","value":"off"},{"key":"max_agents","value":"3"}
                    ]}))
                })
                .put(async |Json(body): Json<Value>| {
                    assert!(
                        body == json!({"set":{"calm":"on"},"base":{"calm":"off"}})
                            || body == json!({"set":{"max_agents":"5"},"base":{"max_agents":"3"}})
                    );
                    Json(json!({}))
                }),
            )
            .route(
                "/api/memory",
                get(async || Json(json!({"memories":[{"id":6,"text":"Use Node 22"}]}))),
            )
            .route("/api/memory/6", delete(async || Json(json!({"forgotten":6}))))
            .route(
                "/api/directives",
                get(async || Json(json!({"directives":[{"id":7,"text":"Hold billing"}]}))).post(
                    async |Json(body): Json<Value>| {
                        assert_eq!(body, json!({"text":"No Friday releases"}));
                        Json(json!({"directive":{"id":8}}))
                    },
                ),
            )
            .route("/api/directives/7", delete(async || Json(json!({"cleared":7}))));
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let aeon = Aeon::new(socket.local_addr().unwrap().port()).unwrap();
        tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("talk-review-{}", std::process::id()));
        let memory = Memory::open(&dir).unwrap();
        let mut gate = Gate::default();
        let lease = gate.start().unwrap()["lease"].as_str().unwrap().to_owned();
        for (tool, detail, expected) in [
            (
                json!({"tool":"directive","text":"No Friday releases"}),
                "No Friday releases",
                "Directive 8 is set.",
            ),
            (json!({"tool":"directive","clear":7}), "Hold billing", "Cleared directive 7."),
            (json!({"tool":"forget","id":6}), "Use Node 22", "Forgot memory 6."),
            (
                json!({"tool":"setting","key":"calm","value":"on"}),
                "from off to on",
                "Calm mode is now on.",
            ),
            (
                json!({"tool":"setting","key":"max_agents","value":"5"}),
                "from 3 to 5",
                "Agent limit set to 5.",
            ),
        ] {
            let action: Tool = serde_json::from_value(tool).unwrap();
            let Outcome::Review(review) = aeon.prepare(action, &memory, 1, &[]).await.unwrap()
            else {
                panic!()
            };
            let reply = gate.prepare(1, &lease, review).unwrap();
            let words = reply["say"].as_str().unwrap();
            assert!(words.contains(detail));
            assert_eq!(reply["ordinary"], false);
            let id = reply["review"].as_str().unwrap();
            let ticket = gate.read(id, words, Duration::ZERO).unwrap().unwrap().into();
            let mut key = Key { dialogue: 1, lease: lease.clone(), ticket };
            key.ticket = gate.arm(&key).unwrap()["ticket"].as_str().unwrap().into();
            assert!(gate.hold(&key).is_err());
            assert!(gate.take(&key).is_err());
            gate.begin(&key, 0).unwrap();
            key.ticket =
                gate.recognized(&key, "Approve.").unwrap()["ticket"].as_str().unwrap().into();
            assert_eq!(aeon.apply(gate.take(&key).unwrap()).await.unwrap().0, expected);
            assert!(gate.take(&key).is_err());
        }
        for (key, value) in [("merge_method", "merge"), ("calm", "yes"), ("max_agents", "17")] {
            let action = Tool::Setting { key: key.into(), value: value.into() };
            assert!(!matches!(aeon.prepare(action, &memory, 1, &[]).await, Ok(Outcome::Review(_))));
        }
        drop(memory);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn one_scoped_choice_after_echo_with_an_unchanged_card() {
        use crate::{
            aeon::{Aeon, Outcome},
            merge::Decision,
        };
        use axum::{
            Json, Router,
            routing::{get, post},
        };
        use std::sync::Mutex;

        let head = "a".repeat(40);
        let data = json!({"messages":[],"card":{"kind":"merge","id":9,"state":"open","repo":"garden","revision":4,"item_id":7,
            "pr_url":"https://github.com/example/garden/pull/12","commit_sha":head,"title":"Water on sunny days",
            "lands":{"commits":3,"earlier":1,"into":"main","with":[2]},"change":"3 files",
            "facets":[{"level":2,"label":"Access","value":"New permission"}],"unpictured":true,
            "work":null,"problem":null,"stale":null,"withheld":null,
            "options":[{"label":"Ship, then document","effect":"merge","detail":"Add release notes"},
                       {"label":"Ship then document","effect":"answer","detail":"Not yet"}]}});
        let current = Arc::new(Mutex::new(data.clone()));
        let view = current.clone();
        let (tx, mut writes) = tokio::sync::mpsc::unbounded_channel();
        let server = Router::new()
            .route("/api/cards/9", get(async move || Json(view.lock().unwrap().clone())))
            .route("/api/cards/9/evidence", get(async move || Json(json!({"to":head}))))
            .route(
                "/api/cards/9/resolve",
                post(async move |Json(body): Json<Value>| {
                    tx.send(body).unwrap();
                    Json(json!({"card":{"state":"resolved"}}))
                }),
            );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let aeon = Aeon::new(socket.local_addr().unwrap().port()).unwrap();
        tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
        let prepare = async |value: Value, label: &str| {
            Decision::prepare(&aeon, value, 9, Some(label.into()), None).await
        };
        let label = "Ship, then document";
        let Outcome::Review(no) = prepare(data.clone(), "Ship then document").await.unwrap() else {
            panic!()
        };
        assert!(no.text.contains("revoke unused permission"));
        assert!(!no.text.contains("confirm merge"));
        for field in ["work", "problem", "stale", "withheld", "commit_sha"] {
            let mut bad = data.clone();
            bad["card"][field] = "changed".into();
            assert!(prepare(bad, label).await.is_err());
        }
        let mut duplicate = data.clone();
        duplicate["card"]["options"][1]["label"] = label.into();
        assert!(prepare(duplicate, label).await.is_err());

        for case in ["approve", "correction", "stop", "changed", "valid"] {
            let mut gate = Gate::default();
            let lease = gate.start().unwrap()["lease"].as_str().unwrap().to_owned();
            let Outcome::Review(review) = prepare(data.clone(), label).await.unwrap() else {
                panic!()
            };
            for phrase in [
                "PR 12 into main",
                "1 earlier commit.",
                "Add release notes",
                "Access",
                "unverified",
                "Missing visual",
            ] {
                assert!(review.text.contains(phrase));
            }
            let text = review.text.clone();
            let challenge = text.rsplit_once("then ").unwrap().1;
            let id =
                gate.prepare(1, &lease, review).unwrap()["review"].as_str().unwrap().to_owned();
            let ticket = gate.read(&id, &text, Duration::ZERO).unwrap().unwrap().to_owned();
            let mut key = Key { dialogue: 1, lease, ticket };
            key.ticket = gate.arm(&key).unwrap()["ticket"].as_str().unwrap().into();
            assert!(gate.hold(&key).is_err()); // even with a valid armed merge key
            gate.begin(&key, 0).unwrap();
            let words = match case {
                "approve" => "Approve".to_owned(),
                "correction" => format!("Confirm merge PR12 {challenge} Wait."),
                _ => format!("Confirm merge PR12 {challenge}"),
            };
            let out = gate.recognized(&key, &words).unwrap();
            assert!(gate.take(&key).is_err());
            if matches!(case, "approve" | "correction") {
                assert!(out["say"].as_str().unwrap().contains("again?"));
                assert!(out["review"].is_null());
                continue;
            }
            assert_eq!(out["review"], id);
            key.ticket = gate
                .read(&id, out["say"].as_str().unwrap(), Duration::ZERO)
                .unwrap()
                .unwrap()
                .to_owned();
            assert!(gate.take(&key).is_err()); // too early even after synthesis
            gate.pending.as_mut().unwrap().earliest = Instant::now();
            if case == "stop" {
                gate.cancel(&id);
                assert!(gate.take(&key).is_err());
                continue;
            }
            if case == "changed" {
                current.lock().unwrap()["messages"] = json!([{"text":"Wait"}]);
            }
            let result = aeon.apply(gate.take(&key).unwrap()).await;
            assert!(gate.take(&key).is_err());
            *current.lock().unwrap() = data.clone();
            if case == "valid" {
                assert!(result.unwrap().0.contains("still has to merge"));
                assert_eq!(
                    writes.try_recv().unwrap(),
                    json!({"choice":{"label":label,"revision":4}})
                );
            } else {
                assert!(result.is_err());
            }
            assert!(writes.try_recv().is_err());
        }
    }
}
