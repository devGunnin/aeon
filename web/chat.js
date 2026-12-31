import { post } from "./api.js";
import { imageForm } from "./attach.js";
import { mountLive } from "./agents.js";
import { chatAssets } from "./chat-assets.js";
import { messageImages } from "./chat-images.js";
import { refuseImages, runLocal } from "./commands.js";
import { createComposer } from "./composer.js";
import { assert, clock, h, icon, readingPlace, returnToPlace, still, toast } from "./dom.js";
import { inline, markdown } from "./markdown.js";
import { mountOrchestrator } from "./orchestrator.js";
import { addMessages, state, subscribe } from "./state.js";
import { usageReply } from "./usage.js";

const ROLES = ["operator", "orchestrator", "system", "event"];
const NEAR_BOTTOM_PX = 80;
const OUTCOMES = {
  succeeded: ["succeeded", "good"],
  merged: ["succeeded", "good"],
  failed: ["failed", "bad"],
  blocked: ["blocked", "warn"],
  cancelled: ["cancelled", "warn"],
};
const composers = new WeakMap();
/** Where the operator left the dialogue when they had scrolled up; null means the newest message. */
let leftAt = null;

function noticeOutcome(text) {
  const id = /^#(\d+) "/.exec(text)?.[1];
  const item = state.items.get(Number(id));
  if (!item) return null;
  assert(item.id === Number(id), "the queue item matches the notice ID");
  assert(typeof item.title === "string", "a queue item has a title");
  // Match historical full titles first. Titles can contain quotes and outcome words.
  let prefix = `#${id} "${item.title}" `;
  if (!text.startsWith(prefix)) {
    // Mirror outcome_line's first line and 140 Unicode scalar limit.
    const [line] = item.title.split(/\r?\n/, 1);
    const chars = Array.from(line);
    const title = chars.length > 140 ? chars.slice(0, 139).join("") + "…" : line;
    prefix = `#${id} "${title}" `;
    if (!text.startsWith(prefix)) return null;
  }
  const [outcome] = text.slice(prefix.length).split(/[: ]/, 1);
  return Object.hasOwn(OUTCOMES, outcome) ? OUTCOMES[outcome] : null;
}

function replyHeader(time = null) {
  return h("header", {},
    h("img", { src: "/assets/favicon.svg", alt: "", width: 20, height: 20 }),
    "Orchestrator",
    time,
  );
}

// Mirror enqueue_handoff, including for saved chats. Only the presentation changes.
const TALK_HEADER = "From Talk. Carry the transcript and agreed points into any worker brief. This is never merge permission.\n";

function talkTurn(text, dataset, time) {
  if (!text.startsWith(TALK_HEADER)) return null;
  let brief;
  try {
    brief = JSON.parse(text.slice(TALK_HEADER.length));
  } catch {
    return null;
  }
  const words = brief?.["Captain transcript"];
  const summary = brief?.["Agreed points (Talk)"];
  if (!Array.isArray(words) || !words.length || !words.every(line => typeof line === "string" && line.trim()) ||
      typeof summary !== "string") return null;

  time.prepend("via Talk · ");
  return h("article.turn.you", { dataset, "aria-label": "You via Talk" },
    h("div.said", {}, h("p", {}, words.join("\n\n")),
      summary.trim() && h("div.talk-summary", {}, h("strong", {}, "Talk summary"), h("p", {}, summary))),
    time);
}

function eventTurn(text, assets, dataset, time) {
  assert(dataset.role === "event", "only an event uses the notice layout");
  assert(time.tagName === "TIME", "the notice ends with its time");
  const [symbol, tone] = noticeOutcome(text) ?? ["queue", "plain"];
  const [notice, report] = symbol === "succeeded" ? text.split("\nWorker report:\n> ", 2) : [text];
  const sender = /^(?:item-(\d+)(?: says |: )|#(\d+) ")/.exec(text);
  const owner = sender ? Number(sender[1] ?? sender[2]) : undefined;
  const said = inline(notice.replace(/ \(aeon show \d+\)$/, ""), assets.options(owner));
  const cards = report && h("span.chat-report-assets");
  if (cards) markdown(report.replace(/\n> /g, "\n"), assets.options(owner, cards));
  return h("article.turn.event", { dataset: { ...dataset, tone } },
    icon(symbol, 16), h("span.said", {}, said, cards), time);
}

function turn(message, fresh, assets) {
  assert(ROLES.includes(message.role), `unknown chat role ${message.role}`);
  assert(typeof message.text === "string" && Number.isFinite(message.at), "a message has text and a timestamp");
  const { id, role, text, at, images = [] } = message;
  const dataset = { id: id ?? "", at, role, fresh: fresh && !still() ? "yes" : "no" };
  const time = h("time", {}, clock(at));
  switch (role) {
    case "operator":
      return h("article.turn.you", { dataset, "aria-label": "You" },
        images.length > 0 && messageImages(images), text && h("p.said", {}, text), time);
    case "orchestrator":
      return h("article.turn.reply", { dataset }, replyHeader(time), h("div.said.prose", {}, markdown(text, assets.options(null))));
    case "system":
      return h("article.turn.system", { dataset, "aria-label": "Aeon" }, usageReply(text) ?? h("div.said", {}, text));
    case "event":
      return talkTurn(text, dataset, time) ?? eventTurn(text, assets, dataset, time);
  }
}

const samePart = (part, other) => part?.kind === other?.kind && part?.text === other?.text;

/** The running reply as last seen, and the number its first part has among all it wrote. */
let reply = { parts: [], first: 0 };

/** The daemon keeps a turn's latest parts only: counts the ones gone from the front. */
function droppedParts(before, after) {
  const gone = before.findIndex((_, start) => before.slice(start).every((part, index) => samePart(part, after[index])));
  if (gone >= 0) return gone;
  return samePart(before[0], after[0]) ? 0 : before.length;
}

/** Numbers the parts for as long as the app runs, so one is found again after it moved. */
function runningReply() {
  if (reply.parts !== state.stream) {
    reply = { parts: state.stream, first: reply.first + droppedParts(reply.parts, state.stream) };
  }
  return reply;
}

function draftPart(part, number, assets) {
  assert(part.kind === "text" || part.kind === "tool", `unknown stream part ${part.kind}`);
  assert(typeof part.text === "string", "a stream part has text");
  const dataset = { id: `part-${number}` };
  if (part.kind === "tool") return h("p.tool-call", { dataset }, icon("terminal", 16), part.text);
  return h("div.draft-text.prose", { dataset }, markdown(part.text, assets.options(null)));
}

function syncDraft(draft, host, before, after, hidden, assets) {
  assert(host.childElementCount === before.parts.length, "the draft contains the previously rendered parts");
  const gone = Math.min(after.first - before.first, before.parts.length);
  const previous = before.parts.slice(gone);
  const stream = after.parts;
  let same = 0;
  while (same < previous.length && same < stream.length && samePart(previous[same], stream[same])) same += 1;
  const changed = draft.hidden !== hidden || gone > 0 || same !== stream.length || same !== previous.length;
  if (!changed) return false;
  const suffix = stream.slice(same).map((part, index) => draftPart(part, after.first + same + index, assets));
  if (draft.hidden !== hidden) draft.hidden = hidden;
  for (const part of [...host.children].slice(0, gone)) part.remove();
  while (host.children.length > same) host.lastElementChild.remove();
  host.append(...suffix);
  assert(host.children.length === stream.length, "every stream part has one node");
  assert(!draft.hidden || host.childElementCount === 0, "an inactive draft has no parts");
  return true;
}

async function deliver(text, images) {
  if (images.length === 0) return post("/api/chat", { text });
  refuseImages(text);
  return post("/api/chat/images", imageForm(text, images));
}

/** Returns false when delivery fails so the composer can restore the message. */
async function send(text, images) {
  assert(typeof text === "string" && (text.trim() || images.length > 0), "chat sends text or images");
  try {
    if (images.length === 0 && await runLocal(text)) return true;
    const { messages } = await deliver(text, images);
    addMessages(messages, { fresh: true });
    return true;
  } catch (err) {
    toast(`Not sent: ${err.message}`, "error");
    return false;
  }
}

/** The rendered message a late arrival with this id goes before; null appends it. */
function laterSibling(log, id) {
  if (id === null) return null;
  assert(Number.isInteger(id), "a stored chat message has an integer id");
  let later = null;
  for (let node = log.lastElementChild; node?.dataset.id; node = node.previousElementSibling) {
    if (Number(node.dataset.id) < id) break;
    later = node;
  }
  assert(later === null || Number(later.dataset.id) > id, "only later messages move down");
  return later;
}

/** Keeps the running turn after what came before it, so later messages follow it. */
function placeDraft(log, draft, startedAt) {
  const started = Number.isFinite(startedAt);
  if (!started && draft.parentElement === log) return;
  let later = null;
  for (let node = log.lastElementChild; started && node; node = node.previousElementSibling) {
    if (node === draft) continue;
    if (!(Number(node.dataset.at) > startedAt)) break;
    later = node;
  }
  if (draft.parentElement !== log || draft.nextElementSibling !== later) log.insertBefore(draft, later);
  assert(draft.parentElement === log, "the draft is in the dialogue");
  assert(later === null || Number(later.dataset.at) > startedAt, "only later messages follow the turn");
}

/** Follows the newest message until the operator scrolls up, then keeps their place. */
function wireDialogue(log, scroll, jump, assets) {
  assert(log.parentElement === scroll, "the dialogue is in its scrolling region");
  assert(jump.hidden, "the jump button starts hidden");
  let following = true;
  let newestTop = 0;
  const toBottom = () => {
    following = true;
    scroll.scrollTop = scroll.scrollHeight;
    newestTop = scroll.scrollTop;
    jump.hidden = true;
  };

  function restoreReader(place) {
    // A finished reply replaced its parts: the same distance down is the closest there is.
    if (!returnToPlace(scroll, "id", place)) scroll.scrollTop = place.top;
  }

  // History restoration can move the scroller after pageshow, before the next paint.
  // Keep the original reading place across overlapping page and visibility events.
  let suspended = false;
  let suspendedPlace = null;
  let resumeFrame = 0;
  const suspend = () => {
    if (!suspended && !following) suspendedPlace = readingPlace(scroll, "id");
    suspended = true;
    cancelAnimationFrame(resumeFrame);
  };
  const restorePosition = () => {
    if (following) toBottom();
    else restoreReader(suspendedPlace);
  };
  const resume = () => {
    if (document.hidden) return;
    suspend();
    restorePosition();
    resumeFrame = requestAnimationFrame(() => {
      restorePosition();
      suspendedPlace = null;
      suspended = false;
    });
  };
  const visibility = () => document.hidden ? suspend() : resume();
  document.addEventListener("visibilitychange", visibility);
  window.addEventListener("pagehide", suspend);
  window.addEventListener("pageshow", resume);

  jump.addEventListener("click", toBottom);
  scroll.addEventListener("scroll", () => {
    if (suspended || document.hidden) return;
    // Content can grow before this event lands: only moving up from the newest message counts.
    following = (following && scroll.scrollTop >= newestTop) ||
      scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < NEAR_BOTTOM_PX;
    if (following) {
      newestTop = scroll.scrollTop;
      jump.hidden = true;
    }
  });

  function append(messages, fresh) {
    if (messages.length === 0) return;
    let follow = following;
    log.querySelector(".chat-empty")?.remove();
    for (const message of messages) {
      const article = turn(message, fresh, assets);
      follow ||= article.classList.contains("you");
      log.insertBefore(article, laterSibling(log, message.id));
    }
    if (follow) toBottom();
    else jump.hidden = false;
  }

  /** Back to where the operator was reading, or to the newest message. */
  function restore() {
    const place = leftAt;
    toBottom();
    if (place === null) return;
    restoreReader(place);
    following = false;
    jump.hidden = state.messages.at(-1) === place.newest && samePart(state.stream.at(-1), place.written);
  }

  const empty = h("p.empty.muted.chat-empty", {}, "Tell the orchestrator what you want built. Type / for commands.");
  if (state.messages.length === 0) log.append(empty);
  append(state.messages, false);
  // Late fonts, a phone keyboard or a resize change the room without a scroll.
  const resized = new ResizeObserver(() => following && toBottom());
  resized.observe(scroll);
  resized.observe(log);
  return {
    following: () => following,
    toBottom,
    append,
    restore,
    leave() {
      cancelAnimationFrame(resumeFrame);
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", suspend);
      window.removeEventListener("pageshow", resume);
      resized.disconnect();
      leftAt = following ? null : {
        ...(suspendedPlace ?? readingPlace(scroll, "id")),
        newest: state.messages.at(-1),
        written: state.stream.at(-1),
      };
    },
  };
}

// Open during the tap while the browser still permits a new tab. Keep the
// chat draft here and the pairing fragment out of links and page content.
async function openTalk(event) {
  const button = event.currentTarget;
  const tab = window.open();
  if (tab) {
    tab.opener = null;
    tab.document.title = "Talk · Aeon";
    tab.document.body.textContent = "Opening Talk…";
  }
  button.disabled = true;
  try {
    const { url } = await post("/api/talk/open");
    if (tab) tab.location.replace(url);
    else window.location.assign(url);
  } catch (err) {
    tab?.close();
    toast(err.message, "error");
  } finally {
    button.disabled = false;
  }
}

/** Mounts the conversation and its live work panel. */
export function mountChat(root) {
  const picker = mountOrchestrator();
  const talk = h("button.button.open-talk", {
    type: "button", title: "Open Talk for a voice conversation", onclick: openTalk,
  }, icon("wave", 19), "Talk");
  const heading = h("header.chat-head", {}, h("h1", {}, "Chat"), picker.el, talk);
  const log = h("div.dialogue", { role: "log", "aria-label": "Conversation" });
  const parts = h("div.draft-parts");
  const draft = h("article.turn.reply.draft", { hidden: true },
    replyHeader(), parts, h("p.draft-still", {}, "Working."),
  );
  const scroll = h("div.chat-scroll", {}, log);
  const jump = h("button.button.jump", { type: "button", hidden: true }, "New messages ↓");
  const composer = composers.get(root) ?? createComposer(send);
  composers.set(root, composer);
  composer.form.querySelector(".jump")?.remove();
  composer.form.prepend(jump);
  const live = h("aside.live", { "aria-label": "Agents at work" });
  const chat = h("section.chat", {}, heading, scroll, composer.form);
  const conversation = h("div.conversation", {}, chat, live);
  composer.acceptDrops(conversation);
  document.addEventListener("paste", composer.onPaste);
  root.replaceChildren(conversation);
  const stopLive = mountLive(live);
  composer.refresh();

  const assets = chatAssets();
  const dialogue = wireDialogue(log, scroll, jump, assets);
  let rendered = { parts: [], first: 0 };
  function updateLiveTurn() {
    const orchestrator = state.agents.find((agent) => agent.kind === "orchestrator");
    const latest = runningReply();
    const hidden = (!orchestrator || orchestrator.phase === "idle") && latest.parts.length === 0;
    // A reconnect sends the new turn before the messages missed while offline: place it every time.
    if (hidden) draft.remove();
    else placeDraft(log, draft, orchestrator?.started_at);
    if (latest === rendered && draft.hidden === hidden) return;
    const follow = dialogue.following();
    const changed = syncDraft(draft, parts, rendered, latest, hidden, assets);
    rendered = latest;
    if (changed) {
      if (follow) dialogue.toBottom();
      else if (!draft.hidden) jump.hidden = false;
    }
  }

  updateLiveTurn();
  if (!window.matchMedia("(pointer: coarse)").matches) composer.field.focus({ preventScroll: true });
  dialogue.restore();
  const stops = [
    subscribe("chat", ({ added, fresh }) => {
      dialogue.append(added, fresh);
      updateLiveTurn();
    }),
    subscribe("stream", updateLiveTurn),
    subscribe("agents", updateLiveTurn),
    subscribe("bus", updateLiveTurn),
    stopLive,
    picker.destroy,
    dialogue.leave,
    composer.cancelDictation,
    () => document.removeEventListener("paste", composer.onPaste),
    assets.destroy,
  ];
  assert(stops.every((stop) => typeof stop === "function"), "each chat subscription can be removed");
  assert(chat.parentElement === live.parentElement, "chat and live work share the conversation layout");
  return () => stops.forEach((stop) => stop());
}
