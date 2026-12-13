// The conversation with the orchestrator, set like a dialogue: who speaks in the margin,
// what they said beside it. The running turn is shown as it is written.

import { post } from "./api.js";
import { meander, mountStrip } from "./agents.js";
import { runLocal } from "./commands.js";
import { createComposer } from "./composer.js";
import { assert, clock, h, still, toast } from "./dom.js";
import { inline, markdown } from "./markdown.js";
import { addMessages, state, subscribe } from "./state.js";

const SPEAKERS = { operator: "You", orchestrator: "Orchestrator", system: "Agora", event: "Queue" };
const NEAR_BOTTOM_PX = 120;
const TONES = { succeeded: "good", merged: "good", failed: "bad", blocked: "warn", cancelled: "warn" };

function noticeTone(message) {
  if (message.role !== "event") return "plain";
  const id = /^#(\d+) "/.exec(message.text)?.[1];
  const item = state.items.get(Number(id));
  if (!item) return "plain";
  // Only read the outcome after the full title, which can itself contain quotes.
  const prefix = `#${id} "${item.title}" `;
  if (!message.text.startsWith(prefix)) return "plain";
  const [outcome] = message.text.slice(prefix.length).split(/[: ]/, 1);
  return Object.hasOwn(TONES, outcome) ? TONES[outcome] : "plain";
}

function said(message) {
  if (message.role === "orchestrator") return h("div.said.prose", {}, markdown(message.text));
  // The hint that ends queue news is for the orchestrator; here the item is a link.
  if (message.role === "event") {
    return h("div.said", {}, inline(message.text.replace(/ \(agora show \d+\)$/, "")));
  }
  return h("div.said", {}, message.text);
}

function turn(message, previous, fresh) {
  assert(message.role in SPEAKERS, `unknown chat role ${message.role}`);
  const follows = previous !== undefined && previous.role === message.role;
  const tone = noticeTone(message);
  const speaker = h(
    "div.speaker",
    {},
    h("span.speaker-name", {}, SPEAKERS[message.role]),
    h("time.speaker-time", {}, clock(message.at)),
  );
  const dataset = { role: message.role, follows: follows ? "yes" : "no", tone };
  if (fresh && !still()) dataset.fresh = "yes";
  return h("article.turn", { dataset }, speaker, said(message));
}

function draftPart(part) {
  assert(part.kind === "text" || part.kind === "tool", `unknown stream part ${part.kind}`);
  assert(typeof part.text === "string", "a stream part has text");
  const key = `${part.kind}:${part.text}`;
  if (part.kind === "tool") return h("p.draft-tool", { dataset: { key } }, part.text);
  return h("div.draft-text.prose", { dataset: { key } }, markdown(part.text));
}

/** Shows the running turn; parts already on screen stay, so only new ones animate. */
function renderDraft(draft, parts) {
  const orchestrator = state.agents.find((agent) => agent.kind === "orchestrator");
  const working = orchestrator !== undefined && orchestrator.phase !== "idle";
  draft.hidden = !working && state.stream.length === 0;
  if (draft.hidden) {
    parts.replaceChildren();
    return;
  }
  draft.dataset.phase = orchestrator?.phase ?? "thinking";
  const wanted = state.stream.map((part) => `${part.kind}:${part.text}`);
  let same = 0;
  while (same < wanted.length && parts.children[same]?.dataset.key === wanted[same]) same += 1;
  while (parts.children.length > same) parts.lastElementChild.remove();
  parts.append(...state.stream.slice(same).map(draftPart));
}

function createDraft() {
  const parts = h("div.draft-parts", {});
  const draft = h(
    "article.turn.draft",
    { dataset: { role: "orchestrator", follows: "no" }, hidden: true },
    h("div.speaker", {}, h("span.speaker-name", {}, "Orchestrator")),
    h("div.said", {}, meander(), parts, h("p.draft-still", {}, "Working.")),
  );
  return { draft, parts };
}

/** Sends what was typed; false when it did not go, so the composer keeps the text. */
async function send(text) {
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

function emptyState() {
  return h(
    "div.chat-empty",
    {},
    h("h1.chat-empty-title", {}, "Tell the orchestrator what you want built."),
    h(
      "p",
      {},
      "It turns what you ask into work items, gives each to an agent in its own worktree, " +
        "and reports back here. Type / to see the commands.",
    ),
  );
}

/** Mounts the chat into `root`; returns a function that unmounts it. */
export function mountChat(root) {
  const strip = h("div.strip", { "aria-label": "Agents" });
  const log = h("div.dialogue", { role: "log", "aria-label": "Conversation" });
  const { draft, parts } = createDraft();
  const scroll = h("div.chat-scroll", {}, log, draft);
  const jump = h("button.jump", { type: "button", hidden: true }, "New messages");
  const composer = createComposer(send);
  root.replaceChildren(h("div.chat", {}, strip, scroll, jump, composer.form));

  const nearBottom = () =>
    scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < NEAR_BOTTOM_PX;
  const toBottom = () => {
    scroll.scrollTop = scroll.scrollHeight;
    jump.hidden = true;
  };
  let previous;
  function append(messages, fresh) {
    const follow = nearBottom() || messages.some((message) => message.role === "operator");
    if (log.querySelector(".chat-empty") && messages.length > 0) log.replaceChildren();
    for (const message of messages) {
      log.append(turn(message, previous, fresh));
      previous = message;
    }
    if (follow) toBottom();
    else jump.hidden = false;
  }
  function updateDraft() {
    const follow = nearBottom();
    renderDraft(draft, parts);
    if (follow) toBottom();
  }

  if (state.messages.length === 0) log.append(emptyState());
  append(state.messages, false);
  updateDraft();
  toBottom();
  jump.addEventListener("click", toBottom);
  scroll.addEventListener("scroll", () => {
    if (nearBottom()) jump.hidden = true;
  });
  const stops = [
    subscribe("chat", ({ added, fresh }) => append(added, fresh)),
    subscribe("stream", updateDraft),
    subscribe("agents", updateDraft),
    mountStrip(strip),
  ];
  if (!window.matchMedia("(pointer: coarse)").matches) composer.field.focus();
  return () => stops.forEach((stop) => stop());
}
