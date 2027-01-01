import { AudioCall, likelyReads, Intake, unfinished } from "./audio.mjs";

const $ = id => document.getElementById(id);
const node = (tag, text) => {
  const el = document.createElement(tag);
  if (text !== undefined) el.textContent = text;
  return el;
};

// Interpolate the two boundary curves of the motion study.
const outer = [197,36,318,22,398,202,308,302,223,396,16,339,47,186,62,111,128,44,197,36];
const inner = [240,155,320,125,360,280,234,279,125,278,52,246,129,124,207,12,151,191,240,155];
for (let n = 0; n < 42; n++) {
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  const coords = outer.map((v, i) => v + (inner[i] - v) * n / 41);
  path.setAttribute("d", "M" + coords.slice(0, 2).join(" ") + "C" + coords.slice(2).join(" ") + "Z");
  path.setAttribute("transform", "rotate(" + (-119 * n / 41) + " 200 200)");
  $("wave").append(path);
}

if (location.hash) {
  sessionStorage.setItem("talk", location.hash.slice(1));
  history.replaceState(null, "", location.pathname);
}
const MISSED = "I missed part of that. Please repeat the whole request.";
const UNREACHABLE = "Can’t reach Talk. Tap Talk in the Aeon chat to open it again.";
async function api(name, body = {}, signal) {
  const audio = body instanceof Int16Array;
  const response = await fetch("/api/" + name, {
    method: "POST", signal, body: audio ? body : JSON.stringify(body),
    headers: { "x-talk": sessionStorage.getItem("talk") || "",
      "Content-Type": audio ? "application/octet-stream" : "application/json" },
  }).catch(err => {
    if (signal?.aborted) throw err;
    throw Error(UNREACHABLE);
  });
  if (!response.ok) {
    const text = await response.text();
    let message = text;
    try { message = JSON.parse(text).error; } catch { /* Plain HTTP error */ }
    throw Error(message || UNREACHABLE);
  }
  return name === "speak" ? response : response.json();
}

const actions = {
  inbox: ["Read Inbox","inbox"], card: ["Read card","inbox"], ask: ["Ask Inbox agent","ask"],
  answer: ["Answer card","answer"], chat: ["Read orchestrator chat","ask"], send: ["Message orchestrator","send"],
  items: ["Read queue"], item: ["Read item"], status: ["Check status"], recall: ["Recall conversations","history"],
  profile: ["Read profile"], vision: ["Read Vision"], preferences: ["Read card preferences"],
  edit_profile: ["Update profile"], edit_vision: ["Update Vision"],
};

function showLatest() {
  const last = $("log").lastElementChild;
  $("latest").replaceChildren(last ? last.cloneNode(true) : "Activity");
}
showLatest();
$("expand").onclick = () => {
  const open = $("expand").getAttribute("aria-expanded") === "true";
  $("expand").setAttribute("aria-expanded", String(!open));
  $("expand").setAttribute("aria-label", open ? "Show activity" : "Hide activity");
  $("timeline").scrollTop = $("timeline").scrollHeight;
};

function activity(title, symbol = "read") {
  const row = node("div");
  row.className = "event pending";
  const badge = node("span");
  badge.className = "badge";
  const icon = $("mic").firstElementChild.cloneNode(true);
  icon.firstElementChild.setAttribute("href", "#i-" + symbol);
  badge.append(icon);
  const body = node("div");
  const detail = node("small", "Working…");
  body.append(node("b", title), detail, node("time", new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })));
  row.append(badge, body);
  $("log").append(row);
  showLatest();
  $("timeline").scrollTop = $("timeline").scrollHeight;
  return (text, ok = true) => {
    row.className = ok ? "event done" : "event failed";
    detail.textContent = text;
    showLatest();
  };
}

let config, session, call, work, dialogue, ticket, pendingTitle, spokenAfter, sending;
let intake, lease, review, proposal, repeat;
let canInterrupt = false;
let cutOff = false;
let prompting = false;
let muted = false;
const motion = matchMedia("(prefers-reduced-motion: reduce)");
function display(mode, state, words, hint) {
  $("stage").dataset.mode = mode;
  $("state").textContent = state;
  if (words !== undefined) {
    $("fallback").replaceChildren();
    $("caption").textContent = words;
    $("caption").classList.toggle("long", words.length > 105);
    $("caption").scrollTop = 0;
  }
  if (hint !== undefined) $("hint").textContent = hint;
}

function control(id, label) {
  if (id === "mic") canInterrupt = label === "Interrupt";
  $(id).title = label;
  $(id).setAttribute("aria-label", label);
}
function interrupt() {
  if (review) api("cancel", review).catch(() => {});
  review = null;
  if (call) call.guard = null;
  work?.abort();
  work = new AbortController();
  ticket = null;
  spokenAfter = null;
  return work.signal;
}

function listening(words) {
  display("listening", "Listening", words, ticket ? "Waiting for your confirmation" : "Speak anytime · Tap the mic to pause");
  control("mic", "Pause microphone");
}

function pause(message = "Tap the mic to continue.") {
  const partial = call?.hear.recording();
  if (partial && intake) intake.discard();
  if (review) message += " Confirmation cancelled. Ask for a new readback.";
  else if (partial) message += " Last phrase cut short. Please repeat it.";
  if (intake?.depth) message += " Finishing transcription. Check saved conversations.";
  interrupt();
  repeat = proposal = null;
  session?.abort();
  call = session = null;
  $("art").style.scale = "";
  display("idle", "Paused", message, "Tap the mic to resume");
  control("mic", "Resume talking");
}

function end() {
  const partial = call?.hear.recording();
  const saving = intake?.depth;
  pause();
  display("idle", "Ready", partial ? "Last phrase cut short. Earlier turns are in history." :
    saving ? "Finishing transcription. Check saved conversations." : dialogue ? "Conversation saved." : "Tap the mic to start talking.", "Tap the mic for a new conversation");
  control("mic", "Start talking");
  dialogue = intake = null;
}

async function start() {
  session = new AbortController();
  const { signal } = session;
  try {
    intake ??= new Intake(api, dialogue);
    call = new AudioCall(speechStart, speechEnd, level => {
      if (!motion.matches) $("art").style.scale = 1 + Math.min(.10, level * .9);
    }, pause, () => ticket, confirmation => {
      if (confirmation) return stopConfirmation(call, "Audio skipped.");

      if (call.hear.recording() || intake.depth) intake.gap = true;
      else {
        call.hear.discard();
        intake.discard();
        trouble(MISSED, interrupt());
      }
    }, () => {
      if (ticket) display("listening", "Awaiting approval", undefined, "Speak now · Say cancel to keep it open");
    });
    display("thinking", "Connecting", "Allow microphone access to talk.", "Audio only · Tap the mic to cancel");
    control("mic", "Cancel connection");
    await call.open(signal);
    signal.throwIfAborted();
    if (!config) await loadSettings();
    signal.throwIfAborted();
    display("thinking", "Starting voice", "Preparing your local voice.", "First use downloads the speech models. You can cancel anytime.");
    await api("prepare", {}, signal);
    signal.throwIfAborted();
    intake.focus = null;
    if (!dialogue) {
      $("log").replaceChildren();
      showLatest();
    }
    const active = await api("session", {}, signal);
    signal.throwIfAborted();
    lease = active.lease;
    call.ready = true;
    stayAwake(signal);
    listening("I’m listening, Captain.");
    follow(signal);
  } catch (err) {
    if (!signal.aborted) pause(err.name === "NotAllowedError" ? "Allow the microphone in your browser, then tap to try again." : err.message);
  }
}

// Talking leaves the screen untouched, and a phone that locks would end the call.
async function stayAwake(signal) {
  try {
    const lock = await navigator.wakeLock.request("screen");
    if (signal.aborted) lock.release();
    else signal.addEventListener("abort", () => lock.release(), { once: true });
  } catch { /* An older browser or low battery. The call works until the screen locks. */ }
}

// The playhead reaching the end of the readback is what arms the next utterance.
// Starting speech early, muting, losing focus or hanging up discards the ticket.
function speechStart(atOnset) {
  // A mute or interrupt can invalidate the ticket during the detector's attack.
  const confirmation = !muted && atOnset === ticket ? atOnset : null;
  // A sound that stops an answer needs a prompt, even if it had no words.
  cutOff = canInterrupt && !prompting;
  if (confirmation) ticket = null;
  else interrupt();
  spokenAfter = confirmation;
  // Have the voice, hearing and model ready by the time this sentence ends.
  api("prepare", {}, session.signal).catch(() => {});
  display("listening", confirmation ? "Confirming" : "Listening", "…",
    confirmation ? "Tap the mic to cancel" : "Pause or tap the mic to finish");
  control("mic", confirmation ? "Cancel confirmation" : "Finish speaking");
}

async function speechEnd(pcm, reason, low) {
  const { signal } = work;
  const confirmation = muted ? null : spokenAfter;
  const lane = intake;
  const ended = performance.now();
  let sendDeadline;
  try {
    if (reason !== "chunk") {
      display("thinking", "Transcribing", undefined, "On this computer");
      control("mic", "Interrupt");
    }
    if (confirmation) return await decide(pcm, reason, confirmation, signal);
    await lane.enqueue(pcm, low && reason === "quiet" && !cutOff && !repeat && !sending);
    signal.throwIfAborted();
    dialogue = lane.dialogue;
    if (reason === "chunk") return;
    if (lane.gap) {
      lane.discard();
      return await trouble(MISSED, signal);
    }
    if (!lane.parts.length) return listening("");
    const parts = lane.parts.slice();
    const text = parts.map(part => part.text).join(" ");
    const heard = parts.at(-1);
    const incomplete = unfinished(text);
    // Start recognition at 600 ms. Count that work towards the continuation
    // grace period, especially on a slow uplink.
    const wait = (incomplete ? 1600 : 500) - (performance.now() - ended);
    if (reason !== "finish" && wait > 0) {
      display("listening", "Listening", text, "Go on, or pause for a reply");
      $("caption").scrollTop = $("caption").scrollHeight;
      await new Promise(resolve => setTimeout(resolve, wait));
      signal.throwIfAborted();
    }
    if (incomplete) return await reply({ say: "What comes next?" }, signal);
    display("thinking", "Thinking", text, "Speak to interrupt");
    $("caption").scrollTop = $("caption").scrollHeight;
    control("mic", "Interrupt");
    // An interrupted send still runs. Let its receipt reach history before
    // asking the model whether the preceding request still needs to be sent.
    await sending?.catch(() => {});
    signal.throwIfAborted();
    const observations = [];
    const focus = lane.focus;
    lane.focus = null;
    const revisions = new Map();
    if (focus?.complete) revisions.set(focus.id, focus.revision);
    // Only the server knows whether a failed call is safe to correct. A lost
    // response can mean Aeon already has the message, so end the turn on error.
    const run = async action => {
      const [name, symbol] = actions[action.tool];
      const title = name + (action.id ? " " + action.id : action.repo ? " · " + action.repo : "");
      const complete = activity(title, symbol);
      if (action.tool === "answer" && revisions.has(action.id)) {
        action.revision = revisions.get(action.id);
      }
      const immediate = action.tool === "send" || action.tool === "ask";
      // Talk gives Aeon 8 seconds. Past that the link is stalled, and later turns wait on this.
      if (immediate) sendDeadline = AbortSignal.timeout(10000);
      const request_id = immediate ? crypto.randomUUID() : undefined;
      const request = api("tool", { dialogue, action, request_id, lease }, sendDeadline ?? signal);
      if (immediate) { lane.parts = []; sending = request; }
      let tool;
      try {
        tool = await request;
        sendDeadline = null;
      } catch (err) {
        complete(signal.aborted ? "Interrupted. Check activity before retrying." :
          sendDeadline?.aborted ? "Check Aeon before retrying." : err.message, false);
        throw err;
      } finally {
        if (sending === request) sending = null;
      }
      complete(tool.receipt, tool.ok);
      signal.throwIfAborted();
      if (action.tool === "card" && tool.revision != null && !revisions.has(action.id)) {
        revisions.set(action.id, tool.revision);
      }
      if (tool.review) {
        pendingTitle = title;
        proposal = action;
      }
      if (tool.observation) observations.push(tool.observation);
      return tool;
    };
    // A retry only prepares another readback against the current card.
    // Its previous ticket, words and challenge cannot be reused.
    const previous = repeat;
    repeat = null;
    if (previous && /^(?:yes|repeat|read it again|try again)[.!]?$/i.test(text.trim())) {
      lane.parts = [];
      const fresh = await run(previous);
      return await reply(fresh.say ? fresh : { say: "I couldn’t prepare that again. Shall I check the current details?" }, signal);
    }
    const reads = likelyReads(text, focus);
    const fetched = await Promise.all(reads.map(run));
    signal.throwIfAborted();
    if (fetched[0]?.say) {
      lane.parts = [];
      const reading = { id: reads[0].id, revision: fetched[0].revision };
      lane.focus = reading;
      await reply(fetched[0], signal);
      // Muted readouts are shown in full. Barge-in aborts playback and
      // leaves complete unset, so an ordinal will replay the current list.
      reading.complete = !signal.aborted;
      return;
    }
    for (let turn = 0; turn < 8; turn++) {
      const result = await api("think", { dialogue, turn: heard.id, parts: parts.map(part => part.id), missed: lane.missed, observations, last: turn === 7 }, signal);
      signal.throwIfAborted();
      if (result.recalled && !turn) activity("Recalled earlier conversations", "history")(result.recalled.join(" · "));
      if (result.say) { lane.parts = []; return await reply(result, signal); }
      const tool = await run(result.action);
      if (tool.say) { lane.parts = []; return await reply(tool, signal); }
    }
    lane.discard();
    await reply({ say: "There’s more to check. What should I focus on?" }, signal);
  } catch (err) {
    // The browser can time out even after Aeon has received the message.
    const message = sendDeadline?.aborted ? "I couldn’t confirm delivery. Check Aeon before retrying." : err.message;
    if (!signal.aborted) {
      if (review) {
        repeat = proposal;
        return await trouble("I couldn’t finish the readback. Shall I try again?", interrupt());
      }
      // A failed chunk is still mid-utterance. Ask once at its endpoint
      // so the remaining audio cannot be taken as a fresh request.
      if (reason === "chunk" && lane.gap) return;
      const missed = lane.gap;
      if (missed) lane.discard();
      await trouble(missed ? MISSED : message, signal);
    }
  }
}

// Say what went wrong, as the Captain may only be listening. Details stay on screen.
async function trouble(message, signal) {
  prompting = true;
  try { await reply({ say: message.split(": ")[0] }, signal); } catch { /* It is shown below. */ }
  prompting = false;
  if (!signal.aborted) listening(message);
}

// Invalidate the review before draining. Neither a correction nor the
// tail of a broken confirmation should start a new model turn.
function stopConfirmation(audio, reason) {
  if (review && !audio.guard) activity(pendingTitle, "answer")(reason + " Nothing recorded.", false);
  const next = interrupt();
  repeat = proposal;
  audio.drain(next).then(() => {
    if (!next.aborted) trouble(reason + " Nothing recorded. Shall I read it again?", next);
  }, () => {});
}

// Never pass an uncertain approval back through the agent as a new instruction.
// Once the server has recognized the whole clip, keep listening through the
// spoken consequence and a final correction window before sending the receipt key.
async function decide(pcm, reason, armed, signal) {
  const audio = call;
  if (reason === "noisy") {
    return stopConfirmation(audio, "It’s too noisy to confirm by voice. You can use Inbox.");
  }
  if (reason === "timeout") {
    return stopConfirmation(audio, "The confirmation window ended.");
  }
  const complete = activity(pendingTitle, "answer");
  const again = "Nothing recorded. Shall I read it again?";
  let dispatch, received;
  try {
    audio.guard = level => {
      if (level < .013) return;
      stopConfirmation(audio, "Stopped.");
    };
    const key = await armed;
    signal.throwIfAborted();
    if (!key) throw Error(again);
    const result = await api("confirm?" + new URLSearchParams(key), pcm, signal);
    signal.throwIfAborted();
    let receipt = result.ticket;
    if (result.review) {
      receipt = await reply(result, signal, true);
      display("listening", "Say stop to cancel", result.say, "Listening before authorization");
      await audio.quiet(signal);
    }
    signal.throwIfAborted();
    if (!receipt) {
      if (result.retry) repeat = proposal;
      complete(result.say || again);
      audio.guard = spokenAfter = review = null;
      return await reply({ say: result.say || again }, signal);
    }
    audio.guard = spokenAfter = review = null;
    display("thinking", "Recording decision", undefined, "Check activity for the receipt");
    dispatch = sending = api("commit", { dialogue, lease, ticket: receipt }, AbortSignal.timeout(15000));
    received = await dispatch;
    complete(received.receipt, received.ok);
    if (!signal.aborted) await reply(received, signal);
  } catch (err) {
    if (received) {
      if (!signal.aborted) listening(received.receipt);
      return;
    }
    const message = dispatch ? "I couldn’t verify delivery. Check Aeon before retrying." : again;
    complete(message, false);
    if (!signal.aborted) {
      if (!dispatch) repeat = proposal;
      const next = interrupt();
      await trouble(message, next);
    }
  } finally {
    if (dispatch && sending === dispatch) sending = null;
  }
}

async function reply(result, signal, echo = false) {
  const { say, link } = result;
  if (muted) listening(say);
  else display("thinking", "Preparing voice", say, "Speak to interrupt");
  if (link && config.aeon) {
    const open = node("a", "Open in Aeon ↗");
    open.href = config.aeon + "/#/" + link;
    open.target = "_blank";
    open.rel = "noopener";
    $("fallback").append(open);
  }
  if (muted) {
    if (result.review) $("hint").textContent = "Unmute and ask again to hear the readback.";
    return;
  }
  control("mic", "Interrupt");
  review = result.review;
  let confirmation;
  let cursor = 0;
  await call.say(say, async text => {
    const wave = await api("speak", { text, review: result.review }, signal);
    confirmation = wave.headers.get("x-confirm");
    return wave.arrayBuffer();
  }, signal, part => {
    display("speaking", "Speaking");
    const caption = $("caption");
    if (caption.scrollHeight > caption.clientHeight) {
      caption.scrollTop = caption.scrollHeight * cursor / say.length;
    }
    cursor += part.length;
  });
  signal.throwIfAborted();
  if (echo) return confirmation;
  if (!result.review) return listening();
  // Capture from onended, including the round trip to acknowledge playback.
  ticket = api("arm", { dialogue, lease, ticket: confirmation }, signal)
    .then(({ ticket }) => ({ dialogue, lease, ticket }), () => {
      if (!signal.aborted && !spokenAfter) {
        repeat = proposal;
        trouble("I couldn’t start confirmation. Shall I read it again?", interrupt());
      }
      return null;
    });
  display("listening", "Awaiting approval", undefined, "Wait a moment…");
  $("caption").scrollTop = $("caption").scrollHeight;
  activity(pendingTitle, "answer")("Waiting for your confirmation");
  control("mic", "Cancel confirmation");
}

$("mic").onclick = () => {
  if (!session) start();
  else if (review) {
    if (call.hear.recording()) return pause("Nothing recorded.");
    interrupt();
    listening("Cancelled. Nothing recorded.");
  }
  else if (call.hear.finish()) return;
  else if (canInterrupt) { interrupt(); listening("I’m listening."); }
  else pause();
};
$("end").onclick = end;
$("sound").onclick = () => {
  muted = !muted;
  control("sound", muted ? "Unmute replies" : "Mute replies");
  $("sound").querySelector("use").setAttribute("href", muted ? "#i-mute" : "#i-sound");
  if (muted && spokenAfter) return pause("Replies muted.");
  if (muted && (review || ticket || $("stage").dataset.mode === "speaking" || $("state").textContent === "Preparing voice")) {
    interrupt();
    listening();
  }
};
window.addEventListener("pagehide", () => pause());
document.addEventListener("visibilitychange", () => { if (document.hidden && session) pause(); });

async function follow(signal) {
  let after, offline = false;
  while (!signal.aborted) {
    try {
      const data = await api("updates", { after }, signal);
      if (signal.aborted) return;
      after = data.after;
      for (const [title, detail] of data.updates) activity(title, "ask")(detail);
      offline = false;
    } catch (err) {
      if (!offline && !signal.aborted) activity("Waiting for Aeon")(err.message, false);
      offline = true;
    }
    await new Promise(resolve => setTimeout(resolve, offline ? 5000 : 2500));
  }
}

async function loadSettings() {
  config = await api("settings");
  if (config.aeon) $("brand").href = config.aeon;
  for (const key of ["model", "effort"]) {
    $(key).replaceChildren(...config.catalog[key + "s"].map(value => new Option(value, value)));
    $(key).value = config.config[key];
  }
  $("prompt").value = config.config.prompt;
  for (const [key, title] of [["quick","Quick chat"], ["deep","Deeper thinking"]]) {
    const [model, effort] = config[key];
    $(key).replaceChildren(node("b", title), model + " · " + effort);
    $(key).onclick = () => { $("model").value = model; $("effort").value = effort; };
  }
}
$("options").onclick = async () => {
  if (session) pause();
  $("settings").showModal();
  $("settings-error").textContent = "Checking available models…";
  try { await loadSettings(); $("settings-error").textContent = ""; }
  catch (err) { $("settings-error").textContent = err.message; }
};
$("reset").onclick = () => { if (config) $("prompt").value = config.defaultPrompt; };
$("settings").querySelector("form").onsubmit = async event => {
  event.preventDefault();
  const next = { model: $("model").value, effort: $("effort").value, prompt: $("prompt").value };
  try {
    await api("configure", next);
    config.config = next;
    $("settings").close();
  } catch (err) { $("settings-error").textContent = err.message; }
};
document.querySelectorAll(".close").forEach(button => { button.onclick = () => button.closest("dialog").close(); });

const search = $("saved").querySelector("input");
const results = $("results");
let page = 0;
async function library() {
  const current = ++page;
  try {
    const { dialogues } = await api("dialogues", { list: search.value });
    if (page !== current) return;
    results.replaceChildren(...dialogues.map(({ title, keywords, id, at }) => {
      const row = node("button", title);
      row.append(node("small", new Date(at * 1000).toLocaleDateString() + " · " + keywords.join(", ")));
      row.onclick = () => openConversation(id).catch(err => { results.textContent = err.message; });
      return row;
    }));
    if (!dialogues.length) results.textContent = "No saved conversations found.";
  } catch (err) { results.textContent = err.message; }
}
async function openConversation(id) {
  const current = ++page;
  const { turns } = await api("dialogues", { open: id });
  if (current !== page) return;
  const resume = node("button", "Continue this conversation");
  resume.onclick = () => {
    intake = null;
    dialogue = id;
    $("saved").close();
    $("log").replaceChildren();
    for (const turn of turns.filter(t => t.role === "activity")) activity("Earlier activity")(turn.text);
    showLatest();
    start();
  };
  const back = node("button", "← All conversations");
  back.onclick = library;
  const forget = node("button", "Delete conversation");
  forget.onclick = async () => {
    if (!confirm("Delete this conversation from this computer?")) return;
    try {
      await api("dialogues", { forget: id });
      if (dialogue === id) end();
      library();
    } catch (err) { results.textContent = err.message; }
  };
  results.replaceChildren(back, resume, ...turns.filter(t => t.role !== "note").map(t => {
    const p = node("p", t.text);
    p.prepend(node("b", { captain: "You", talk: "Talk", activity: "Activity" }[t.role]));
    return p;
  }), forget);
}
$("library").onclick = () => {
  if (session) pause();
  $("saved").showModal();
  search.value = "";
  library();
};
$("new").onclick = () => { end(); $("saved").close(); start(); };
search.oninput = library;
loadSettings().catch(err => { if (!session) display("idle", "Setup", err.message); });
