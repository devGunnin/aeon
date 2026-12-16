import { assetGlyph, assetTitle, assetUrl, kindName, thumbnail, videoThumbnails } from "./asset.js";
import { assert, h, icon } from "./dom.js";
import { loadShelf, showAssets, state, subscribe } from "./state.js";

const LOCAL = /^(?:\.\/|\/(?!\/).*\/)?\.aeon\/assets\/(.+)$/;
const PUBLISHED = /^https?:\/\/[^/\\\s?#]+\/(orchestrator|[1-9]\d*)\/([^?#]+)(?:[?#]|$)/i;
const SHELF_FILE = /^(orchestrator|[1-9]\d*)\/(.+)$/;
// A path that may lie in Aeon's home; only the listed shelves' directory says where its owner starts.
const ABSOLUTE = /^\/(?!\/).*\/assets\/(?:orchestrator|[1-9]\d*)\/./;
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

/** `OWNER/FILE` inside the shelves' directory. */
function shelfFile(rest) {
  const match = SHELF_FILE.exec(rest);
  if (!match || !safePath(match[2])) return null;
  const owner = match[1] === "orchestrator" ? null : Number(match[1]);
  if (owner !== null && !Number.isSafeInteger(owner)) return null;
  return { owner, path: match[2], explicit: true };
}

/** A file named by its path in Aeon's home: the path names its shelf, whoever wrote it. */
function homeReference(target, encoded, local) {
  if (encoded && /[?#]/.test(target)) return null;
  const path = encoded ? decoded(target) : target;
  if (!path) return null;
  if (path.startsWith("$AEON_HOME/assets/")) return shelfFile(path.slice("$AEON_HOME/assets/".length));
  // A written-out home is resolved against the listed directory once it is known.
  const absolute = ABSOLUTE.test(path) || (local && path.startsWith("/"));
  return absolute ? { absolute: path, explicit: true } : null;
}

function senderReference(target, owner, encoded) {
  if (owner === undefined || (encoded && /[?#]/.test(target))) return null;
  const local = LOCAL.exec(target);
  if (local) return { owner, path: encoded ? decoded(local[1]) : local[1], explicit: true };
  const path = encoded ? decoded(target) : target;
  if (path && /^[^.\/][^:/\\<>\n]*\.[^./]+$/.test(path)) return { owner, path, explicit: false };
  return null;
}

function reference(target, owner, encoded) {
  const sender = senderReference(target, owner, encoded);
  const home = homeReference(target, encoded, sender?.explicit);
  // A home such as `/home/me/.aeon` also reads as a sender's `.aeon/assets`; the listed directory decides.
  if (home?.absolute && sender) return { ...home, otherwise: sender };
  if (sender) return sender;
  if (home) return home;
  const published = PUBLISHED.exec(target);
  if (!published || !URL.canParse(target)) return null;
  const url = new URL(target);
  if (url.username || url.password) return null;
  const itemId = published[1] === "orchestrator" ? null : Number(published[1]);
  if (itemId !== null && !Number.isSafeInteger(itemId)) return null;
  return { owner: itemId, path: decoded(published[2]), explicit: true, origin: url.origin };
}

/** What a reference names now: a path under the listed directory names its shelf, even if the file is missing. */
function named(ref) {
  assert(!ref.otherwise || ref.absolute, "only a written-out path has a second reading");
  if (!ref.absolute) return ref;
  const { loaded, dir } = state.shelfLink;
  if (!loaded || !dir) return null;
  assert(!dir.endsWith("/"), "the shelves' directory has no trailing slash");
  if (ref.absolute.startsWith(dir + "/")) return shelfFile(ref.absolute.slice(dir.length + 1));
  return ref.otherwise ?? null;
}

function safePath(path) {
  return Boolean(path) && path.split("/").every((part) => part && part !== "." && part !== "..");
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

function findShelf(ref, host, asked) {
  if (ref.origin && (!state.shelfLink.origin || ref.origin !== new URL(state.shelfLink.origin).origin)) return null;
  const { owner } = ref;
  const shelf = state.shelves.get(owner);
  if (!shelf && ref.explicit && state.shelfLink.more && state.items.has(owner) && !asked.has(owner)) {
    asked.add(owner);
    loadShelf(owner).catch((err) => { if (host.isConnected) host.title = err.message; });
  }
  return shelf;
}

function update(ref, target, shelf, videos) {
  const files = shelf && filesOf(shelf);
  const asset = files?.get(target?.path);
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
      if (ref.host.isConnected) {
        const target = named(ref);
        update(ref, target, target && findShelf(target, ref.host, asked), videos);
      } else {
        videos.unwatch(ref.host.querySelector("video"));
        refs.delete(ref);
      }
    }
  }

  let scheduled = false;
  function options(owner, report = null) {
    return { asset(target, label, fallback, encoded) {
      const ref = reference(target, owner, encoded);
      if (ref?.otherwise && !safePath(ref.otherwise.path)) delete ref.otherwise;
      if (!ref || (!ref.absolute && !safePath(ref.path))) return null;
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
