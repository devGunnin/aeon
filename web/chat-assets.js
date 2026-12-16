import { assetGlyph, assetTitle, assetUrl, kindName, thumbnail, videoThumbnails } from "./asset.js";
import { assert, h, icon } from "./dom.js";
import { loadShelf, showAssets, state, subscribe } from "./state.js";

const LOCAL = /^(?:\.\/|\/(?!\/).*\/)?\.aeon\/assets\/(.+)$/;
const PUBLISHED = /^https?:\/\/[^/\\\s?#]+\/(orchestrator|[1-9]\d*)\/([^?#]+)(?:[?#]|$)/i;
// A shelf's path in Aeon's home names its owner, written with `$AEON_HOME` or as agents see it.
const HOME = /^(\$AEON_HOME|\/.+?)\/assets\/(orchestrator|[1-9]\d*)\/(.+)$/;
const indexed = new WeakMap();

function decoded(path) {
  if (/%2f/i.test(path)) return null;
  try {
    return decodeURIComponent(path);
  } catch (err) {
    if (err instanceof URIError) return null;
    throw err;
  }
}

/** A file named by its path in Aeon's home: the path names its shelf, whoever wrote it. */
function homeReference(target, encoded) {
  if (encoded && /[?#]/.test(target)) return null;
  const match = HOME.exec(encoded ? decoded(target) ?? "" : target);
  if (!match) return null;
  const owner = match[2] === "orchestrator" ? null : Number(match[2]);
  if (owner !== null && !Number.isSafeInteger(owner)) return null;
  // A written-out home must be this Aeon's: findShelf compares it with the listed directory.
  return { owner, path: match[3], explicit: true, home: match[1] === "$AEON_HOME" ? null : match[1] };
}

function reference(target, owner, encoded) {
  if (owner !== undefined && !(encoded && /[?#]/.test(target))) {
    const local = LOCAL.exec(target);
    if (local) return { owner, path: encoded ? decoded(local[1]) : local[1], explicit: true };
    const path = encoded ? decoded(target) : target;
    if (path && /^[^.\/][^:/\\<>\n]*\.[^./]+$/.test(path)) return { owner, path, explicit: false };
  }
  const home = homeReference(target, encoded);
  if (home) return home;
  const published = PUBLISHED.exec(target);
  if (!published || !URL.canParse(target)) return null;
  const url = new URL(target);
  if (url.username || url.password) return null;
  const itemId = published[1] === "orchestrator" ? null : Number(published[1]);
  if (itemId !== null && !Number.isSafeInteger(itemId)) return null;
  return { owner: itemId, path: decoded(published[2]), explicit: true, origin: url.origin };
}

function filesOf(shelf) {
  if (!indexed.has(shelf)) {
    const files = new Map(shelf.assets.map((asset) => [asset.path, asset]));
    assert(files.size === shelf.assets.length, "each path occurs once on its shelf");
    const owner = shelf.item_id ?? "orchestrator";
    assert(shelf.assets.every(({ path, id }) => id === owner + "/" + path), "asset IDs are scoped to their shelf");
    indexed.set(shelf, files);
  }
  return indexed.get(shelf);
}

function card(asset, preview, owner, label, watch) {
  const name = label || assetTitle(asset);
  const button = h("button.chat-asset", {
    type: "button", title: asset.path, "aria-label": "Open " + name + " in Assets",
    onclick: () => showAssets(owner, asset.id, button),
  }, preview && h("span.chat-asset-preview", {}, thumbnail(preview, watch)),
  h("span.chat-asset-label", {}, preview ? icon("assets", 16) : assetGlyph(asset),
    h("span.chat-asset-name", {}, name),
    h("span.chat-asset-kind", {}, kindName(asset))));
  return button;
}

function findShelf(ref, asked) {
  if (ref.origin && (!state.shelfLink.origin || ref.origin !== new URL(state.shelfLink.origin).origin)) return null;
  if (ref.home && ref.home + "/assets" !== state.shelfLink.dir) return null;
  const { owner } = ref;
  const shelf = state.shelves.get(owner);
  if (!shelf && ref.explicit && state.shelfLink.more && state.items.has(owner) && !asked.has(owner)) {
    asked.add(owner);
    loadShelf(owner).catch((err) => { if (ref.host.isConnected) ref.host.title = err.message; });
  }
  return shelf;
}

function update(ref, shelf, videos) {
  const files = shelf && filesOf(shelf);
  const asset = files?.get(ref.path);
  const page = asset?.kind === "pdf" ? files.get(asset.path + ".preview.png") : null;
  const candidate = page?.kind === "image" ? page : asset;
  const preview = ["image", "video"].includes(candidate?.kind) && assetUrl(candidate) ? candidate : null;
  const version = asset ? JSON.stringify([asset.id, asset.kind, asset.title, preview?.src, state.shelfLink.origin]) : null;
  if (version === ref.version) return;
  ref.version = version;
  const focused = ref.host.contains(document.activeElement);
  videos.unwatch(ref.host.querySelector("video"));
  const next = asset ? card(asset, preview, shelf.item_id, ref.label, videos.watch) : ref.fallback;
  ref.host.replaceChildren(...(next ? [next] : []));
  ref.host.hidden = !next;
  if (focused && asset) next.focus({ preventScroll: true });
}

/** Resolves the transcript's references as shelves arrive, without rebuilding the messages. */
export function chatAssets() {
  const refs = new Set();
  const asked = new Set();
  const videos = videoThumbnails();

  function refresh() {
    for (const ref of refs) {
      if (ref.host.isConnected) update(ref, findShelf(ref, asked), videos);
      else {
        videos.unwatch(ref.host.querySelector("video"));
        refs.delete(ref);
      }
    }
  }

  let scheduled = false;
  function options(owner, report = null) {
    return { asset(target, label, fallback, encoded) {
      const ref = reference(target, owner, encoded);
      if (!ref?.path || ref.path.split("/").some((part) => !part || part === "." || part === "..")) return null;
      ref.fallback = report ? null : fallback;
      ref.host = h("span.chat-asset-ref", { hidden: Boolean(report) }, ref.fallback);
      ref.label = label;
      ref.version = null;
      report?.append(ref.host);
      refs.add(ref);
      if (!scheduled) {
        scheduled = true;
        queueMicrotask(() => {
          scheduled = false;
          refresh();
        });
      }
      return report ? document.createTextNode("") : ref.host;
    } };
  }

  const stop = subscribe("assets", refresh);
  const reconnect = subscribe("online", (online) => { if (online) asked.clear(); });
  return {
    options,
    destroy() {
      stop();
      reconnect();
      videos.disconnect();
      refs.clear();
    },
  };
}
