// The inbox: every open card, the ones that hold up work first, beside the one being read.

import { get } from "./api.js";
import { cardView, kindOf, outcomeOf, titleOf, waited } from "./card.js";
import { assert, EASE, h, icon, present, still } from "./dom.js";
import { fingerprint } from "./facets.js";
import { putCard, state, subscribe } from "./state.js";

const AGE_MS = 30_000;
/** Where the list was left, to find again when the operator comes back to it. */
const place = { top: 0, card: null };

export function openCards() {
  const open = [...state.cards.values()].filter((card) => card.state === "open");
  return open.sort((a, b) => (b.blocks.length > 0) - (a.blocks.length > 0) || a.id - b.id);
}

function settledCards() {
  const settled = [...state.cards.values()].filter((card) => card.state !== "open");
  return settled.sort((a, b) => b.settled_at - a.settled_at || b.id - a.id);
}

function rowContent(card) {
  const open = card.state === "open";
  const about = [kindOf(card), card.item_id !== null && `#${card.item_id}`, card.repo];
  const held = card.blocks.map((id) => `#${id}`).join(", ");
  return present([
    h("span.row-title", {}, titleOf(card)),
    h("span.row-about", {}, present(about).map((text) => h("span", {}, text)), open ? h("span.row-age") : h("span", {}, outcomeOf(card))),
    open && card.facets.length > 0 && fingerprint(card.facets),
    open && held && h("span.row-blocks", {}, `Holds up ${held}`),
    open && card.stale && h("span.row-stale", {}, "May be out of date"),
    open && card.work === "composing" && h("span.row-work", {}, "Being written"),
  ]);
}

/** One list of cards, changed row by row: what stays is never rebuilt or moved by a redraw. */
function cardRows(className, onOpen) {
  const list = h(`ul.card-rows.${className}`);
  const rows = new Map();

  function rowOf(card) {
    const link = h("a.card-row", { href: `#/inbox/${card.id}`, dataset: { card: card.id }, onclick: (event) => {
      if (event.ctrlKey || event.metaKey || event.shiftKey) return;
      event.preventDefault();
      onOpen(card.id);
    } });
    return { el: h("li", {}, link), link, drawn: "" };
  }

  return {
    el: list,
    row: (id) => rows.get(id)?.link,
    ids: () => [...rows.keys()],
    update(cards, { moving }) {
      const wanted = new Set(cards.map(({ id }) => id));
      for (const [id, { el }] of rows) {
        if (wanted.has(id)) continue;
        rows.delete(id);
        leave(el, moving);
      }
      const held = document.activeElement;
      let before = null;
      for (const card of cards) {
        const known = rows.get(card.id);
        const row = known ?? rowOf(card);
        const now = JSON.stringify([card.state, card.title, card.question, card.facets, card.blocks, card.stale, card.work === "composing", card.resolution]);
        if (row.drawn !== now) {
          row.link.replaceChildren(...rowContent(card));
          row.drawn = now;
        }
        let at = before ? before.nextElementSibling : list.firstElementChild;
        while (at?.inert) at = at.nextElementSibling;
        if (at !== row.el) list.insertBefore(row.el, at);
        if (!known && moving) arrive(row.el);
        rows.set(card.id, row);
        before = row.el;
      }
      // A row that changed its place in the order lost the keyboard on the way.
      if (held !== document.activeElement && list.contains(held)) held.focus({ preventScroll: true });
    },
    age() {
      for (const [id, { link }] of rows) {
        const age = link.querySelector(".row-age");
        if (age) age.textContent = waited(state.cards.get(id));
      }
    },
  };
}

/** A new card opens its own room and lights up once. */
function arrive(el) {
  if (still()) return;
  el.animate([{ height: 0, opacity: 0 }, { height: `${el.offsetHeight}px`, opacity: 1 }], { duration: 280, easing: EASE });
  const tint = getComputedStyle(el).getPropertyValue("--tint");
  el.firstElementChild.animate([{ backgroundColor: tint }, { backgroundColor: tint, offset: .4 }, {}], { duration: 1800, easing: "ease-out" });
}

function leave(el, moving) {
  if (!moving || still()) return el.remove();
  el.inert = true;
  const going = el.animate([{ height: `${el.offsetHeight}px`, opacity: 1 }, { height: 0, opacity: 0 }], { duration: 220, easing: EASE });
  going.finished.then(() => el.remove(), () => el.remove());
}

function quietState() {
  return h("div.inbox-quiet", {}, icon("inbox", 30), h("h2", {}, "Nothing needs you."),
    h("p.muted", {}, "When the orchestrator cannot go on without your answer, it asks here."));
}

const HELP = [["J", "K", "next, previous"], ["1", "9", "choose"], ["Enter", null, "answer"], ["R", null, "ask"], ["E", null, "evidence"]];

function keyHelp() {
  const key = (name) => h("kbd", {}, name);
  return h("p.inbox-keys", {}, HELP.map(([from, to, does]) => h("span", {}, key(from), to && key(to), does)));
}

/** Shows the inbox in `root`, on card `id` when the address names one. */
export function mountInbox(root, id = null) {
  const wide = () => view.clientWidth >= 860;
  const count = h("span.count");
  const open = cardRows("open", (card) => select(card));
  const settled = cardRows("settled", (card) => select(card));
  const before = h("section.inbox-settled", {}, h("h2", {}, "Answered"), settled.el);
  const keys = keyHelp();
  const list = h("section.inbox-list", { "aria-label": "Cards" },
    h("header.inbox-head", {}, h("h1", {}, "Inbox"), count), quietState(), open.el, before, keys);
  const pane = h("section.inbox-pane");
  const view = h("div.inbox", { dataset: { pane: "list" } }, list, pane);
  let shown = null;
  let selected = null;
  /** True when Back leads from the card to this list, not out of the inbox. */
  let pushed = false;

  function mark() {
    for (const link of view.querySelectorAll(".card-row[aria-current]")) link.removeAttribute("aria-current");
    (open.row(selected) ?? settled.row(selected))?.setAttribute("aria-current", "true");
  }

  const back = () => h("a.card-back.inline", { href: "#/inbox", onclick: (event) => {
    event.preventDefault();
    deselect();
  } }, icon("back", 16), "Inbox");

  function next() {
    const following = openCards().find((card) => card.id !== selected);
    if (!following) return h("p.muted", {}, "Nothing else needs you.");
    return h("button.button", { type: "button", onclick: () => select(following.id, { focus: "pane" }) }, "Next card");
  }

  /** `focus`: where the keyboard goes, `row` while moving through the list. */
  function select(card, { focus = wide() ? "row" : "pane", remember = true } = {}) {
    if (!state.cards.has(card)) return;
    if (selected !== card) {
      shown?.leave();
      selected = card;
      shown = cardView(card, { back: back(), next });
      pane.replaceChildren(shown.el);
      pane.scrollTop = 0;
      shown.shown();
    }
    // On one pane the list is a step back; beside the card it never left.
    const opens = remember && !wide() && view.dataset.pane === "list";
    if (opens) place.top = list.scrollTop;
    pushed ||= opens;
    if (remember) history[opens ? "pushState" : "replaceState"](null, "", `#/inbox/${card}`);
    view.dataset.pane = "card";
    place.card = card;
    mark();
    const row = open.row(card) ?? settled.row(card);
    if (focus === "row") row?.focus({ preventScroll: true });
    if (focus === "pane") shown.el.focus({ preventScroll: true });
    row?.scrollIntoView({ block: "nearest" });
  }

  function deselect() {
    if (pushed) return history.back();
    const from = selected;
    shown?.leave();
    [shown, selected] = [null, null];
    pane.replaceChildren(quietState());
    view.dataset.pane = "list";
    history.replaceState(null, "", "#/inbox");
    mark();
    list.scrollTop = place.top;
    (open.row(from) ?? settled.row(from))?.focus({ preventScroll: true });
  }

  function render({ moving }) {
    const cards = openCards();
    const done = settledCards();
    open.update(cards, { moving });
    settled.update(done, { moving: false });
    count.textContent = cards.length || "";
    before.hidden = done.length === 0;
    keys.hidden = cards.length + done.length === 0;
    view.toggleAttribute("data-empty", cards.length === 0);
    open.age();
    mark();
    if (selected === null && missing === null && wide() && cards.length > 0) select(cards[0].id, { focus: null, remember: false });
  }

  function step(by) {
    const ids = [...open.ids(), ...settled.ids()];
    if (ids.length === 0) return;
    const at = ids.indexOf(selected ?? place.card);
    select(ids[Math.min(ids.length - 1, Math.max(0, at === -1 ? 0 : at + by))]);
  }

  function onKey(event) {
    if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
    const at = event.target;
    if (at !== document.body && !root.contains(at)) return;
    if (at.closest("textarea, select, input:not([type=radio])")) {
      if (event.key !== "Escape") return;
      shown.el.focus({ preventScroll: true });
      return event.preventDefault();
    }
    const inList = !at.closest(".inbox-pane");
    const act = {
      j: () => step(1), k: () => step(-1),
      ArrowDown: inList && (() => step(1)), ArrowUp: inList && (() => step(-1)),
      r: shown && (() => shown.ask()), "/": shown && (() => shown.ask()), e: shown && (() => shown.evidence()),
      Escape: shown && (() => { if (!shown.closeEvidence() && !wide()) deselect(); }),
    }[event.key] || (shown && /^[1-9]$/.test(event.key) && (() => shown.choose(Number(event.key))));
    if (!act) return;
    event.preventDefault();
    act();
  }

  /** Only the latest settled cards are loaded: an older one is asked for by its address. */
  async function openOlder(card) {
    view.dataset.pane = "card";
    pane.replaceChildren();
    try {
      putCard((await get(`/api/cards/${card}`)).card);
      if (selected === null && view.isConnected) select(card, { focus: null, remember: false });
    } catch (err) {
      if (selected === null) pane.replaceChildren(back(), h("div.inbox-quiet", {}, h("h2", {}, "This card cannot be shown."), h("p.muted", {}, err.message)));
    }
  }

  const missing = id !== null && !state.cards.has(id) ? id : null;
  root.replaceChildren(view);
  pane.append(quietState());
  render({ moving: false });
  if (missing !== null) openOlder(missing);
  else if (id !== null) select(id, { focus: null, remember: false });
  list.scrollTop = place.top;

  let drawing = 0;
  // A burst of events, such as a reconnect's, is drawn once.
  const draw = () => {
    drawing ||= requestAnimationFrame(() => {
      drawing = 0;
      render({ moving: true });
    });
  };
  const stop = subscribe("cards", draw);
  const ages = window.setInterval(() => {
    open.age();
    shown?.age();
  }, AGE_MS);
  document.addEventListener("keydown", onKey);
  return () => {
    if (view.dataset.pane === "list" || wide()) place.top = list.scrollTop;
    cancelAnimationFrame(drawing);
    window.clearInterval(ages);
    document.removeEventListener("keydown", onKey);
    stop();
    shown?.leave();
  };
}
