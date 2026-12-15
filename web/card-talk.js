// The talk under a card. The card agent answers it; the orchestrator hears none of it.

import { get, post } from "./api.js";
import { assert, clock, h, signal } from "./dom.js";
import { markdown } from "./markdown.js";
import { subscribe } from "./state.js";

const MAX_FIELD_PX = 180;
/** What the operator typed under a card and did not send, by card id. */
const drafts = new Map();

function turn(message, references) {
  const { role, text, at } = message;
  assert(["operator", "agent", "note"].includes(role), "a message under a card has a known role");
  const said = role === "agent" ? h("div.prose", {}, markdown(text, references)) : h("p.said", {}, text);
  return h("li.card-turn", { dataset: { message: message.id, from: role }, title: clock(at) }, said);
}

/** `answer(words)` settles the card with the operator's own words; `ask(text)` only talks.
 *  `changed` is called when the field may have become worth keeping on a closed card, or not. */
function composer(card, { ask, answer, changed }) {
  const label = "Ask, or answer in your own words";
  const field = h("textarea", { rows: 1, name: "message", "aria-label": label, placeholder: `${label}…`, autocomplete: "off" });
  const send = h("button.button.primary", { type: "submit" }, "Ask");
  const words = { profile: "Reject with this note", merge: "Answer without merging" }[card.kind] ?? "Answer with this";
  const settle = h("button.button", { type: "button", onclick: () => submit(answer) }, words);
  const problem = h("p.problem", { role: "alert", hidden: true });
  const form = h("form.card-composer", { onsubmit: (event) => {
    event.preventDefault();
    submit(ask);
  } }, field, h("div.inline", {}, settle, send), problem);
  let sending = false;
  let closed = false;

  function paint() {
    const text = field.value.trim();
    if (field.value) drafts.set(card.id, field.value);
    else drafts.delete(card.id);
    form.toggleAttribute("data-writing", text !== "" && !closed);
    send.disabled = settle.disabled = closed || sending || text === "";
    if (closed) {
      problem.textContent = "This card is closed. Your text was not sent.";
      problem.hidden = text === "";
    }
    field.style.height = "auto";
    field.style.height = `${Math.min(field.scrollHeight, MAX_FIELD_PX)}px`;
  }

  async function submit(deliver) {
    const text = field.value.trim();
    if (text === "" || sending || closed) return;
    sending = true;
    problem.hidden = true;
    paint();
    try {
      await deliver(text);
      // What was typed while it was on its way stays.
      if (field.value.trim() === text) field.value = "";
    } catch (err) {
      problem.textContent = `Not sent: ${err.message}`;
      problem.hidden = false;
    } finally {
      sending = false;
      paint();
      changed();
    }
  }

  field.value = drafts.get(card.id) ?? "";
  field.addEventListener("input", paint);
  field.addEventListener("blur", changed);
  field.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing || window.matchMedia("(pointer: coarse)").matches) return;
    event.preventDefault();
    submit(ask);
  });
  return {
    el: form, field, paint,
    sending: () => sending,
    close() {
      closed = true;
      paint();
    },
    // Taken away mid-word, the rest of the words would be read as keys of the inbox.
    holdsWords: () => !sending && (field.value.trim() !== "" || document.activeElement === field),
  };
}

/** The talk of one card, kept current until `leave()`. `references` is how a reply's text finds
 *  files, items and pull requests. */
export function cardTalk(card, { answer, references }) {
  const turns = h("ol.card-turns");
  const status = h("div.card-working", { role: "status" });
  const problem = h("div.problem", { role: "alert", hidden: true });
  const shown = new Set();
  let live = true;
  let open = card.state === "open";

  function add(message, fresh) {
    if (message.card_id !== card.id || shown.has(message.id)) return;
    shown.add(message.id);
    const after = [...turns.children].find((row) => Number(row.dataset.message) > message.id);
    const row = turn(message, references);
    if (fresh) row.dataset.fresh = "yes";
    turns.insertBefore(row, after ?? null);
    if (fresh) row.scrollIntoView({ block: "nearest" });
    place();
  }

  function place() {
    const writable = open || field.holdsWords();
    field.el.hidden = !writable;
    el.hidden = !writable && shown.size === 0 && problem.hidden;
  }

  const ask = async (text) => add((await post(`/api/cards/${card.id}/messages`, { text })).message, true);
  const field = composer(card, { ask, answer, changed: place });
  const el = h("section.card-talk", { "aria-label": "Talk about this card" }, problem, turns, status, field.el);

  async function load() {
    problem.hidden = true;
    try {
      const { messages } = await get(`/api/cards/${card.id}`);
      assert(Array.isArray(messages), "the talk of a card comes as a list");
      if (live) messages.forEach((message) => add(message, false));
    } catch (err) {
      if (!live) return;
      problem.replaceChildren(`Could not load the talk: ${err.message} `, h("button.button", { type: "button", onclick: load }, "Try again"));
      problem.hidden = false;
      place();
    }
  }

  const stop = subscribe("card-message", (message) => add(message, true));
  load();
  return {
    el, ask,
    sending: field.sending,
    focus: () => field.field.focus(),
    /** Follows the card: who is at work on it, and whether it can still be talked about. */
    update({ state, work }) {
      open = state === "open";
      if (!open) field.close();
      const replying = work === "replying";
      if (replying !== status.hasChildNodes()) status.replaceChildren(...(replying ? [signal("thinking"), "Reading…"] : []));
      place();
    },
    /** A field sizes to its text only once it is on the page. */
    shown: () => field.paint(),
    leave() {
      live = false;
      stop();
    },
  };
}
