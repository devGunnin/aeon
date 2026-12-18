// The talk under a card. The card agent answers it; the orchestrator hears none of it.

import { get, post } from "./api.js";
import { dictation } from "./dictation.js";
import { assert, clock, h, icon, signal, still } from "./dom.js";
import { markdown } from "./markdown.js";
import { subscribe } from "./state.js";

const MAX_FIELD_PX = 180;
/** What the field at the bottom covers: answers under it are not in view. */
const DOCK_HEIGHT = 96;
/** What the operator typed under a card and did not send, with the revision they began it at, by card id. */
const drafts = new Map();

function turn(message, references) {
  const { role, text, at } = message;
  assert(["operator", "agent", "note", "revision"].includes(role), "a message under a card has a known role");
  const said = role === "agent" ? h("div.prose", {}, markdown(text, references)) : h("p.said", {}, text);
  const who = { operator: "You", agent: "Card agent", revision: "Card agent", note: "Aeon" }[role];
  return h("li.card-turn", { dataset: { message: message.id, from: role } },
    h("div.turn-by", {}, who, h("time", {}, clock(at))), said);
}

/** `answer(words, revision)` settles the card with the operator's own words, written while it stood
 *  at that revision, which `current()` tells; `ask(text)` only talks.
 *  `changed` is called when the field may have become worth keeping on a closed card, or not. */
function composer(card, { ask, answer, current, changed, discussion }) {
  const field = h("textarea", { rows: 1, name: "message", "aria-label": "Discuss with the card agent or write an answer",
    placeholder: "Ask the card agent…", autocomplete: "off" });
  const send = h("button.button.primary", { type: "submit" }, "Ask", icon("up", 15));
  const words = { vision: "Reject with this note", profile: "Reject with this note", merge: "Answer without merging" }[card.kind] ?? "Answer with this";
  const settle = h("button.button", { type: "button", onclick: () => submit(answer) }, words);
  const problem = h("p.problem", { role: "alert", hidden: true });
  const voice = dictation(field);
  const form = h("form.card-composer", { onsubmit: (event) => {
    event.preventDefault();
    submit(ask);
  } }, h("div.composer-line", {}, discussion, field, voice.control),
  h("div.inline", {}, settle, send), voice.note, problem);
  let sending = false;
  let closed = false;

  function paint() {
    const text = field.value.trim();
    if (field.value) drafts.set(card.id, { text: field.value, revision: drafts.get(card.id)?.revision ?? current() });
    else drafts.delete(card.id);
    form.toggleAttribute("data-writing", text !== "" && !closed);
    send.disabled = settle.disabled = closed || sending || text === "";
    if (closed && !sending) {
      problem.textContent = "This card is closed. Your text was not sent.";
      problem.hidden = text === "";
    }
    if (!field.value) field.style.height = "";
    else if (field.offsetWidth) {
      field.style.height = "auto";
      field.style.height = `${Math.min(field.scrollHeight, MAX_FIELD_PX)}px`;
    }
  }

  async function submit(deliver) {
    // Enter while dictating ends the recording: its words go into the box, to be read first.
    if (voice.busy()) {
      voice.finish();
      return;
    }
    const text = field.value.trim();
    if (text === "" || sending || closed) return;
    sending = true;
    problem.hidden = true;
    paint();
    try {
      const { revision } = drafts.get(card.id);
      if (deliver === answer && revision !== current()) {
        drafts.set(card.id, { text: field.value, revision: current() });
        throw new Error("the card changed since you began to write. Read it again, then send");
      }
      await deliver(text, revision);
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

  field.value = drafts.get(card.id)?.text ?? "";
  field.addEventListener("input", paint);
  field.addEventListener("blur", changed);
  field.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing || window.matchMedia("(pointer: coarse)").matches) return;
    event.preventDefault();
    submit(ask);
  });
  return {
    el: form, field, paint,
    forgetDictation: voice.forget,
    sending: () => sending,
    close() {
      closed = true;
      voice.close();
      paint();
    },
    // Taken away mid-word, the rest of the words would be read as keys of the inbox.
    holdsWords: () => !sending && (field.value.trim() !== "" || document.activeElement === field),
  };
}

/** The talk of one card, kept current until `leave()`. `references` is how a reply's text finds
 *  files, items and pull requests; `showRevision()` leads to what the last revision changed. */
export function cardTalk(card, { answer, references, answers, showRevision }) {
  const turns = h("ol.card-turns", { "aria-label": "Discussion" });
  const status = h("div.card-working", { role: "status" });
  const problem = h("div.problem", { role: "alert", hidden: true });
  const shown = new Set();
  let live = true;
  let open = card.state === "open";
  let { revision } = card;
  /** Stands in the newest row that tells of a revision: the card marks no other. */
  const see = h("button.button.quiet.see-revision", { type: "button", onclick: showRevision }, "Show", icon("up", 14));

  function readLatest() {
    turns.lastElementChild?.scrollIntoView({ block: "start", behavior: still() ? "instant" : "smooth" });
  }

  /** Follow a reply only if the previous turn is still just above the composer. */
  function atEnd(previous) {
    if (!previous || dock.hidden) return false;
    const gap = dock.getBoundingClientRect().top - previous.getBoundingClientRect().bottom;
    return gap >= 0 && gap <= 80;
  }

  function add(message, fresh) {
    if (message.card_id !== card.id || shown.has(message.id)) return;
    shown.add(message.id);
    let after = null;
    let previous = turns.lastElementChild;
    while (previous && Number(previous.dataset.message) > message.id) {
      after = previous;
      previous = previous.previousElementSibling;
    }
    const row = turn(message, references);
    if (fresh) row.dataset.fresh = "yes";
    const follow = fresh && !after && atEnd(previous);
    turns.insertBefore(row, after);
    if (message.role === "revision") [...turns.querySelectorAll('[data-from="revision"]')].at(-1).append(see);
    discussion.disabled = false;
    discussion.title = `Read discussion (${shown.size})`;
    discussion.setAttribute("aria-label", discussion.title);
    if (!after) {
      latest.disconnect();
      latest.observe(row);
      if (fresh && message.role !== "operator") discussion.dataset.new = "yes";
    }
    place();
    if (follow) row.scrollIntoView({ block: "nearest" });
  }

  function place() {
    const writable = open || field.holdsWords();
    dock.hidden = !writable;
    decide.hidden = !open;
    see.hidden = !open;
    el.hidden = !writable && shown.size === 0 && problem.hidden;
  }

  const ask = async (text) => add((await post(`/api/cards/${card.id}/messages`, { text })).message, true);
  const discussion = h("button.discussion", { type: "button", disabled: true, "aria-label": "No messages yet", onclick: readLatest }, icon("chat", 18));
  // When the reader is elsewhere, signal the reply without pulling them off the evidence.
  const latest = new IntersectionObserver(([entry]) => {
    if (entry.isIntersecting && entry.target === turns.lastElementChild) delete discussion.dataset.new;
  }, { rootMargin: "0px 0px -96px" });
  const field = composer(card, { ask: async (text) => {
    await ask(text);
    if (live) readLatest();
  }, answer, current: () => revision, changed: place, discussion });
  const decide = h("button.button.primary.to-decision", { type: "button", onclick: () => {
    const choice = answers.querySelector("input:checked") ?? answers.querySelector("input");
    choice?.focus({ preventScroll: true });
    answers.scrollIntoView({ block: "start", behavior: still() ? "instant" : "smooth" });
  } }, "Decide", icon("down", 16));
  const visible = new IntersectionObserver(([entry]) => {
    decide.toggleAttribute("data-in-view", entry.intersectionRatio >= .5);
    decide.toggleAttribute("data-above", entry.boundingClientRect.top < 0);
  }, { rootMargin: `0px 0px -${DOCK_HEIGHT}px`, threshold: .5 });
  visible.observe(answers);
  /** The observer speaks a frame late: until then the button would flash beside its answers. */
  function placeDecide(pane) {
    const { top, bottom, height } = answers.getBoundingClientRect();
    const room = pane.getBoundingClientRect();
    const seen = Math.min(bottom, room.bottom, window.innerHeight - DOCK_HEIGHT) - Math.max(top, room.top);
    decide.toggleAttribute("data-in-view", seen >= height / 2);
  }
  const dock = h("div.card-dock", {}, field.el, decide);
  const el = h("section.card-talk", { "aria-label": "Talk about this card" }, problem, turns, status, dock);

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
    focus: () => field.field.focus({ preventScroll: true }),
    /** Follows the card: who is at work on it, and whether it can still be talked about. */
    update({ state, work, revision: now }) {
      open = state === "open";
      revision = now;
      if (!open) field.close();
      const replying = work === "replying";
      if (replying !== status.hasChildNodes()) status.replaceChildren(...(replying ? [signal("thinking"), "Reading…"] : []));
      place();
    },
    /** For once it is on the page, in `pane`: only there can anything be measured. */
    shown(pane) {
      field.paint();
      placeDecide(pane);
    },
    leave() {
      live = false;
      field.forgetDictation();
      visible.disconnect();
      latest.disconnect();
      stop();
    },
  };
}
