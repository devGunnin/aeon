// The shelf's tiles, a group per item. Tiles are kept and moved rather than rebuilt, so a
// file that arrives while the operator watches slides in among the ones already there.

import { assetTitle, kindName, thumbnail } from "./asset.js";
import { clock, EASE, h, icon, present, still } from "./dom.js";
import { state } from "./state.js";

/** Two rows of the widest grid; the style sheet hides what is past two rows of a narrower one. */
const PREVIEW = 12;

/** Orchestrator first, then the newest item: an order that arrivals do not upset. */
export function shelvesOf(scope) {
  if (scope !== "all") return present([state.shelves.get(scope)]);
  const rank = (shelf) => shelf.item_id ?? Infinity;
  return [...state.shelves.values()].sort((a, b) => (rank(a) < rank(b) ? 1 : -1));
}

export function ownerName(shelf) {
  if (shelf.item_id === null) return "Orchestrator";
  return state.items.get(shelf.item_id)?.title ?? shelf.title ?? "";
}

function paintThumb(tile, asset, watch) {
  const { thumb } = tile;
  const next = h("div.thumb-layer", {}, thumbnail(asset, watch));
  const old = [...thumb.children];
  thumb.append(next);
  if (old.length === 0) return;
  // The new version fades in over the old one, once it has something to show.
  const media = next.querySelector("img, video");
  const reveal = () => {
    const fade = still() ? null : next.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: "ease-out" });
    const clear = () => old.forEach((layer) => layer.remove());
    if (fade) fade.finished.then(clear, clear);
    else clear();
  };
  if (media) media.addEventListener(media.tagName === "IMG" ? "load" : "loadeddata", reveal, { once: true });
  else reveal();
}

function tileFor(asset, onOpen) {
  const thumb = h("div.thumb");
  const name = h("span.tile-name");
  const meta = h("span.tile-meta");
  const button = h("button.tile", { type: "button", dataset: { asset: asset.id }, onclick: () => onOpen(asset.id) },
    thumb, h("span.tile-line", {}, name, h("i.tile-fresh", { "aria-label": "new", role: "img" })), meta);
  return { el: h("li", {}, button), button, thumb, name, meta, asset: null };
}

function showAsset(tile, asset, watch) {
  const last = tile.asset;
  tile.asset = asset;
  tile.button.dataset.state = asset.problem ? "problem" : asset.writing ? "writing" : "ready";
  tile.name.textContent = assetTitle(asset);
  tile.button.title = assetTitle(asset) === asset.path ? asset.path : `${asset.title}\n${asset.path}`;
  tile.meta.textContent = asset.problem ?? (asset.writing ? "Writing…" : `${kindName(asset)} · ${clock(asset.modified_at)}`);
  // While a file is rewritten its last version stays up.
  if (asset.writing && last) return;
  if (!last || last.src !== asset.src || last.writing || last.excerpt !== asset.excerpt) paintThumb(tile, asset, watch);
}

function groupFor(shelf, onScope) {
  const title = h("span.group-title");
  const count = h("span.count");
  const fresh = h("span.group-new");
  const label = shelf.item_id === null ? null : h("span.ref", {}, `#${shelf.item_id}`);
  const head = h("button.group-head", { type: "button", onclick: () => onScope(shelf.item_id) }, label, title, fresh, count, icon("next", 14));
  const list = h("ul.tiles");
  return { el: h("section.shelf-group", {}, h("h3", {}, head), list), title, fresh, count, list, tiles: new Map() };
}

/** Puts `nodes` into `host` in order, touching only those out of place. */
function arrange(host, nodes) {
  let at = host.firstElementChild;
  for (const node of nodes) {
    if (node === at) at = at.nextElementSibling;
    else host.insertBefore(node, at);
  }
  while (at) {
    const next = at.nextElementSibling;
    at.remove();
    at = next;
  }
}

/** Moves what changed place from where it was, by transform alone. */
function slide(places) {
  const moves = [];
  for (const [el, was] of places) {
    if (!el.isConnected) continue;
    for (const animation of el.getAnimations()) animation.cancel();
    const is = el.getBoundingClientRect();
    if (is.width === 0 || (was.left === is.left && was.top === is.top)) continue;
    if (Math.min(is.top, was.top) > window.innerHeight || Math.max(is.bottom, was.bottom) < 0) continue;
    moves.push([el, was.left - is.left, was.top - is.top]);
  }
  for (const [el, x, y] of moves) {
    el.animate([{ transform: `translate(${x}px, ${y}px)` }, { transform: "none" }], { duration: 320, easing: EASE });
  }
}

function lazyVideos() {
  const starts = new WeakMap();
  const near = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      if (!isIntersecting) continue;
      near.unobserve(target);
      starts.get(target)();
    }
  }, { rootMargin: "200px" });
  return (video, start) => {
    starts.set(video, start);
    near.observe(video);
  };
}

/**
 * The grid in `host`. `render(scope, { arriving, isNew })` shows the shelves of `scope`;
 * with `arriving`, changes move into place instead of appearing.
 */
export function shelfGrid(host, { onOpen, onScope }) {
  const groups = new Map();
  const watch = lazyVideos();

  function fillGroup(group, shelf, limit, isNew) {
    group.title.textContent = ownerName(shelf);
    group.count.textContent = shelf.assets.length;
    const listed = shelf.assets.slice(0, limit);
    const added = [];
    const keep = new Set(listed.map((asset) => asset.id));
    for (const id of group.tiles.keys()) if (!keep.has(id)) group.tiles.delete(id);
    for (const asset of listed) {
      let tile = group.tiles.get(asset.id);
      if (!tile) {
        tile = tileFor(asset, onOpen);
        group.tiles.set(asset.id, tile);
        added.push(tile.el);
      }
      if (tile.asset !== asset) {
        if (isNew(asset)) tile.button.dataset.fresh = "yes";
        showAsset(tile, asset, watch);
      }
    }
    arrange(group.list, listed.map((asset) => group.tiles.get(asset.id).el));
    return added;
  }

  function render(scope, { arriving = false, isNew }) {
    const shelves = shelvesOf(scope);
    const places = new Map();
    const moving = arriving && !still();
    if (moving) {
      for (const el of host.querySelectorAll(".tiles > li, .group-head")) places.set(el, el.getBoundingClientRect());
    }
    const added = [];
    const owners = new Set(shelves.map((shelf) => shelf.item_id));
    for (const owner of groups.keys()) if (!owners.has(owner)) groups.delete(owner);
    for (const shelf of shelves) {
      if (!groups.has(shelf.item_id)) groups.set(shelf.item_id, groupFor(shelf, onScope));
      added.push(...fillGroup(groups.get(shelf.item_id), shelf, scope === "all" ? PREVIEW : Infinity, isNew));
    }
    arrange(host, shelves.map((shelf) => groups.get(shelf.item_id).el));
    if (!moving) return;
    slide(places);
    for (const el of added) {
      el.animate([{ opacity: 0, transform: "scale(.94)" }, { opacity: 1, transform: "none" }],
        { duration: 320, easing: EASE, delay: 60, fill: "backwards" });
    }
  }

  return {
    render,
    tile(id) {
      for (const group of groups.values()) if (group.tiles.has(id)) return group.tiles.get(id).button;
      return null;
    },
    /** The assets with a tile on the page: the style sheet leaves out those past the second row. */
    shown() {
      const tiles = [...groups.values()].flatMap((group) => [...group.tiles.values()]);
      return tiles.filter((tile) => tile.el.offsetWidth > 0).map((tile) => tile.asset);
    },
    /** Says of each group how many of its assets `unseen` still holds for. */
    countNew(unseen) {
      for (const [owner, group] of groups) {
        const count = state.shelves.get(owner).assets.filter(unseen).length;
        group.fresh.textContent = count > 0 ? `${count} new` : "";
      }
    },
    /** Takes the mark off the tiles that are not new any more. */
    settle(isNew) {
      for (const { tiles } of groups.values()) {
        for (const tile of tiles.values()) if (!isNew(tile.asset)) delete tile.button.dataset.fresh;
      }
    },
  };
}
