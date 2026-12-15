// The asset panel: what every agent published, beside whatever else is open. It docks where
// there is room for two surfaces and covers the view where there is not.

import { assetTitle, canRun, ownerOf } from "./asset.js";
import { assert, h, icon, iconButton, present, still, toast } from "./dom.js";
import { ownerName, shelfGrid, shelvesOf } from "./shelf-grid.js";
import { stage } from "./stage.js";
import { loadShelf, state, subscribe } from "./state.js";

const OPEN_KEY = "aeon.shelf";
const SEEN_KEY = "aeon.shelf.versions";
/** How long a picture may hold up the move that shows it. */
const PATIENCE_MS = 140;

/**
 * Changes the page with `update` and lets the browser blend the two states. `kind` picks, in
 * the style sheet, which parts move; the page itself is laid out once, not per frame.
 */
function transition(kind, update) {
  if (still() || !document.startViewTransition || document.hidden) return update();
  const root = document.documentElement;
  root.dataset.moving = kind;
  const move = document.startViewTransition(update);
  const settle = () => { if (root.dataset.moving === kind) delete root.dataset.moving; };
  move.finished.then(settle, settle);
  // Rejects when a newer move takes over; `update` has run all the same.
  move.ready.catch(() => {});
}

/** Which of the assets `listed()` gives the operator has not had in front of them yet. */
function seenMarks(listed) {
  // Told by version, not by time: what is moved onto a shelf keeps its old one.
  const version = (asset) => asset.src ?? asset.id;
  const stored = window.localStorage.getItem(SEEN_KEY);
  let seen = stored === null ? null : new Set(JSON.parse(stored));
  const unseen = (asset) => seen !== null && !asset.writing && !seen.has(version(asset));

  function see(assets) {
    const fresh = assets.filter(unseen);
    if (fresh.length === 0) return;
    for (const asset of fresh) seen.add(version(asset));
    // What no shelf lists any more is forgotten.
    seen = new Set(listed().map(version).filter((name) => seen.has(name)));
    window.localStorage.setItem(SEEN_KEY, JSON.stringify([...seen]));
  }

  return {
    unseen,
    see,
    isNew: (asset) => asset.writing || unseen(asset),
    /** On the very first visit everything would be new, so nothing is. */
    begin() {
      if (seen !== null) return;
      seen = new Set();
      window.localStorage.setItem(SEEN_KEY, "[]");
      see(listed());
    },
  };
}

function ownerPicker(onScope) {
  const select = h("select", { "aria-label": "Show assets of", onchange: () => {
    onScope(select.value === "all" ? "all" : select.value === "orchestrator" ? null : Number(select.value));
  } });
  const label = h("span");
  let listed = "";
  return {
    el: h("label.scope", {}, label, icon("next", 14), select),
    show(scope) {
      const name = (shelf) => (shelf.item_id === null ? "Orchestrator" : `#${shelf.item_id} ${ownerName(shelf)}`);
      const options = shelvesOf("all").map((shelf) => [String(shelf.item_id ?? "orchestrator"), name(shelf)]);
      const value = scope === "all" ? "all" : String(scope ?? "orchestrator");
      if (value !== "all" && !options.some(([id]) => id === value)) {
        options.unshift([value, scope === null ? "Orchestrator" : `#${scope} ${state.items.get(scope)?.title ?? ""}`]);
      }
      options.unshift(["all", "All assets"]);
      const signature = JSON.stringify(options);
      // Rebuilding the options would close a list the operator has open.
      if (signature !== listed) select.replaceChildren(...options.map(([id, text]) => h("option", { value: id }, text)));
      listed = signature;
      select.value = value;
      label.textContent = select.selectedOptions[0].textContent;
    },
  };
}

/**
 * Runs the panel in `panel`, opened by `toggle`; `view` is the surface it shares the page with.
 */
export function mountShelf(panel, toggle, view) {
  assert(panel && toggle && view, "the panel has its hosts");
  const narrow = window.matchMedia("(max-width: 1199px)");
  const listed = () => [...state.shelves.values()].flatMap((shelf) => shelf.assets);
  const marks = seenMarks(listed);
  /**
   * The whole state of the panel: `render` draws nothing else. `asset` is the file on the stage,
   * as `{ id, running }`.
   */
  const now = { open: false, wide: false, scope: "all", asset: null };
  let opener = null;

  const picker = ownerPicker((scope) => scopeTo(scope));
  const title = h("span.stage-title");
  const back = h("button.stage-back", { type: "button", "aria-label": "Back to all assets", onclick: () => closeAsset() }, icon("back", 16), title);
  const widen = iconButton("expand", "Expand", { onclick: () => transition("panel", () => { now.wide = !now.wide; render(); }) });
  const stop = h("button.button.stop", { type: "button", onclick: () => run(false) }, icon("stop", 13), "Stop");
  const close = iconButton("close", "Close assets", { onclick: () => closePanel() });
  const bar = h("header.shelf-bar", {}, picker.el, back, h("div.inline", {}, stop, widen, close));
  const about = h("div.shelf-about");
  const groups = h("div.shelf-groups");
  const list = h("div.shelf-list", {}, about, groups);
  const show = stage({ onStep: (step) => stepTo(step), onRun: () => run(true) });
  const badge = h("small");
  const unread = h("span.unread", {}, "Assets");
  const grid = shelfGrid(groups, { onOpen: (id) => openAsset(id), onScope: (owner) => scopeTo(owner) });
  panel.replaceChildren(bar, h("div.shelf-body", {}, list, show.el));
  toggle.replaceChildren(icon("assets", 19), unread, badge);
  toggle.disabled = false;

  const running = () => now.asset?.running ?? false;
  // A running file can take the focus, so it never shares the screen with the chat's composer.
  const covering = () => now.wide || narrow.matches || running();
  const siblings = () => {
    const shelf = now.asset === null ? null : state.shelves.get(ownerOf(now.asset));
    return shelf?.assets ?? [];
  };
  const shown = () => siblings().find((asset) => asset.id === now.asset?.id) ?? null;

  function explain() {
    const { loaded, origin, error, more } = state.shelfLink;
    const empty = shelvesOf(now.scope).length === 0;
    const item = typeof now.scope === "number" ? state.items.get(now.scope) : null;
    const said = (heading, text) => h("div.shelf-empty", {}, h("h3", {}, heading), h("p", {}, text));
    const cut = shelvesOf(now.scope).filter((shelf) => shelf.truncated);
    const names = (shelves) => shelves.map((shelf) => shelf.item_id === null ? "Orchestrator" : `#${shelf.item_id}`).join(", ");
    const recent = names(cut.filter((shelf) => !shelf.scan_incomplete));
    const partial = names(cut.filter((shelf) => shelf.scan_incomplete));
    about.replaceChildren(...present([
      error && said("The assets could not be loaded.", `${error}. They are read again when the connection comes back.`),
      loaded && !origin && said("Agent files cannot be shown at this address.",
        "Set asset_origin to a separate address that your proxy forwards to the asset listener printed by aeon serve. See the README for setup."),
      !error && !loaded && said("Loading…", ""),
      loaded && !error && empty && said(item ? "Nothing here yet." : "No assets yet.",
        "Whatever an agent writes to .aeon/assets/ in its worktree appears here as it works."),
      item && window.location.hash !== `#/item/${item.id}` && h("a.shelf-item.inline", { href: `#/item/${item.id}` }, `Open item #${item.id}`, icon("next", 14)),
      more && now.scope === "all" && h("p.asset-note", {}, "Older shelves may be missing. Open an item to see its assets."),
      partial && h("p.asset-note", {}, `Incomplete scan (${partial}). Some files may be missing, including new ones.`),
      recent && h("p.asset-note", {}, `Only the most recent files are listed for ${recent}.`),
    ]));
  }

  function layout() {
    const cover = now.open && covering();
    document.body.dataset.shelf = !now.open ? "closed" : cover ? "cover" : "dock";
    panel.hidden = !now.open;
    view.inert = cover;
    toggle.setAttribute("aria-expanded", String(now.open));
    stop.hidden = !running();
    widen.hidden = narrow.matches || running();
    widen.title = now.wide ? "Dock beside the view" : "Expand";
    widen.setAttribute("aria-label", widen.title);
    widen.replaceChildren(icon(now.wide ? "shrink" : "expand"));
  }

  function count() {
    const unseen = listed().filter(marks.unseen).length;
    const text = unseen > 99 ? "99+" : String(unseen || "");
    if (badge.textContent === text) return;
    badge.textContent = text;
    toggle.dataset.unseen = unseen > 0 ? "yes" : "no";
    toggle.setAttribute("aria-label", unseen > 0 ? `Assets, ${unseen} new` : "Assets");
  }

  function render({ step = 0, arriving = false } = {}) {
    const { loaded } = state.shelfLink;
    if (loaded) marks.begin();
    // A published file can be withdrawn while it is on the stage.
    const asset = shown();
    if (asset === null && now.asset) {
      // The tile has gone too. Keep keyboard users in the panel without taking focus from chat.
      if (panel.contains(document.activeElement)) close.focus({ preventScroll: true });
      toast("The open file is no longer listed.");
      now.asset = null;
    } else if (asset && !asset.writing && !canRun(asset)) now.asset.running = false;
    layout();
    show.el.hidden = asset === null;
    list.inert = asset !== null;
    picker.el.hidden = asset !== null;
    back.hidden = asset === null;
    if (asset) {
      title.textContent = assetTitle(asset);
      title.title = asset.path;
      show.show(asset, siblings(), { step, running: running() });
    } else {
      show.clear();
    }
    if (now.open) {
      picker.show(now.scope);
      panel.dataset.scope = now.scope === "all" ? "all" : "one";
      explain();
      grid.render(now.scope, { arriving: arriving && asset === null, isNew: marks.isNew });
      // Until every shelf is known, marking one would forget the marks of the others.
      if (loaded) marks.see(asset === null ? grid.shown() : [asset]);
      grid.countNew(marks.unseen);
    }
    count();
  }

  function openPanel(scope = now.scope) {
    const changes = !now.open || scope !== now.scope || now.asset !== null;
    if (!changes) return;
    transition(now.open ? "scope" : "panel", () => {
      Object.assign(now, { open: true, scope, asset: null });
      render();
      list.scrollTop = 0;
      if (covering()) close.focus({ preventScroll: true });
    });
    window.localStorage.setItem(OPEN_KEY, "open");
  }

  function closePanel() {
    const returning = panel.contains(document.activeElement);
    const target = opener?.isConnected ? opener : toggle;
    opener = null;
    transition("panel", () => {
      Object.assign(now, { open: false, wide: false, asset: null });
      render();
      grid.settle(marks.isNew);
      if (returning) target.focus({ preventScroll: true });
    });
    window.localStorage.setItem(OPEN_KEY, "closed");
  }

  function scopeTo(scope) {
    transition("scope", () => {
      now.scope = scope;
      render();
      list.scrollTop = 0;
    });
  }

  /** Names the tile for the move between it and the stage. */
  function mark(tile) {
    for (const old of panel.querySelectorAll("[data-morph]")) delete old.dataset.morph;
    if (tile) tile.querySelector(".thumb").dataset.morph = "yes";
  }

  function openAsset(id, scope = now.scope, trigger = null) {
    const siblings = state.shelves.get(ownerOf({ id }))?.assets;
    if (!siblings?.some((asset) => asset.id === id)) return;
    assert(now.open || trigger, "opening a file from outside the shelf needs an opener");
    assert(scope === "all" || scope === ownerOf({ id }), "the scope contains the opened file");
    const tile = grid.tile(id);
    mark(tile);
    transition(now.open ? "stage" : "panel", async () => {
      if (trigger) opener = trigger;
      Object.assign(now, { open: true, scope, asset: { id, running: false } });
      render();
      if (trigger) list.scrollTop = 0;
      mark(null);
      if (tile) delete tile.dataset.fresh;
      show.el.focus({ preventScroll: true });
      const patience = new Promise((resolve) => window.setTimeout(resolve, PATIENCE_MS));
      await Promise.race([show.ready(), patience]);
    });
    if (trigger) window.localStorage.setItem(OPEN_KEY, "open");
  }

  function closeAsset() {
    const tile = grid.tile(now.asset.id);
    transition("stage", () => {
      now.asset = null;
      render();
      tile?.scrollIntoView({ block: "nearest" });
      mark(tile);
      tile?.focus({ preventScroll: true });
    });
  }

  function stepTo(step) {
    const all = siblings();
    const to = all[all.findIndex((asset) => asset.id === now.asset.id) + step];
    if (!to) return;
    now.asset = { id: to.id, running: false };
    render({ step });
  }

  /** Runs the file on the stage, over the view, or puts the still back in its place. */
  function run(on) {
    const id = now.asset.id;
    transition("panel", () => {
      if (now.asset?.id !== id) return;
      now.asset.running = on;
      render();
      (on ? stop : show.el).focus({ preventScroll: true });
    });
  }

  function onKey(event) {
    if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
    const typing = event.target.closest("select, video, input");
    if (event.key === "Escape") {
      if (running()) run(false);
      else if (now.asset !== null) closeAsset();
      else closePanel();
    } else if (now.asset !== null && !typing && !show.zoomed() && event.key === "ArrowLeft") stepTo(-1);
    else if (now.asset !== null && !typing && !show.zoomed() && event.key === "ArrowRight") stepTo(1);
    else return;
    event.preventDefault();
  }

  async function showItem({ itemId: id, assetId, trigger }) {
    if (assetId !== null) return openAsset(assetId, id, trigger);
    if (!state.shelves.has(id) && state.shelfLink.more) {
      try {
        await loadShelf(id);
      } catch (err) {
        toast(`Could not load the assets of #${id}: ${err.message}`, "error");
        return;
      }
    }
    openPanel(id);
  }

  toggle.addEventListener("click", () => (now.open ? closePanel() : openPanel("all")));
  panel.addEventListener("keydown", onKey);
  // A covered view is one the operator cannot see: following a link uncovers it.
  window.addEventListener("hashchange", () => {
    if (now.open && covering()) closePanel();
    else if (now.open) explain();
  });
  narrow.addEventListener("change", () => render());
  subscribe("assets", (asked) => {
    // An old shelf that was asked for holds no news.
    if (asked !== undefined) marks.see(listed().filter((asset) => ownerOf(asset) === asked));
    render({ arriving: now.open });
  });
  subscribe("items", () => { if (now.open) picker.show(now.scope); });
  subscribe("show-assets", showItem);
  now.open = window.localStorage.getItem(OPEN_KEY) === "open" && !narrow.matches;
  render();
}
