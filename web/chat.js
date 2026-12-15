import { post } from "./api.js";
import { choices, mountLive, reportedChoices } from "./agents.js";
import { runLocal } from "./commands.js";
import { createComposer } from "./composer.js";
import { assert, clock, h, icon, readingPlace, returnToPlace, still, toast } from "./dom.js";
import { inline, markdown } from "./markdown.js";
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

function turn(message, fresh) {
  assert(ROLES.includes(message.role), `unknown chat role ${message.role}`);
  assert(typeof message.text === "string" && Number.isFinite(message.at), "a message has text and a timestamp");
  const { id, role, text, at } = message;
  const dataset = { id: id ?? "", at, role, fresh: fresh && !still() ? "yes" : "no" };
  const time = h("time", {}, clock(at));
  switch (role) {
    case "operator":
      return h("article.turn.you", { dataset, "aria-label": "You" }, h("p.said", {}, text), time);
    case "orchestrator":
      return h("article.turn.reply", { dataset }, replyHeader(time), h("div.said.prose", {}, markdown(text)));
    case "system":
      return h("article.turn.system", { dataset, "aria-label": "Aeon" }, usageReply(text) ?? h("div.said", {}, text));
    case "event": {
      const [symbol, tone] = noticeOutcome(text) ?? ["queue", "plain"];
      return h("article.turn.event", { dataset: { ...dataset, tone } },
        icon(symbol, 16), h("span.said", {}, inline(text.replace(/ \(aeon show \d+\)$/, ""))), time);
    }
  }
}

function draftPart(part) {
  assert(part.kind === "text" || part.kind === "tool", `unknown stream part ${part.kind}`);
  assert(typeof part.text === "string", "a stream part has text");
  if (part.kind === "tool") return h("p.tool-call", {}, icon("terminal", 16), part.text);
  return h("div.draft-text.prose", {}, markdown(part.text));
}

function syncDraft(draft, parts, previous, stream, hidden) {
  assert(parts.childElementCount === previous.length, "the draft contains the previously rendered parts");
  let same = 0;
  while (same < previous.length && same < stream.length) {
    const before = previous[same];
    const after = stream[same];
    if (before.kind !== after.kind || before.text !== after.text) break;
    same += 1;
  }
  const changed = draft.hidden !== hidden || same !== stream.length || same !== previous.length;
  if (!changed) return false;
  const suffix = document.createDocumentFragment();
  for (let index = same; index < stream.length; index += 1) {
    suffix.append(draftPart(stream[index]));
  }
  if (draft.hidden !== hidden) draft.hidden = hidden;
  while (parts.children.length > same) parts.lastElementChild.remove();
  parts.append(suffix);
  assert(parts.children.length === stream.length, "every stream part has one node");
  assert(!draft.hidden || parts.childElementCount === 0, "an inactive draft has no parts");
  return true;
}

/** Returns false when delivery fails so the composer can restore the text. */
async function send(text) {
  assert(typeof text === "string" && text.trim(), "chat sends nonempty text");
  try {
    if (await runLocal(text)) return true;
    const { messages } = await post("/api/chat", { text });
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
function wireDialogue(log, scroll, jump) {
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

  jump.addEventListener("click", toBottom);
  scroll.addEventListener("scroll", () => {
    // Content can grow before this event lands: only moving up from the newest message counts.
    following = scroll.scrollTop >= newestTop ||
      scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < NEAR_BOTTOM_PX;
    if (following) jump.hidden = true;
  });

  function append(messages, fresh) {
    if (messages.length === 0) return;
    const follow = following || messages.some((message) => message.role === "operator");
    log.querySelector(".chat-empty")?.remove();
    for (const message of messages) log.insertBefore(turn(message, fresh), laterSibling(log, message.id));
    if (follow) toBottom();
    else jump.hidden = false;
  }

  /** Back to where the operator was reading, or to the newest message. */
  function restore() {
    const place = leftAt;
    toBottom();
    if (place === null || !returnToPlace(scroll, place)) return;
    following = false;
    jump.hidden = state.messages.at(-1) === place.newest;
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
      resized.disconnect();
      const place = following ? null : readingPlace(scroll);
      leftAt = place && { ...place, newest: state.messages.at(-1) };
    },
  };
}

/** Mounts the conversation and its live work panel. */
export function mountChat(root) {
  const model = h("span.chat-model");
  const heading = h("header.chat-head", {}, h("h1", {}, "Chat"), model);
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
  root.replaceChildren(h("div.conversation", {}, chat, live));
  const stopLive = mountLive(live);
  composer.refresh();

  const dialogue = wireDialogue(log, scroll, jump);
  let rendered = [];
  function updateLiveTurn() {
    const orchestrator = state.agents.find((agent) => agent.kind === "orchestrator");
    const stream = state.stream;
    const hidden = (!orchestrator || orchestrator.phase === "idle") && stream.length === 0;
    const label = orchestrator ? choices(reportedChoices(orchestrator)) : "";
    if (model.textContent !== label) model.textContent = label;
    // A reconnect sends the new turn before the messages missed while offline: place it every time.
    if (hidden) draft.remove();
    else placeDraft(log, draft, orchestrator?.started_at);
    if (stream === rendered && draft.hidden === hidden) return;
    const follow = dialogue.following();
    const changed = syncDraft(draft, parts, rendered, stream, hidden);
    rendered = stream;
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
    dialogue.leave,
  ];
  assert(stops.every((stop) => typeof stop === "function"), "each chat subscription can be removed");
  assert(chat.parentElement === live.parentElement, "chat and live work share the conversation layout");
  return () => stops.forEach((stop) => stop());
}
