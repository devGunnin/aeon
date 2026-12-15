// The inbox: every open card, the ones that hold up work first, beside the one being read.

import { get } from "./api.js";
import { cardView, kindOf, outcomeOf, titleOf, waited } from "./card.js";
import { EASE, h, icon, present, still } from "./dom.js";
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
  const held = card.blocks.map((id) => `#${id}`).join(", ");
  return present([
    h("span.row-about", {}, kindOf(card), card.repo, card.item_id !== null && h("span", {}, `#${card.item_id}`),
      open ? h("span.row-age", {}, waited(card)) : h("span.row-outcome", {}, outcomeOf(card))),
    h("span.row-title", {}, titleOf(card)),
    open && held && h("span.row-blocks", {}, `${held} waiting`),
    open && fingerprint(card.facets),
    open && card.stale && h("span.row-stale", {}, "May be out of date"),
    open && card.work === "composing" && h("span.row-work", {}, "Being written"),
  ]);
}

/** One list of cards, changed row by row: what stays is never rebuilt or moved by a redraw. */
function cardRows(className, onOpen) {
  const list = h(`ul.card-rows.${className}`);
  const rows = new Map();
  let order = [];

  function fill(row, card) {
    const now = JSON.stringify([card.state, card.kind, card.repo, card.item_id, card.title, card.question,
      card.facets, card.blocks, card.stale, card.work === "composing", card.resolution]);
    if (row.drawn === now) return;
    row.link.replaceChildren(...rowContent(card));
    row.drawn = now;
  }

  // Keep every title searchable and every link in tab order. Build the details and facet
  // bars once the row is close enough to be read, even on a jump into a long history.
  const near = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      if (!isIntersecting) continue;
      near.unobserve(target);
      const id = Number(target.dataset.card);
      const row = rows.get(id);
      if (row?.link === target) fill(row, state.cards.get(id));
    }
  }, { rootMargin: "1200px 0px" });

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
    disconnect: () => near.disconnect(),
    row: (id) => rows.get(id)?.link,
    ids: () => order,
    update(cards, { moving }) {
      // Map iteration follows insertion order. Keyboard navigation follows the screen.
      order = cards.map(({ id }) => id);
      const wanted = new Set(order);
      const animate = moving && !still() && Math.abs(rows.size - cards.length) <= 10;
      for (const [id, { el, link }] of rows) {
        if (wanted.has(id)) continue;
        near.unobserve(link);
        rows.delete(id);
        leave(el, animate);
      }
      const held = document.activeElement;
      let before = null;
      for (const [index, card] of cards.entries()) {
        const known = rows.get(card.id);
        const row = known ?? rowOf(card);
        if (index < 24 || row.drawn) fill(row, card);
        else {
          if (!known) near.observe(row.link);
          if (row.link.textContent !== titleOf(card)) row.link.textContent = titleOf(card);
        }
        let at = before ? before.nextElementSibling : list.firstElementChild;
        while (at?.inert) at = at.nextElementSibling;
        if (at !== row.el) list.insertBefore(row.el, at);
        if (!known && animate) row.el.classList.add("arriving");
        rows.set(card.id, row);
        before = row.el;
      }
      // A row that changed its place in the order lost the keyboard on the way.
      if (held !== document.activeElement && list.contains(held)) held.focus({ preventScroll: true });
    },
    age() {
      for (const [id, { link }] of rows) {
        const age = link.querySelector(".row-age");
        if (!age) continue;
        const text = waited(state.cards.get(id));
        if (text !== age.textContent) age.textContent = text;
      }
    },
  };
}

function leave(el, moving) {
  if (!moving || still()) return el.remove();
  el.inert = true;
  const going = el.animate([{ height: `${el.offsetHeight}px`, opacity: 1 }, { height: 0, opacity: 0 }], { duration: 220, easing: EASE });
  going.finished.then(() => el.remove(), () => el.remove());
}

function quietState() {
  return h("div.inbox-quiet", {}, h("span.quiet-mark", {}, icon("inbox", 36), icon("check", 16)),
    h("h2", {}, "Nothing needs you."), h("p.muted", {}, "New decisions will appear here."));
}

const HELP = [["J", "K", "next, previous"], ["1", "9", "choose"], ["Enter", null, "answer"], ["R", null, "ask"], ["E", null, "evidence"]];

function keyHelp() {
  const key = (name) => h("kbd", {}, name);
  return h("p.inbox-keys", {}, HELP.map(([from, to, does]) => h("span", {}, key(from), to && key(to), does)));
}

/** Shows the inbox in `root`, on card `id` when the address names one. */
export function mountInbox(root, id = null) {
  const wide = () => view.clientWidth >= 860;
  const count = h("span.count", { role: "status" });
  const open = cardRows("open", (card) => select(card));
  const settled = cardRows("settled", (card) => select(card));
  const before = h("section.inbox-settled", {}, h("h2", {}, "History"), settled.el);
  const keys = keyHelp();
  const list = h("section.inbox-list", { "aria-label": "Cards" },
    h("header.inbox-head", {}, h("h1", {}, "Inbox"), count), quietState(), open.el, before, keys);
  const pane = h("section.inbox-pane");
  const view = h("div.inbox", { dataset: { pane: "list" } }, list, pane);
  let shown = null;
  let selected = null;
  /** True when Back leads from the card to this list, not out of the inbox. */
  let pushed = false;

  let marked;
  function mark() {
    const row = open.row(selected) ?? settled.row(selected);
    if (row === marked) return;
    marked?.removeAttribute("aria-current");
    row?.setAttribute("aria-current", "true");
    marked = row;
  }

  const back = () => h("a.card-back.inline", { href: "#/inbox", onclick: (event) => {
    event.preventDefault();
    deselect();
  } }, icon("back", 16), "Inbox");

  // More decisions can arrive or close while the operator is reading an outcome.
  const finished = h("p.muted", {}, "Nothing else needs you.");
  const advance = h("button.button", { type: "button", onclick: () => {
    const [following] = openCards();
    if (following) select(following.id, { focus: "pane" });
  } }, "Next card");
  const next = () => openCards().length ? advance : finished;

  /** `focus`: where the keyboard goes, `row` while moving through the list. */
  function select(card, { focus = wide() ? "row" : "pane", remember = true } = {}) {
    if (!state.cards.has(card)) return;
    const opens = remember && !wide() && view.dataset.pane === "list";
    if (opens) place.top = list.scrollTop;
    view.dataset.pane = "card";
    if (selected !== card) {
      shown?.leave();
      selected = card;
      shown = cardView(card, { back: back(), next });
      pane.replaceChildren(shown.el);
      pane.scrollTop = 0;
      shown.shown();
    }
    // On one pane the list is a step back; beside the card it never left.
    pushed ||= opens;
    if (remember) history[opens ? "pushState" : "replaceState"](null, "", `#/inbox/${card}`);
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
    count.textContent = cards.length ? `${cards.length} open` : "";
    before.hidden = done.length === 0;
    keys.hidden = cards.length + done.length === 0;
    view.toggleAttribute("data-empty", cards.length === 0);
    if (cards.length && finished.isConnected) finished.replaceWith(advance);
    if (!cards.length && advance.isConnected) advance.replaceWith(finished);
    mark();
    if (selected === null && id === null && wide() && cards.length > 0) select(cards[0].id, { focus: null, remember: false });
  }

  function step(by) {
    const ids = [...open.ids(), ...settled.ids()];
    if (ids.length === 0) return;
    const at = ids.indexOf(selected ?? place.card);
    select(ids[Math.min(ids.length - 1, Math.max(0, at === -1 ? 0 : at + by))]);
  }

  function onKey(event) {
    if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey) return;
    const at = event.target;
    if (at !== document.body && !root.contains(at)) return;
    if (at.closest("textarea, select, input:not([type=radio])")) {
      if (event.key !== "Escape") return;
      shown.el.focus({ preventScroll: true });
      return event.preventDefault();
    }
    if (event.key === "Enter" && at.matches(".option input:checked")) {
      event.preventDefault();
      if (!event.repeat) at.form.requestSubmit();
      return;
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
  const resize = new ResizeObserver(() => {
    if (wide() && selected === null && missing === null && open.ids().length) {
      select(open.ids()[0], { focus: null, remember: false });
    }
  });
  resize.observe(view);
  const ages = window.setInterval(() => {
    open.age();
    shown?.age();
  }, AGE_MS);
  document.addEventListener("keydown", onKey);
  return () => {
    if (view.dataset.pane === "list" || wide()) place.top = list.scrollTop;
    cancelAnimationFrame(drawing);
    resize.disconnect();
    open.disconnect();
    settled.disconnect();
    window.clearInterval(ages);
    document.removeEventListener("keydown", onKey);
    stop();
    shown?.leave();
  };
}
