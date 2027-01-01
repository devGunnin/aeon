import { shelfUrl, stillPage } from "./still.js";
import { comparison, covers, excerpt, sources, tightest } from "./sources.mjs";
import { waveform } from "./wave.mjs";
import { AudioCall, likelyReads, Intake, unfinished } from "./audio.mjs";

const $ = id => document.getElementById(id);
const node = (tag, text) => {
  const el = document.createElement(tag);
  if (text !== undefined) el.textContent = text;
  return el;
};

const wave = waveform($("wave"));

if (location.hash) {
  if (sessionStorage.getItem("talk") !== location.hash.slice(1)) {
    sessionStorage.removeItem("after");
    sessionStorage.removeItem("sent");
  }
  sessionStorage.setItem("talk", location.hash.slice(1));
  history.replaceState(null, "", location.pathname);
}
const UNREACHABLE = "Can’t reach Talk. Tap Talk in the Aeon chat to open it again.";
async function api(name, body = {}, signal, owner = lease) {
  const audio = body instanceof Int16Array;
  const response = await fetch("/api/" + name, {
    // A cancellation must still arrive if the page is reloaded right after the tap.
    method: "POST", signal, keepalive: !!body?.cancel, body: audio ? body : JSON.stringify(body),
    headers: { ...(owner && { "x-talk-session": owner }), "x-talk": sessionStorage.getItem("talk") || "",
      "Content-Type": audio ? "application/octet-stream" : "application/json" },
  }).catch(err => {
    if (signal?.aborted) throw err;
    throw new DOMException(UNREACHABLE, "NetworkError");
  });
  if (!response.ok) {
    const text = await response.text();
    if (response.status === 409 && owner && owner === lease) {
      pause(text);
      throw new DOMException(text, "AbortError");
    }
    if (response.status === 403 && text.startsWith("Tap Talk")) {
      if (session || canInterrupt) pause();
      display("idle", "Disconnected", "Open Talk again from Aeon Chat.", "You can continue your saved conversation there.");
    }
    let message = text;
    try { message = JSON.parse(text).error; } catch { /* Plain HTTP error */ }
    throw Error(message || UNREACHABLE);
  }
  return name === "speak" || name === "preview" ? response : response.json();
}

const actions = {
  inbox: ["Read Inbox","inbox"], card: ["Read card","inbox"], ask: ["Ask Inbox agent","ask"],
  answer: ["Answer card","answer"], chat: ["Read orchestrator chat","ask"], send: ["Message orchestrator","send"],
  items: ["Read queue"], item: ["Read item"], status: ["Check status"], recall: ["Recall conversations","history"],
  profile: ["Read profile"], vision: ["Read Vision"], preferences: ["Read card preferences"],
  edit_profile: ["Update profile"], edit_vision: ["Update Vision"],
  brief: ["Read overview"], agents: ["Read agents"], usage: ["Check usage"], memory: ["Read memory"],
  directives: ["Read directives"], assets: ["Read files"], settings: ["Read settings"],
  directive: ["Change directive", "answer"], forget: ["Forget memory", "answer"], setting: ["Change setting", "answer"],
};
// What the stage says while a read is under way.
const doing = name => name.replace(/^Message\b/, "Messaging").replace(/^(Read|Check|Ask|Recall)(ed)?\b/, "$1ing")
  .replace(/^(Answer|Update|Change|Forget)\b.*/, "Preparing read-back");

const panel = document.querySelector("aside");
const cards = $("cards");
const board = $("board");
const hold = $("hold");
let generation = 0, selected, holding, choosing;

function tab(name) {
  board.hidden = name !== "now";
  cards.hidden = name !== "inbox";
  $("timeline").hidden = name !== "activity";
  for (const [id, pane] of [["now", "now"], ["inbox", "inbox"], ["expand", "activity"]]) {
    $(id).setAttribute("aria-pressed", String(name === pane));
  }
}
tab("now");

// The second half of a double tap must not press what the first one uncovered.
let shown = 0;
cards.addEventListener("click", event => { if (performance.now() - shown < 350) event.stopPropagation(); }, true);

function label(text) {
  const el = node("small", text);
  el.className = "eyebrow";
  return el;
}

function tile(title, detail, click) {
  const el = node(click ? "button" : "div");
  el.className = "tile";
  el.append(node("b", title));
  if (detail) el.append(node("small", detail));
  if (click) el.onclick = click;
  return el;
}

function openInAeon(path) {
  const link = node("a", "Open in Aeon ↗");
  link.href = config.aeon + "/#/" + path;
  link.target = "_blank";
  link.rel = "noopener";
  return link;
}

// The Now tab draws what Talk last read, from the same data the model was given.
// At rest it shows Aeon as it stands, with no model call.
let home, current, news, hints = [], glanced = 0, dirty = true;

const images = new IntersectionObserver(entries => {
  for (const {target, isIntersecting} of entries) {
    if (!isIntersecting || document.hidden) continue;
    images.unobserve(target);
    target.loadPreview();
  }
});

// Coalesce the strip and panel when both show the same version.
const pendingImages = new Map();
async function preview(image) {
  const key = JSON.stringify(image);
  if (!pendingImages.has(key)) {
    const request = api("preview", image).then(r => r.blob()).finally(() => pendingImages.delete(key));
    pendingImages.set(key, request);
  }
  return pendingImages.get(key);
}

function thumbnail(image) {
  const img = node("img");
  img.alt = image.path;
  img.className = "thumbnail";
  img.loadPreview = async () => {
    try {
      const blob = await preview(image);
      if (!img.isConnected) return;
      const url = URL.createObjectURL(blob);
      img.onload = img.onerror = () => {
        URL.revokeObjectURL(url);
        if (!img.naturalWidth) img.remove();
      };
      img.src = url;
    } catch { img.remove(); } // Missing or changed file. Keep the caption and Aeon link.
  };
  images.observe(img);
  return img;
}

function reset(container, ...children) {
  for (const img of container.querySelectorAll(".thumbnail")) images.unobserve(img);
  container.replaceChildren(...children);
}

const sourcesBar = $("sources");
function question(text, who = "You") {
  $("question").dataset.who = who;
  reset(sourcesBar);
  $("question").textContent = text;
  $("question").scrollTop = 0;
}

function graph(measure) {
  const group = node("div");
  group.className = "comparison";
  for (const {label, value, percent} of comparison(measure)) {
    const text = node("span", label);
    text.append(node("b", value));
    group.append(text);
    if (percent != null) {
      const bar = node("i");
      bar.style.setProperty("--used", percent + "%");
      group.append(bar);
    }
  }
  group.append(node("small", measure.source ? "From " + measure.source : "Card agent · Unverified"));
  return group;
}

function sourceCard(view) {
  const el = node("button");
  el.className = "source";
  el.onclick = () => {
    if ($("decision").hidden) return show(view);
    const details = $("context");
    reset(details, node("b", view.title));
    sections(details, view.sections);
    details.scrollIntoView({block:"nearest"});
  };
  const graphic = node("span");
  graphic.className = "graphic";
  // One small picture stands for the result, so a comparison shows its "after".
  const file = covers(view.sections).at(-1);
  const meter = tightest(view);
  const stats = view.sections.find(p => p.stats)?.stats;
  const measure = view.sections.find(p => p.measure)?.measure;
  if (file || view.cover) graphic.append(thumbnail(view.cover ?? file.image));
  else if (meter) {
    graphic.classList.add("ring");
    if (meter.tone) graphic.dataset.tone = meter.tone;
    graphic.style.setProperty("--used", Math.min(100, Math.max(0, meter.used)) + "%");
    graphic.append(node("b", meter.used + "%"));
  } else if (measure || stats?.every(s => Number.isFinite(s.value))) {
    const values = measure ? comparison(measure).map(m => m.percent) : stats.map(s => s.value);
    const max = Math.max(1, ...values);
    for (const v of values) {
      const bar = node("i");
      bar.style.height = 100 * v / max + "%";
      graphic.append(bar);
    }
  } else {
    const icon = $("indicator").firstElementChild.cloneNode(true);
    icon.firstElementChild.setAttribute("href", "#i-" + (actions[view.tool]?.[1] || "read"));
    graphic.append(icon);
  }
  const body = node("span");
  body.append(node("b", view.title), node("small", excerpt(view)));
  el.append(graphic, body, node("span", "›"));
  return el;
}

function beginSources(signal, text, who) {
  question(text, who);
  return sources(signal, views => {
    reset(sourcesBar, ...views.map(sourceCard));
    // On phones the strip is the preview. Never expand a sheet from a read.
    if (cards.hidden && $("timeline").hidden && current !== views[0]) draw(views[0]);
  }, text);
}

function receiptView(action, result) {
  const id = action.id ?? action.clear;
  const link = {send:"chat", ask:"inbox/" + id, answer:"inbox/" + id,
    edit_profile:"profile", edit_vision:"profile", directive:"directives", forget:"memory", setting:"agents"}[action.tool];
  const answered = action.tool === "answer" && result.ok;
  const choice = action.label || action.agreed || action.question || action.text;
  const sections = [];
  if (choice) sections.push({title: answered ? "Your choice" : undefined, text:choice});
  if (!answered || !choice || result.merge || result.say !== "Answered card " + id + ".") {
    for (const text of new Set([result.say, result.receipt])) {
      if (text && text !== choice) sections.push({text});
    }
  }
  return {tool:action.tool, result:true, answered, id:result.message ?? id, link:result.link || link,
    revision:answered ? action.revision : undefined,
    note:answered ? "Recorded at " + new Date().toLocaleTimeString([], {hour:"2-digit", minute:"2-digit"}) : undefined,
    title:result.message ? "Chat · Message " + result.message :
      answered ? "Card " + id + " · Answer recorded" :
      result.review ? "Read-back" : result.ok === false ? "Check delivery" : result.ok ? "Receipt" : "Not applied",
    sections};
}

function entry(row, link, leading) {
  const act = row.card ? () => { inbox(); selected = row.card; } : row.ask ? () => ask(row.ask) : null;
  const el = tile(row.title, row.detail, act);
  el.classList.add("entry");
  if (row.tone) el.dataset.tone = row.tone;
  if (row.lead) {
    const lead = node("span", row.lead);
    lead.className = "lead";
    el.prepend(lead);
  }
  if (row.meta) {
    const meta = node("small", row.meta);
    meta.className = "meta";
    el.append(meta);
  }
  if (row.image && !leading.includes(row)) el.append(thumbnail(row.image));
  if (row.added + row.removed > 0) {
    const lines = node("i");
    lines.className = "delta";
    lines.style.setProperty("--added", 100 * row.added / (row.added + row.removed) + "%");
    el.append(lines);
  }
  if (row.link && row.link !== link && config?.aeon && !act) el.append(openInAeon(row.link));
  return el;
}

function draw(view = home) {
  if (!view) return;
  current = view;
  const top = node("div");
  top.className = "row";
  if (view !== home) {
    const back = node("button", "‹ Now");
    back.onclick = () => draw();
    top.append(back);
  }
  if (view.link && config?.aeon) top.append(openInAeon(view.link));
  if (selected && view !== home && view.tool !== "answer") {
    const back = node("button", "‹ Card " + selected);
    back.onclick = () => { tab("inbox"); inbox(false, true); };
    top.append(back);
  }
  reset(board, node("h2", view.title));
  if (view.revision != null || typeof view.id === "string") {
    board.append(node("small", [typeof view.id === "string" && view.id,
      view.revision != null && (view.tool === "vision" ? "Version " : "Revision ") + String(view.revision).replace(/^([0-9a-f]{7})[0-9a-f]{33}$/, "$1")].filter(Boolean).join(" · ")));
  }
  if (top.childElementCount) board.prepend(top);
  if (view.note) board.append(node("small", view.note));
  if (view.cover) board.append(thumbnail(view.cover));
  sections(board, view.sections, view.link);
  if (view.answered) {
    const next = node("button", "Next card →");
    next.className = "primary";
    next.onclick = () => inbox(false, false, view.id);
    board.append(next);
  }
  if (!view.sections.length) board.append(node("small", "Nothing here."));
  board.scrollTop = 0;
}

// Resolve the shelf once for this view. Reserve the author's height while it
// loads so a late drawing cannot move a choice under someone's finger.
function drawing({page, title}, shelf, link) {
  const figure = node("figure");
  figure.className = "drawing";
  const caption = node("figcaption", title || "Drawn by an agent");
  const showLink = () => {
    if (link && config?.aeon) caption.append(openInAeon(link));
  };
  if (!shelf) {
    showLink();
    figure.append(caption);
    return figure;
  }
  const place = node("div", "Loading visual…");
  place.style.height = page.height + "px";
  figure.append(place, caption);
  const unavailable = () => { place.textContent = "Visual unavailable"; };
  shelf.then(result => {
    if (!figure.isConnected) return;
    if (!result) {
      place.remove();
      showLink();
      return;
    }
    const {origin, pages} = result;
    const asset = pages.find(file => file.path === page.path);
    const url = shelfUrl(origin, asset?.src);
    if (!url) return unavailable();
    const frame = stillPage(url, caption.textContent, "talk");
    frame.onerror = unavailable;
    place.replaceChildren(frame);
    const zoom = node("button", "Enlarge");
    zoom.onclick = () => {
      const large = figure.classList.toggle("large");
      zoom.textContent = large ? "Fit" : "Enlarge";
      place.scrollLeft = 0;
    };
    caption.append(zoom);
  }).catch(unavailable);
  return figure;
}

function sections(container, parts, link, leading = []) {
  let shelf;
  for (const part of parts) {
    if (part.page) {
      // Without an asset site no drawing can come, so leave no empty space for one.
      if (config?.drawings !== false) {
        // Inbox can open while the initial settings request is still in flight.
        shelf ??= (config ? Promise.resolve() : initialSettings)
          .then(() => config?.drawings === false ? null : api("pages", part.page.item));
      }
      container.append(drawing(part, shelf, link));
      continue;
    }
    if (part.title) container.append(label(part.title));
    if (part.measure) container.append(graph(part.measure));
    if (part.stats) {
      const stats = node("div");
      stats.className = "stats";
      for (const stat of part.stats) {
        const cell = node("div");
        if (stat.tone) cell.dataset.tone = stat.tone;
        if (typeof stat.value !== "number" && !/\d/.test(stat.value)) cell.className = "word";
        cell.append(node("b", String(stat.value)), node("small", stat.label));
        stats.append(cell);
      }
      container.append(stats);
    }
    for (const meter of part.meters || []) {
      const el = node("div");
      el.className = "meter";
      if (meter.tone) el.dataset.tone = meter.tone;
      const bar = node("i");
      bar.style.setProperty("--used", Math.min(100, Math.max(0, meter.used)) + "%");
      el.append(node("b", meter.label), node("span", Math.round(meter.used) + "% used"), bar);
      if (meter.note) el.append(node("small", meter.note));
      container.append(el);
    }
    for (const row of part.rows || []) container.append(entry(row, link, leading));
    if (part.rows?.length === 0) container.append(node("small", "Nothing here."));
    if (part.text) container.append(node("p", part.text));
  }
}

function show(view) {
  tab("now");
  panel.classList.add("open");
  draw(view);
}

function suggest() {
  $("expand").classList.toggle("unread", !!news);
  const list = news ? [news, ...hints.slice(0, 2)] : hints;
  $("chips").replaceChildren(...list.map(hint => {
    const chip = node("button", hint.label ?? hint);
    if (hint.label) chip.className = "news";
    chip.onclick = () => {
      if (hint === news) { news = null; suggest(); }
      ask(hint.ask ?? hint);
    };
    return chip;
  }));
}

// Items the overview lists, by number and title.
function shownItems() {
  return (home?.sections ?? []).flatMap(section => section.rows ?? [])
    .filter(row => row.item).map(row => ({ id: row.item, title: row.title }));
}

async function glance(force) {
  if (document.hidden || (!force && performance.now() - glanced < 10000)) return;
  dirty = false;
  glanced = performance.now();
  const request = glanced;
  try {
    const data = await api("glance");
    if (request !== glanced) return;
    const resting = !current || current === home;
    home = data.view;
    hints = data.chips;
    if (resting) {
      const scroll = board.scrollTop;
      draw();
      board.scrollTop = scroll;
    }
    if (data.view && !$("peek").contains(document.activeElement)) {
      const peek = sourceCard(home);
      peek.classList.add("overview");
      reset($("peek"), peek);
    }
    suggest();
    $("count").textContent = data.waiting;
  } catch (err) { dirty = true; if (!current) board.textContent = err.message; }
}

function cardActions(card, instructions, read, draft) {
  const actions = node("div");
  actions.className = "card-actions";
  const form = node("form");
  const field = node("input");
  actions.snapshot = JSON.stringify(card);
  field.value = draft || "";
  field.placeholder = "Ask the card";
  field.setAttribute("aria-label", "Ask the agent on card " + card.id);
  field.maxLength = 1900;
  field.autocomplete = "off";
  const send = $("compose").querySelector("button").cloneNode(true);
  form.append(field, send);
  form.onsubmit = event => {
    event.preventDefault();
    if (field.value.trim()) ask(field.value, field, card.id);
  };
  const decide = node("button", "Decide ↓");
  decide.className = "primary";
  decide.onclick = () => {
    instructions.scrollIntoView({block: "start"});
    read.focus({preventScroll: true});
  };
  actions.append(form, decide);
  return actions;
}

function showCard(card, focus = true) {
  // News about a different card must not reload the frame or interrupt typing.
  const same = selected === card.id ? cards.querySelector(".card-actions") : null;
  if (same && !focus && same.snapshot === JSON.stringify(card)) return;
  const field = same?.querySelector("input");
  const typing = field && field === document.activeElement;
  if (selected !== card.id) shown = performance.now();
  selected = card.id;
  const back = node("button", "‹ Inbox");
  back.onclick = () => inbox(true);
  const row = node("div");
  row.className = "row";
  row.append(back, node("small", ["Card " + card.id, card.repo, card.kind, card.item && "Item " + card.item].filter(Boolean).join(" · ")));
  reset(cards, row, node("h2", card.title || card.question));
  const evidence = card.evidence || [];
  const illustrated = evidence.find(part => part.page);
  const detail = card.title && card.question !== card.title;
  if (detail && !illustrated) cards.append(node("p", card.question));
  const merge = card.kind === "merge";
  const ordinary = ["direction", "question"].includes(card.kind) && !card.standing;
  if (merge) {
    const pr = card.pr?.match(/\/pull\/(\d+)/)?.[1];
    cards.append(node("small", [pr && "PR " + pr, card.into && "→ " + card.into, card.change].filter(Boolean).join(" ")));
  }
  if (card.revised) cards.append(label("Revised"));
  if (card.backed === false) cards.append(node("small", "No supporting evidence on this card."));
  if (card.unpictured) cards.append(node("small", "Interface changes without a before and after."));
  if (card.notice) cards.append(node("p", card.notice));
  const leading = illustrated ? [] : covers(evidence);
  if (leading.length) {
    const pictures = node("div");
    pictures.className = "pictures";
    for (const {lead, image} of leading) {
      const figure = node("figure");
      if (lead === "Before" || lead === "After") figure.append(label(lead));
      const picture = thumbnail(image);
      if (leading.length === 1) picture.classList.add("cover");
      figure.append(picture);
      pictures.append(figure);
    }
    cards.append(pictures);
  }
  const read = node("button", "Read options");
  read.className = "choice";
  read.onclick = () => select(card);
  const instructions = node("div");
  instructions.className = "row instructions";
  instructions.append(label(ordinary ? "Tap for read-back · Uses your mic" :
    card.standing ? "Choose in Aeon" : "Voice only · Say the card number and choice"), read);
  if (illustrated) {
    const rest = evidence.filter(part => part !== illustrated);
    if (detail) rest.unshift({text: card.question});
    sections(cards, [illustrated, ...rest], "inbox/" + card.id);
    cards.append(cardActions(card, instructions, read, field?.value));
  }
  cards.append(instructions);
  for (const [index, option] of card.options.entries()) {
    const choose = ordinary && ["answer","defer"].includes(option.effect);
    const detail = merge && option.effect === "answer"
      ? option.detail + " · Closes and revokes unused permission." : option.detail;
    const row = tile(option.label, detail, choose ? () => select(card, option.label) : null);
    if (choose) {
      row.dataset.letter = String.fromCharCode(65 + index);
      if (option.label === card.suggest) row.firstChild.append(label("Suggested"));
    }
    cards.append(row);
  }
  if (!illustrated) sections(cards, evidence, undefined, leading);
  if (config?.aeon) cards.append(openInAeon("inbox/" + card.id));
  cards.scrollTop = 0;
  if (focus) back.focus({preventScroll: true});
  // A change to this card must not swallow the rest of a sentence.
  const next = typing && cards.querySelector(".card-actions input");
  if (next) {
    next.focus({preventScroll: true});
    next.setSelectionRange(field.selectionStart, field.selectionEnd);
  }
}

async function inbox(restore = false, refresh = false, after) {
  const request = ++generation;
  const current = selected;
  if (!refresh) {
    if (choosing) $("mic").click();
    tab("inbox");
    panel.classList.add("open");
    reset(cards, "Checking Inbox…");
    selected = null;
  }
  try {
    const data = await api("inbox");
    if (request !== generation) return;
    $("count").textContent = data.cards.length;
    if (cards.hidden || review || (refresh && choosing)) return;
    if (after != null) {
      const next = data.cards.find(card => card.id !== after);
      if (next) return showCard(next);
    }
    const active = data.cards.find(card => card.id === selected);
    if (active) return showCard(active, false);
    selected = null;
    reset(cards, node("h2", data.cards.length ? "Waiting for you" : "Inbox is clear"));
    for (const card of data.cards) {
      const button = tile(card.title || card.question, card.notice || card.change, () => showCard(card));
      button.prepend(label([card.kind, "Card " + card.id, card.repo].filter(Boolean).join(" · ")));
      cards.append(button);
      if (restore && card.id === current) button.focus();
    }
    if (!restore) cards.scrollTop = 0;
  } catch (err) {
    if (request === generation) cards.textContent = err.message;
  }
}

$("inbox").onclick = () => inbox();
$("now").onclick = () => {
  if (choosing) $("mic").click();
  if (!board.hidden && panel.classList.contains("open")) draw();
  show(current);
  glance();
};
$("expand").onclick = () => {
  if (choosing) $("mic").click();
  news = null;
  suggest();
  tab("activity");
  panel.classList.add("open");
  $("timeline").scrollTop = $("timeline").scrollHeight;
};
$("collapse").onclick = () => {
  if (choosing) $("mic").click();
  panel.classList.remove("open");
  $(!board.hidden ? "now" : cards.hidden ? "expand" : "inbox").focus();
};
document.addEventListener("keydown", e => {
  if (e.key !== "Escape" || document.querySelector("dialog[open]")) return;
  if (review) $("cancel").click();
  else if (choosing) $("mic").click();
  else if (!cards.hidden && selected) inbox(true);
  else if (!board.hidden && current !== home) draw();
  else $("collapse").click();
});

async function select(card, label) {
  if (review || choosing) return;
  if ((session && !call.ready) || call?.hear.recording() || intake?.depth) {
    caption(call?.ready ? "Finish speaking or tap the mic, then choose." : "Still connecting. Try again in a moment.");
    return;
  }
  if (sending) {
    caption("Waiting for the previous receipt. Try again in a moment.");
    return;
  }
  if (muted) {
    $("hint").textContent = "Unmute replies to hear a read-back.";
    caption($("hint").textContent);
    return;
  }
  const signal = interrupt();
  choosing = signal;
  repeat = proposal = null;
  try {
    if (!session) await start();
    signal.throwIfAborted();
    if (!call?.ready || muted) return;
    display("thinking", "Checking card", card.title || card.question, "Tap to cancel");
    control("mic", "Interrupt");
    if (!dialogue) {
      const created = await api("dialogues", "new", signal);
      signal.throwIfAborted();
      remember(intake.dialogue = created.id);
    }
    intake.focus = null;
    const add = beginSources(signal, card.question, "Card " + card.id);
    if (label === undefined) {
      const action = {tool: "card", id: card.id, aloud: true};
      const result = await api("tool", {dialogue, lease, action}, signal);
      signal.throwIfAborted();
      activity("Read card " + card.id, "inbox")(result.receipt, result.ok);
      if (!result.say) throw Error(result.receipt);
      if (result.card && result.revision !== card.revision) showCard(result.card, false);
      add(result.view);
      const reading = {id: card.id, revision: result.revision};
      intake.focus = reading;
      choosing = false;
      await reply(result, signal);
      reading.complete = !signal.aborted;
      return;
    }
    const result = await api("select", {dialogue, lease, id: card.id, revision: card.revision, label}, signal);
    signal.throwIfAborted();
    proposal = {tool: "answer", id: card.id, revision: card.revision, label};
    add(receiptView(proposal, result));
    pendingTitle = "Answer card " + card.id;
    activity(pendingTitle, "answer")(result.receipt);
    choosing = false;
    await reply(result, signal);
  } catch (err) {
    if (!signal.aborted) {
      interrupt();
      listening(explain(err));
      choosing = false;
      inbox();
    }
  } finally {
    if (choosing === signal) choosing = false;
  }
}

function showReview({merge, ordinary, answer, say}) {
  if ($("decision").hidden) wasOpen = panel.classList.contains("open");
  panel.classList.add("open");
  $("decision").hidden = false;
  const scope = $("scope");
  if (merge) {
    scope.replaceChildren(label("Voice only · Card " + merge.id),
      node("h2", "Authorize " + merge.target + "?"), node("p", merge.title),
      tile(merge.repo + " · Item " + merge.item + " → " + merge.into,
        [merge.choice, merge.commits + (merge.commits === 1 ? " commit" : " commits"), merge.change].filter(Boolean).join(" · ") +
        "\nOnly this revision. Review and checks unverified."),
      label("Say after the read-back"));
    const challenge = tile("Confirm merge " + merge.target);
    challenge.firstChild.append(" ", node("strong", merge.challenge));
    const full = node("details");
    full.append(node("summary", "Full read-back"), node("p", say));
    scope.append(challenge, full);
  } else if (ordinary && answer) {
    const choice = tile(answer.label, answer.detail);
    if (answer.index != null) choice.dataset.letter = String.fromCharCode(65 + answer.index);
    scope.replaceChildren(label("Close card " + answer.id), node("h2", answer.question), choice);
  } else {
    scope.replaceChildren(label(ordinary ? "Read-back" : "Voice only · Read-back"),
      node("p", say));
  }
  $("cancel").textContent = proposal?.tool === "answer" ? "Cancel · Keep open" : "Cancel";
  reset($("context"));
  $("decision").scrollTop = 0;
  $("cancel").focus({preventScroll: true});
}

function clearReview() {
  holding = null;
  hold.hidden = true;
  hold.classList.remove("pressed");
  if (!$("decision").hidden) {
    $("decision").hidden = true;
    shown = performance.now();
    if (!wasOpen) panel.classList.remove("open");
    else if (!cards.hidden) $("inbox").focus({preventScroll: true});
  }
}

$("cancel").onclick = () => $("mic").click();

function beginHold(event) {
  if (!event.isTrusted || holding || !review || !ticket || muted || hold.hidden || document.hidden) return;
  if (event.type === "pointerdown") {
    if (!event.isPrimary || event.button !== 0) return;
    hold.setPointerCapture(event.pointerId);
  } else if (event.repeat || ![" ", "Enter"].includes(event.key)) return;
  event.preventDefault();
  holding = event.pointerId ?? event.key;
  const armed = ticket;
  ticket = null;
  call.hear.discard();
  decide(null, "hold", armed, work.signal);
}

function releaseHold(event) {
  if (holding != null && (!event || holding === (event.pointerId ?? event.key))) $("cancel").click();
}
hold.onpointerdown = hold.onkeydown = beginHold;
hold.onlostpointercapture = hold.onpointercancel = hold.onpointerup = releaseHold;
window.addEventListener("keyup", releaseHold);
// The button hides under the finger. Without this, lifting it taps the card below.
hold.ontouchstart = hold.oncontextmenu = event => event.preventDefault();
hold.onpointermove = event => {
  if (event.pointerId !== holding) return;
  const bounds = hold.getBoundingClientRect();
  if (event.clientX < bounds.left || event.clientX > bounds.right ||
      event.clientY < bounds.top || event.clientY > bounds.bottom) releaseHold(event);
};
hold.onblur = () => releaseHold();
window.addEventListener("blur", () => releaseHold());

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
  $("timeline").scrollTop = $("timeline").scrollHeight;
  return (text, ok = true, view) => {
    row.className = ok ? "event done" : "event failed";
    detail.textContent = text;
    if (view) {
      const open = node("button", "View source ›");
      open.onclick = () => show(view);
      body.append(open);
    }
  };
}

let config, session, call, work, dialogue, ticket, pendingTitle, spokenAfter, sending;
let intake, lease, review, proposal, repeat;
let canInterrupt = false;
let wasOpen = false;
let playback, interrupted;
let prompting = false;
let muted = false;
let resumeId = Number(localStorage.getItem("conversation"));

function remember(id) {
  if (id == null && Number(localStorage.getItem("conversation")) === dialogue) localStorage.removeItem("conversation");
  if (id != null && id !== dialogue) localStorage.setItem("conversation", id);
  dialogue = id;
  resumeId = null;
  $("resume").hidden = true;
}

function scrollHint() {
  const el = $("caption");
  el.classList.toggle("more", el.scrollHeight > el.clientHeight + el.scrollTop + 1);
}
new ResizeObserver(scrollHint).observe($("caption"));
$("caption").onscroll = scrollHint;

function caption(words) {
  delete $("stage").dataset.draft;
  $("caption").textContent = words;
  $("caption").classList.toggle("long", words.length > 90);
  $("caption").scrollTop = 0;
  requestAnimationFrame(scrollHint);
}

function display(mode, state, words, hint) {
  $("caption").setAttribute("aria-live", session && !muted ? "off" : "polite");
  $("stage").dataset.mode = mode;
  wave.state(mode);
  $("indicator").querySelector("use").setAttribute("href", mode === "speaking" ? "#i-wave" : "#i-mic");
  $("state").textContent = state;
  if (words !== undefined) {
    $("fallback").replaceChildren();
    caption(words);
  }
  if (hint !== undefined) $("hint").textContent = hint;
}

// The open request stays readable while it grows, is recognized and is thought about.
function draft(more) {
  const text = (intake?.parts ?? []).map(part => part.text).join(" ");
  $("fallback").replaceChildren();
  caption(text ? text + (more ? " …" : "") : "…");
  $("stage").dataset.draft = "";
  $("caption").scrollTop = $("caption").scrollHeight;
}

function control(id, label) {
  if (id === "mic") {
    canInterrupt = label === "Interrupt";
    const icon = label === "Pause microphone" ? "pause" : /^(Start|Resume)/.test(label) ? "mic" : "stop";
    $("mic").querySelector("use").setAttribute("href", "#i-" + icon);
  }
  $(id).title = label;
  $(id).setAttribute("aria-label", label);
}
// Speech and repairs can continue the open request. An explicit stop drops it.
function interrupt(join) {
  if (!join && intake && (intake.parts.length || intake.depth || sending)) intake.discard();
  playback = interrupted = null;
  if (review) api("cancel", review).catch(() => {});
  clearReview();
  choosing = false;
  review = null;
  if (call) call.guard = null;
  work?.abort();
  work = new AbortController();
  ticket = null;
  spokenAfter = null;
  return work.signal;
}

function listening(words) {
  if (!call?.ready) {
    display("idle", "Ready", words, "Tap the mic to talk, or type");
    return control("mic", dialogue ? "Resume talking" : "Start talking");
  }
  display("listening", "Listening", words, ticket ? "Waiting for your confirmation" : "Speak anytime · Tap the mic to pause");
  control("mic", "Pause microphone");
}

// Leaving the page, a lost microphone and the pause button end the call, not the request.
// The phrase being spoken is saved as far as it got, and what was heard stays on this page
// until the Captain continues or drops it. Speech that was becoming an approval is
// discarded with its read-back.
function pause(message) {
  const answer = playback?.say ?? interrupted?.say;
  if (call?.hear.recording() && !call.hear.finish("pause")) call.hear.discard();
  const hint = message ?? "Kept on this page · Tap the mic to continue";
  message ??= answer || "Tap the mic to continue.";
  if (review) message += " Confirmation cancelled. Ask for a new readback.";
  interrupt(true);
  repeat = proposal = null;
  session?.abort();
  call = session = lease = null;
  display("idle", "Paused", message, "Tap the mic to resume");
  control("mic", "Resume talking");
  parked(hint);
}

// What a paused call still holds, with the two ways on. A save still landing joins it.
function parked(hint) {
  if (session || !intake?.open) return;
  draft(intake.saving > 0);
  const go = node("button", "Continue"), drop = node("button", "Drop it");
  go.onclick = () => $("mic").click();
  drop.onclick = () => { intake.discard(); listening("Dropped. Nothing was sent."); };
  $("fallback").append(go, drop);
  if (hint) $("hint").textContent = hint;
}

function end() {
  question("");
  selected = null;
  tab("now");
  panel.classList.remove("open");
  const partial = call?.hear.recording();
  const saving = intake?.depth;
  // Ending is a stop. The phrase being spoken and the open request go with it.
  call?.hear.discard();
  intake?.discard();
  pause();
  display("idle", "Ready", partial ? "Last phrase cut short. Earlier turns are in history." :
    saving ? "Finishing transcription. Check saved conversations." : dialogue ? "Conversation saved." : "Tap the mic to start talking.", "Tap the mic for a new conversation");
  control("mic", "Start talking");
  remember(null);
  intake = null;
}

async function prepareVoice(signal) {
  let timer;
  const progress = async () => {
    try {
      const {done, total} = await api("progress", {}, signal);
      if (timer && !signal.aborted && total) {
        caption("Downloading voice\n" + Math.floor(done / 1e6) + " of " + Math.ceil(total / 1e6) + " MB");
      }
    } catch { /* The preparation request reports setup errors. */ }
    if (timer && !signal.aborted) timer = setTimeout(progress, 1000);
  };
  timer = setTimeout(progress, 1000);
  try { await api("prepare", {}, signal); }
  finally { clearTimeout(timer); timer = null; }
}

function explain(err) {
  if (err.name === "NotAllowedError") return "Allow microphone access in your browser, then tap to try again.";
  if (err.name === "NotFoundError") return "I can’t find a microphone. Connect one and tap to try again.";
  if (err.name === "NotReadableError") return "The microphone is busy. Close other calls and tap to try again.";
  const message = err.message;
  if (intake?.parts.length && /generation timed out|superseded|Claude returned|I couldn't work that out|No reply\./.test(message)) {
    return "I couldn’t answer. I kept your request. Just say “try again” or add a correction.";
  }
  if (/generation timed out/.test(message)) return "That took too long. Try asking again.";
  if (/superseded/.test(message)) return "Another question interrupted this one. Please ask again.";
  if (/Local speech:/.test(message)) return "Voice setup failed. Check Activity for details and tap the mic to retry.";
  if (/Claude returned/.test(message)) return "Claude couldn’t answer. Please try again.";
  if (/Cannot reach Aeon|https?:\/\//.test(message)) return "I couldn’t reach Aeon. Check the connection and try again.";
  return message.split(": ")[0];
}

async function start() {
  session = new AbortController();
  const { signal } = session;
  try {
    intake ??= new Intake(api, dialogue);
    call = new AudioCall(speechStart, speechEnd, level => wave.sample(level, call), pause, () => ticket,
      confirming => confirming ? stopConfirmation(call, "Audio skipped.") : intake.miss("Audio skipped during speech."), () => {
      if (ticket) display("listening", "Awaiting approval", undefined, "Speak now · Say cancel to leave it open");
    });
    display("thinking", "Connecting", "Allow microphone access to talk.", "Audio only · Tap the mic to cancel");
    control("mic", "Cancel connection");
    await call.open(signal);
    signal.throwIfAborted();
    if (!config) await loadSettings();
    signal.throwIfAborted();
    stayAwake(signal);
    display("thinking", "Starting voice", "Wait for Listening before speaking.", "First use downloads the voice files · Tap to pause");
    await prepareVoice(signal);
    signal.throwIfAborted();
    intake.focus = null;

    const active = await api("session", {}, signal);
    signal.throwIfAborted();
    lease = active.lease;
    call.ready = true;
    listening(call.early ? "I’m listening now. Please repeat anything you said during setup." : "I’m listening, Captain.");
    // Back with words still open: show them, leave room to go on, then answer.
    if (intake.open) turn(intake, interrupt(true), "resume", lane => lane.tail);
    glance();
  } catch (err) {
    if (!signal.aborted) {
      activity("Starting voice")(err.message, false);
      pause(explain(err));
    }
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
  // Keep the answer and sources until we know this was speech. Never resume
  // a confirmation or a read-back after an interruption.
  const prior = playback ?? interrupted ?? (!review && !canInterrupt && {say:$("caption").textContent});
  if (confirmation) { ticket = null; hold.hidden = true; }
  else { interrupt(true); interrupted = prior || {}; }
  spokenAfter = confirmation;
  // Have the voice, hearing and model ready by the time this sentence ends.
  api("prepare", {}, session.signal).catch(() => {});
  display("listening", confirmation ? "Confirming" : "Listening", confirmation ? "…" : undefined,
    confirmation ? "Tap the mic to cancel" : "Pause or tap the mic to finish");
  if (!confirmation) draft(true);
  control("mic", confirmation ? "Cancel confirmation" : "Finish speaking");
}

function speechEnd(pcm, reason) {
  const { signal } = work;
  const confirmation = muted ? null : spokenAfter;
  return turn(intake, signal, reason, async lane => {
    if (reason !== "chunk") {
      display("thinking", "Transcribing", undefined, "On your Aeon computer");
      control("mic", "Interrupt");
    }
    if (confirmation) {
      await decide(pcm, reason, confirmation, signal);
      return false;
    }
    let heard;
    try { heard = await lane.enqueue(pcm, lease, reason); }
    finally { if (signal.aborted && lane === intake) parked(); }
    if (!signal.aborted && !heard.text && pcm.length > 2 * 16000) {
      const note = node("small", "Didn’t catch that");
      $("indicator").append(note);
      signal.addEventListener("abort", () => note.remove(), {once:true});
      setTimeout(() => note.remove(), 3500);
    }
  });
}

// A typed or tapped question takes the same path as a spoken one. It is answered
// aloud while a call is open and on screen otherwise. It can never approve anything:
// the server drops any waiting read-back when typed words arrive.
async function ask(text, field, cardId) {
  text = text.trim();
  if (!text || choosing || holding != null) return;
  if (session && !call?.ready) return caption("Still connecting. Try again in a moment.");
  if (call?.hear.recording() || intake?.speech) return caption("Finish speaking, then type or tap.");
  if (sending) return caption("Waiting for the previous receipt. Try again in a moment.");
  if (cardId && intake?.missing) return caption("Finish the interrupted request before asking the card.");
  if (field) {
    field.value = "";
    if (matchMedia("(pointer: coarse)").matches) field.blur();
  }
  // Typing a repair after an upload failed must keep the heard words and
  // their gap together. A normal typed replacement still starts fresh.
  const signal = interrupt(field && intake?.missing);
  repeat = proposal = null;
  intake ??= new Intake(api, dialogue);
  question("");
  display("thinking", "Thinking", text, call?.ready ? "Speak to interrupt" : "Tap the mic to stop");
  control("mic", "Interrupt");
  await turn(intake, signal, "typed", async lane => {
    if (!config) await loadSettings();
    signal.throwIfAborted();
    // The save outlives an empty interruption, and a tap leaves it out of the request.
    // Words that could not be saved go back where they were typed.
    const parts = lane.parts;
    const words = cardId ? "Ask the agent on card " + cardId + ": " + text : text;
    await lane.enqueue(words, lease).catch(err => {
      if (field && !field.value && lane === intake && parts === lane.parts) field.value = text;
      throw err;
    });
  }, cardId && {tool: "ask", id: cardId, question: text});
  glance();
}

async function turn(lane, signal, reason, before, cardQuestion) {
  const ended = performance.now();
  let sendDeadline;
  try {
    if (await before(lane) === false) return;
    signal.throwIfAborted();
    remember(lane.dialogue);
    if (reason === "chunk") return;
    // A send this sound talked over still finishes. Its refusal reopens the request.
    if (!lane.parts.length) await sending?.catch(() => {});
    signal.throwIfAborted();
    const prior = interrupted;
    interrupted = null;
    // A cough after an error isn't a request to retry the failed command.
    if (!lane.parts.length || lane.notice?.after_turn === lane.parts.at(-1).id) {
      if (prior?.remaining) return await reply(prior, signal);
      return listening(prior?.say || "I’m listening.");
    }
    const pending = lane.parts.map(part => part.text).join(" ");
    // Also a typed request resumed after an empty interruption.
    const typed = lane.parts.every(part => part.typed);
    // Start recognition at 600 ms. Count that work towards the continuation
    // grace period, especially on a slow uplink. A trailing “um” means the
    // Captain is still thinking, so wait quietly instead of prompting.
    const grace = reason === "resume" ? 4000 : typed || reason === "finish" ? 0 : unfinished(pending) ? 4000 : 500;
    if (grace - (performance.now() - ended) > 0) {
      display("listening", "Listening", undefined, "Go on, or pause for a reply");
      draft();
      await new Promise(resolve => setTimeout(resolve, grace - (performance.now() - ended)));
      signal.throwIfAborted();
    }
    const add = beginSources(signal, pending);
    display("thinking", "Thinking", undefined, call?.ready ? "Speak to interrupt" : "Tap the mic to stop");
    draft();
    control("mic", "Interrupt");
    // An interrupted send still runs. Let its receipt reach history before
    // asking the model whether the preceding request still needs to be sent.
    await sending?.catch(() => {});
    signal.throwIfAborted();
    // A refused send can restore earlier speech while we wait for its receipt.
    const parts = lane.parts.slice();
    const text = parts.map(part => part.text).join(" ");
    const heard = parts.at(-1);
    const ids = parts.map(part => part.id);
    if (text !== pending) { question(text); draft(); }
    const observations = lane.observations();
    const focus = lane.focus;
    lane.focus = null;
    const revisions = new Map();
    if (focus?.complete) revisions.set(focus.id, focus.revision);
    // Only the server knows whether a failed call is safe to correct. A lost
    // response can mean Aeon already has the message, so end the turn on error.
    const run = async action => {
      const [name, symbol] = Object.hasOwn(actions, action.tool) ? actions[action.tool] : ["Read Aeon"];
      const title = name + (action.id ? " " + action.id : action.repo ? " · " + action.repo : "");
      const complete = activity(title, symbol);
      if ($("stage").dataset.mode === "thinking") $("state").textContent = doing(name);
      if (action.tool === "answer" && revisions.has(action.id)) {
        action.revision = revisions.get(action.id);
      }
      const immediate = action.tool === "send" || action.tool === "ask";
      // Allow 8 seconds for Aeon and up to 4 to look for an unconfirmed send in Chat.
      if (immediate) sendDeadline = AbortSignal.timeout(15000);
      const request_id = immediate ? crypto.randomUUID() : undefined;
      // Naming the parts lets Talk keep this request in view once it is answered or sent.
      const request = api("tool", { dialogue, action, request_id, parts: ids, lease: muted ? undefined : lease || undefined }, sendDeadline ?? signal);
      if (immediate) { lane.parts = []; sending = request; }
      const open = lane.parts;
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
      const view = tool.view ?? (tool.say ? receiptView(action, tool) : null);
      complete(tool.receipt, tool.ok, view);
      if (tool.message) sessionStorage.setItem("sent", tool.message);
      // Refused before dispatch, so the request is still open, also for speech that
      // came meanwhile. Only a stop replaces the array, and then it stays dropped.
      if (immediate && tool.observation && lane.parts === open) { open.unshift(...parts); parked(); }
      if (immediate) owe(tool, signal);
      signal.throwIfAborted();
      if ($("stage").dataset.mode === "thinking") $("state").textContent = "Thinking";
      // Show what was read before the answer is ready to be spoken.
      add(view);
      if (tool.card && !tool.say) {
        ++generation;
        tab("inbox");
        showCard(tool.card, false);
      }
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
    // An explicit card question goes verbatim to that card through the same
    // receipt path as a spoken ask. It is never an answer or an approval.
    if (cardQuestion) {
      const result = await run(cardQuestion);
      if (!result.say) return await trouble(result.receipt, signal);
      return await reply(result, signal);
    }
    // A retry only prepares another readback against the current card.
    // Its previous ticket, words and challenge cannot be reused.
    const again = /^(?:yes[, ]+)?(?:repeat|read it again|try again)[.!]?$/i.test(text.trim());
    const previous = repeat ?? (again && proposal);
    repeat = proposal = null;
    if (!lane.missing && previous && (again || /^yes[.!]?$/i.test(text.trim()))) {
      lane.parts = [];
      const fresh = await run(previous);
      if (!fresh.say) return await trouble("I couldn’t prepare that again. Shall I check the current details?", signal);
      return await reply(fresh, signal);
    }
    const reads = likelyReads(text, focus, shownItems());
    const fetched = await Promise.all(reads.map(run));
    signal.throwIfAborted();
    if (fetched[0]?.say) {
      lane.parts = [];
      if (fetched[0].card) {
        ++generation;
        tab("inbox");
        showCard(fetched[0].card, false);
      }
      const reading = { id: reads[0].id, revision: fetched[0].revision };
      lane.focus = reading;
      await reply(fetched[0], signal);
      // Muted readouts are shown in full. Barge-in aborts playback and
      // leaves complete unset, so an ordinal will replay the current list.
      reading.complete = !signal.aborted;
      return;
    }
    for (let turn = 0; turn < 8; turn++) {
      const slow = setTimeout(() => {
        if (!signal.aborted) $("state").textContent = "Still thinking · Tap to stop";
      }, 10000);
      const result = await api("think", { dialogue, turn: heard.id, parts: ids, observations, last: turn === 7 }, signal)
        .finally(() => clearTimeout(slow));
      signal.throwIfAborted();
      if (result.recalled && !turn) activity("Recalled earlier conversations", "history")(result.recalled.join(" · "));
      if (result.say) {
        lane.parts = [];
        lane.missing = lane.lost = lane.notice = undefined;
        return await reply(result, signal);
      }
      const tool = await run(result.action);
      if (tool.say) { lane.parts = []; return await reply(tool, signal); }
    }
    await trouble("There’s more to check. What should I focus on?", signal);
  } catch (err) {
    // The browser can time out even after Aeon has received the message.
    const message = sendDeadline ? "I couldn’t confirm delivery. Check Aeon before retrying." : explain(err);
    if (!signal.aborted) {
      if (review) {
        repeat = proposal;
        return await trouble("I couldn’t finish the readback. Shall I try again?", interrupt());
      }
      // The words heard so far stay in the request, so “try again” is enough.
      // A send has already left it and is never repeated.
      if (message !== err.message) activity("Talk")(err.message, false);
      await trouble(message === UNREACHABLE && lane.missing
        ? "I lost the connection. Please add just the missing part when it’s back." : message, signal);
    }
  }
}

// A sound that cut off a write must not swallow its receipt. If the sound held no
// words the receipt is spoken after it. Words start a question that already knows it.
function owe(result, signal) {
  if (signal.aborted && interrupted && !interrupted.say && result.say) interrupted.say = interrupted.remaining = result.say;
}

// Say what went wrong, as the Captain may only be listening. Details stay on screen.
async function trouble(message, signal) {
  intake.told(message.split(": ")[0]);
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
  const decision = proposal;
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
    const stop = () => stopConfirmation(audio, "Stopped.");
    if (reason === "hold") audio.whileHeld(stop);
    else audio.guard = level => { if (level >= .013) stop(); };
    const key = await armed;
    signal.throwIfAborted();
    if (!key) throw Error(again);
    let result;
    if (reason === "hold") {
      result = await api("hold", key, signal);
      // Fill the button over the actual wait, so a full bar means it is done.
      hold.classList.add("pressed");
      await new Promise(resolve => setTimeout(resolve, 1250));
      if (holding == null || document.hidden || performance.now() - audio.last > 500) throw Error(again);
    } else {
      result = await api("confirm?" + new URLSearchParams(key), pcm, signal);
    }
    signal.throwIfAborted();
    let receipt = result.ticket;
    if (result.review) {
      receipt = await reply(result, signal, true);
      display("listening", "Say stop to cancel", result.say, "Listening before authorization");
      await audio.quiet(signal);
    }
    signal.throwIfAborted();
    clearReview();
    if (!receipt) {
      if (result.retry) repeat = proposal;
      complete(result.say || again);
      audio.guard = spokenAfter = review = null;
      return await trouble(result.say || again, signal);
    }
    audio.guard = spokenAfter = review = null;
    display("thinking", "Recording decision", undefined, "Check activity for the receipt");
    proposal = null;
    dispatch = sending = api("commit", { dialogue, lease, ticket: receipt }, AbortSignal.timeout(15000));
    received = await dispatch;
    owe(received, signal);
    const view = receiptView(decision, received);
    complete(received.receipt, received.ok, view);
    if (!signal.aborted) {
      reset(sourcesBar, sourceCard(view));
      show(view);
    }
    if (!signal.aborted && received.ok) selected = null;
    if (!document.hidden) glance(true);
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
  const silent = muted || !call?.ready;
  // Card readouts ask a question, then end with the options or suggestion.
  if (intake) intake.asked = !!result.card || /\?\W*$/.test(say);
  if (silent && result.review) {
    api("cancel", result.review).catch(() => {});
    reset(sourcesBar);
    listening("Nothing changed. Turn on voice and ask again to hear the read-back.");
    return;
  }
  if (silent) listening(say);
  else display("thinking", "Preparing voice", say, "Speak to interrupt");
  if (link && config.aeon) {
    const open = node("a", "Open in Aeon ↗");
    open.href = config.aeon + "/#/" + link;
    open.target = "_blank";
    open.rel = "noopener";
    $("fallback").append(open);
  }
  if (silent) return;
  control("mic", "Interrupt");
  review = result.review;
  if (review && !echo) showReview(result);
  let confirmation;
  const remaining = result.remaining ?? say;
  if (!review && !prompting) playback = {say, remaining};
  await call.say(remaining, async text => {
    const wave = await api("speak", { text, review: result.review }, signal);
    confirmation = wave.headers.get("x-confirm");
    return wave.arrayBuffer();
  }, signal, (part, offset) => {
    if (playback) playback.remaining = remaining.slice(offset);
    display("speaking", echo ? "Say stop to cancel" : review ? "Reading back" : "Speaking");
    caption(part.trim());
  }, result.remaining != null);
  signal.throwIfAborted();
  if (echo) return confirmation;
  if (!result.review) { playback = null; caption(say); return listening(); }
  // Capture from onended, including the round trip to acknowledge playback.
  ticket = api("arm", { dialogue, lease, ticket: confirmation }, signal)
    .then(({ ticket: key }) => {
      if (!signal.aborted && ticket && result.ordinary && !muted) {
        hold.hidden = false;
        hold.scrollIntoView({block: "nearest"});
      }
      return { dialogue, lease, ticket: key };
    }, () => {
      if (!signal.aborted && !spokenAfter) {
        repeat = proposal;
        trouble("I couldn’t start confirmation. Shall I read it again?", interrupt());
      }
      return null;
    });
  const prompt = result.merge ? "Say the full phrase to authorize " + result.merge.target + "." :
    result.ordinary ? "Say “approve” or hold to approve." : "Say “approve” to confirm.";
  display("listening", "Awaiting approval", prompt + " Say “cancel” to stop.", "Wait a moment…");
  activity(pendingTitle, "answer")("Waiting for your confirmation");
  control("mic", "Cancel confirmation");
}

$("mic").onclick = () => {
  if (!session && canInterrupt) { intake.discard(); interrupt(); listening("Stopped."); }
  else if (!session) start();
  else if (review) {
    if (call.hear.recording()) return pause("Nothing recorded.");
    interrupt();
    listening("Cancelled. Nothing recorded.");
  }
  else if (call.hear.finish()) return;
  else if (canInterrupt) {
    // A tap cancels pending speech. Speaking over Talk still continues it.
    interrupt();
    listening("I’m listening.");
  }
  else pause();
};
$("end").onclick = () => { end(); news = null; draw(); suggest(); };
$("compose").onsubmit = event => {
  event.preventDefault();
  ask($("typed").value, $("typed"));
};
$("sound").onclick = () => {
  muted = !muted;
  control("sound", muted ? "Unmute replies" : "Mute replies");
  $("sound").querySelector("use").setAttribute("href", muted ? "#i-mute" : "#i-sound");
  if (muted && spokenAfter) return pause("Replies muted.");
  if (muted && choosing && call?.ready) { interrupt(); listening("Replies muted."); return; }
  if (muted && (review || ticket || $("stage").dataset.mode === "speaking" || $("state").textContent === "Preparing voice")) {
    const message = review ? "Confirmation cancelled. Unmute and ask again." : playback?.say;
    // Muting ends the voice, not a sentence Talk asked the Captain to finish.
    interrupt(true);
    listening(message);
  }
};
window.addEventListener("pagehide", () => pause());
document.addEventListener("visibilitychange", () => { if (document.hidden && session) pause(); });

// Runs while the page is open, so news reaches the screen before the mic is on.
// It only ever shows a chip. Talk does not start speaking by itself.
async function follow() {
  const cursor = sessionStorage.getItem("after");
  let after = cursor == null ? undefined : Number(cursor), offline;
  for (;;) {
    if (!document.hidden) try {
      const data = await api("updates", { after });
      if (document.hidden) continue;
      if (data.cardsChanged && after != null && !cards.hidden && !review && !choosing) inbox(false, true);
      after = data.after;
      sessionStorage.setItem("after", after);
      for (const [title, detail, id] of data.updates) {
        const sent = Number(sessionStorage.getItem("sent"));
        const context = sent && id > sent ? " · Earlier send " + sent : "";
        if (context) sessionStorage.removeItem("sent");
        const heading = id ? title + " · Chat " + id + context : title;
        activity(heading, "ask")(detail, true, {title:heading, link:id ? "chat" : "inbox", sections:[{text:detail}]});
      }
      const latest = data.updates.at(-1)?.[0];
      if (latest) {
        const card = latest.match(/^Card (\d+)/)?.[1];
        news = { label: latest, ask: card ? "What’s new on card " + card + "?" : "What did the orchestrator just say?" };
        suggest();
      }
      dirty ||= data.changed;
      if (dirty) glance();
      if (offline) {
        offline("Reconnected.");
        offline = null;
        $("connection").hidden = true;
      }
    } catch (err) {
      if (err.name === "AbortError") continue;
      if (err.name === "NetworkError" && $("connection").hidden) {
        const status = $("connection");
        status.replaceChildren("Reconnecting… If Aeon restarted, open Talk again from Chat. ");
        if (config?.aeon) status.append(openInAeon("chat"));
        status.hidden = false;
      }
      offline ??= activity("Talk connection");
      offline(err.name === "NetworkError" ? "Connection lost. Retrying…" : err.message, false);
    }
    await new Promise(resolve => setTimeout(resolve, offline || !session ? 5000 : 2500));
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
  if (session || canInterrupt) pause();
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
  if (!turns.length) {
    if (id === resumeId) {
      $("resume").hidden = true;
      localStorage.removeItem("conversation");
      resumeId = null;
    }
    return library();
  }
  const resume = node("button", "Continue this conversation");
  resume.onclick = () => {
    if (intake?.dialogue !== id) intake = null;
    question("");
    draw();
    remember(id);
    $("saved").close();
    $("log").replaceChildren();
    for (const turn of turns.filter(t => t.role === "activity")) activity("Earlier activity")(turn.text);
    start();
  };
  const back = node("button", "← All conversations");
  back.onclick = library;
  const forget = node("button", "Delete conversation");
  forget.onclick = async () => {
    if (!confirm("Delete this conversation from your Aeon computer?")) return;
    try {
      await api("dialogues", { forget: id });
      if (dialogue === id || resumeId === id) {
        localStorage.removeItem("conversation");
        end();
      }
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
  if (session || canInterrupt) pause();
  $("saved").showModal();
  search.value = "";
  library();
};
$("new").onclick = () => { end(); $("saved").close(); start(); };
search.oninput = library;
$("resume").onclick = () => {
  $("saved").showModal();
  openConversation(resumeId).catch(library);
};
const initialSettings = loadSettings().then(() => {
  $("resume").hidden = !resumeId;
  glance(true);
  follow();
}, err => { if (!session) display("idle", "Setup", err.message); });
