// One published file: what it is called, its thumbnail, and the view that shows it in full.
// Agent files are untrusted. They are loaded from an origin of their own, and what can run
// code does so only when asked to, in a sandboxed frame; never add `allow-same-origin` there.

import { addDiff } from "./diff.js";
import { assert, h, icon, present } from "./dom.js";
import { jsonTree } from "./json.js";
import { addMarkdown, markdown } from "./markdown.js";
import { state } from "./state.js";

const TEXT_BYTES = 512 * 1024;
/** Plain text that is added in one go. */
const PART_CHARS = 16 * 1024;
const NAMES = { md: "Markdown", markdown: "Markdown", diff: "Diff", patch: "Diff", webp: "WebP" };
const GLYPHS = { image: "assets", video: "play", pdf: "pdf", html: "page", diff: "branch" };
/** Just past the start: many recordings open on an empty frame. */
const POSTER_AT = "#t=0.1";

/** Where the file is served, or null while it cannot be shown. */
export function assetUrl(asset) {
  const { origin } = state.shelfLink;
  if (!asset.src || !origin || !URL.canParse(asset.src, `${origin}/`)) return null;
  const base = new URL(origin);
  const url = new URL(asset.src, `${origin}/`);
  return url.protocol === base.protocol && url.origin === base.origin ? url.href : null;
}

export function assetTitle(asset) {
  return asset.title || asset.path;
}

export function kindName(asset) {
  const extension = asset.path.split("/").pop().match(/[^.]\.([^.]{1,5})$/)?.[1].toLowerCase();
  if (!extension) return asset.kind === "text" ? "Text" : "File";
  return NAMES[extension] ?? extension.toUpperCase();
}

/** Whether opening the file runs an agent's code: a page's scripts, or those in a PDF. */
export function canRun(asset) {
  return Boolean(assetUrl(asset)) && (asset.kind === "html" || (asset.kind === "pdf" && navigator.pdfViewerEnabled));
}

/** Marks a picture or a frame once it has something to show; its fade-in is in the style sheet. */
function revealed(el, event, onError) {
  el.addEventListener(event, () => { el.dataset.loaded = "yes"; }, { once: true });
  el.addEventListener("error", onError, { once: true });
  return el;
}

/** Resolves once `el` has something to show, or never will. */
function settled(el, event) {
  return new Promise((resolve) => {
    for (const type of [event, "error"]) el.addEventListener(type, resolve, { once: true });
  });
}

/** A vector drawing: its size is the reader's choice, and cropping it loses its meaning. */
function isDrawing(asset) {
  return asset.kind === "image" && kindName(asset) === "SVG";
}

export function assetGlyph(asset) {
  return h("span.glyph", {}, icon(GLYPHS[asset.kind] ?? "file", 26));
}

function excerpt(asset) {
  const text = asset.excerpt;
  // Too small for pictures here; the file itself shows them.
  if (asset.kind === "markdown") return h("div.excerpt.prose", { inert: true }, markdown(text, { image: () => h("span") }));
  if (asset.kind !== "diff") return h("pre.excerpt", {}, text);
  const tone = { "+": "add", "-": "remove" };
  return h("pre.excerpt", {}, text.split("\n").map((line) => h(`span.${tone[line[0]] ?? "context"}`, {}, `${line}\n`)));
}

/** The tile's picture. `watch` starts loading a video when its tile comes near the screen. */
export function thumbnail(asset, watch) {
  const url = assetUrl(asset);
  if (asset.excerpt) return excerpt(asset);
  if (!url || !["image", "video"].includes(asset.kind)) return assetGlyph(asset);
  const fail = (event) => event.target.replaceWith(assetGlyph(asset));
  if (asset.kind === "image") {
    return revealed(h("img", { alt: "", loading: "lazy", decoding: "async", crossorigin: "anonymous", src: url,
      "data-whole": isDrawing(asset) }), "load", fail);
  }
  const video = h("video", { muted: true, playsinline: true, preload: "metadata", crossorigin: "anonymous", tabindex: "-1" });
  watch(video, () => { video.src = url + POSTER_AT; });
  return revealed(video, "loadeddata", fail);
}

/** Starts loading video thumbnails as they come near the screen. */
export function videoThumbnails() {
  const starts = new WeakMap();
  const near = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      if (!isIntersecting) continue;
      near.unobserve(target);
      if (target.isConnected) starts.get(target)();
    }
  }, { rootMargin: "200px" });
  return {
    watch(video, start) {
      starts.set(video, start);
      near.observe(video);
    },
    unwatch(video) { if (video) near.unobserve(video); },
    disconnect: () => near.disconnect(),
  };
}

async function readText(url, signal) {
  const response = await fetch(url, { signal, credentials: "omit" });
  if (!response.ok) throw new Error(`the daemon answered ${response.status}`);
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let [text, size] = ["", 0];
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return { text: text + decoder.decode(), cut: false };
    size += value.length;
    text += decoder.decode(value, { stream: true });
    if (size < TEXT_BYTES) continue;
    await reader.cancel();
    return { text, cut: true };
  }
}

/** Pictures beside a Markdown file are shown; anything off the asset origin stays a link. */
function pictureBeside(url) {
  return (path, label) => {
    const target = URL.canParse(path, url) ? new URL(path, url) : null;
    if (target?.origin !== new URL(url).origin) return null;
    return h("img", { alt: label, src: target.href, crossorigin: "anonymous", decoding: "async" });
  };
}

function* addPlain(host, text) {
  for (let from = 0; from < text.length;) {
    const end = text.indexOf("\n", from + PART_CHARS);
    const to = end < 0 ? text.length : end + 1;
    host.append(h("pre.plain", {}, text.slice(from, to)));
    from = to;
    yield;
  }
}

/** Adds `text` to `pane` in steps: a file can take seconds to show, and the page must not. */
function addText(pane, asset, text, url) {
  if (asset.kind === "markdown") {
    const repo = state.shelves.get(ownerOf(asset))?.repo ?? null;
    const prose = h("div.prose");
    pane.append(prose);
    return addMarkdown(prose, text, { repo, image: pictureBeside(url) });
  }
  if (asset.kind === "diff" && text.trim()) return addDiff(pane, text);
  return addPlain(pane, text);
}

export function ownerOf(asset) {
  const name = asset.id.slice(0, asset.id.indexOf("/"));
  return name === "orchestrator" ? null : Number(name);
}

async function fillText(pane, asset, url, signal) {
  const { text, cut } = await readText(url, signal);
  if (text === "") return pane.replaceChildren(message("This file is empty."));
  if (cut) pane.append(h("p.asset-note", {}, "The first 512 KB. Download the file for the rest."));
  if (asset.kind === "json" && !cut) {
    try {
      return pane.append(jsonTree(JSON.parse(text)));
    } catch (err) {
      pane.append(h("p.asset-note", {}, `Not valid JSON, shown as text: ${err.message}`));
    }
  }
  const steps = addText(pane, asset, text, url);
  while (!signal.aborted && !steps.next().done) {
    // Lays each step out by itself: while a view transition holds rendering up they would add up.
    void pane.offsetHeight;
    await new Promise((resolve) => window.setTimeout(resolve));
  }
}

function message(text, ...more) {
  return h("div.asset-message", {}, h("p", {}, text), ...more);
}

function frame(asset, url, running) {
  // A PDF opens in the browser's own viewer, which refuses to run in a sandbox.
  const sandbox = asset.kind === "pdf" ? null : running ? "allow-scripts" : "";
  return h("iframe", { src: url, title: assetTitle(asset), sandbox, referrerpolicy: "no-referrer", allow: "" });
}

/** A page as it stands, without its scripts and animations: it costs the view around it nothing. */
export function stillPage(asset) {
  assert(asset.kind === "html" && assetUrl(asset), "only a page that can be reached is shown in place");
  const page = frame(asset, `${assetUrl(asset)}&still=1`, false);
  return revealed(page, "load", () => page.replaceWith(message(`${asset.path} could not be loaded.`)));
}

/** A page or a PDF: running when asked to, else a page without its scripts or words in place of a PDF. */
function runnable(asset, url, running, onRun, refused) {
  const run = (label) => h("button.button.asset-run", { type: "button", onclick: onRun }, icon("play", 13), label);
  if (asset.kind === "pdf" && !running) {
    const why = h("p", {}, "A PDF can run code, so it opens in a view of its own.");
    return { nodes: [h("div.asset-message", {}, assetGlyph(asset), why, run("Open"))], ready: Promise.resolve() };
  }
  const page = revealed(frame(asset, url, running), "load", refused);
  const note = !running && h("div.still-note", {}, h("p", {}, "Shown without its scripts."), run("Run page"));
  return { nodes: present([h("div.asset-surface", {}, page), note]), ready: settled(page, "load") };
}

/**
 * Shows an asset in full. `ready` settles when there is something to see. An agent's code runs
 * only with `running`: it can take the focus, and with it what the operator types elsewhere.
 * `.asset-surface` is exactly as large as what it holds: a place on it, as a fraction of its
 * size, is the same place on the file at any zoom.
 */
export function assetView(asset, { signal, onFacts, running, onRun }) {
  assert(signal instanceof AbortSignal, "an asset view can be stopped");
  const url = assetUrl(asset);
  const el = h("div.asset-view", { dataset: { kind: asset.kind, asset: asset.id } });
  const fail = (why) => el.replaceChildren(message(`This file could not be shown: ${why}`));
  const done = (node, ready = Promise.resolve()) => {
    el.append(node);
    return { el, ready };
  };
  if (asset.problem && !url) return done(message(asset.problem));
  if (asset.writing) return done(message("Still being written."));
  if (!url) return done(message("Agent files cannot be reached from this address."));

  const refused = () => fail("the browser cannot read it.");
  if (asset.kind === "image") {
    const image = h("img", { alt: assetTitle(asset), crossorigin: "anonymous", decoding: "async", src: url, "data-whole": isDrawing(asset) });
    revealed(image, "load", refused);
    // A picture that cannot be decoded also fires `error`, which says so in its place.
    const ready = image.decode().then(() => {
      image.style.setProperty("--ratio", image.naturalWidth / image.naturalHeight);
      if (!isDrawing(asset)) onFacts(`${image.naturalWidth} × ${image.naturalHeight}`);
    }, () => {});
    return done(h("div.asset-surface", {}, image), ready);
  }
  if (asset.kind === "video") {
    const video = h("video", { controls: true, playsinline: true, preload: "metadata", crossorigin: "anonymous", src: url });
    revealed(video, "loadedmetadata", refused);
    const ready = settled(video, "loadeddata");
    video.addEventListener("loadedmetadata", () => onFacts(`${video.videoWidth} × ${video.videoHeight}`), { once: true });
    return done(h("div.asset-surface", {}, video), ready);
  }
  if (canRun(asset)) {
    const { nodes, ready } = runnable(asset, url, running, onRun, refused);
    el.append(...nodes);
    return { el, ready };
  }
  if (asset.kind === "pdf" || asset.kind === "file") {
    return done(h("div.asset-message", {}, assetGlyph(asset),
      h("p", {}, asset.kind === "pdf" ? "This browser shows PDFs in a tab of their own." : "There is no preview for this kind of file.")));
  }
  const pane = h("div.asset-surface.asset-text", {});
  const ready = fillText(pane, asset, url, signal).catch((err) => {
    if (!signal.aborted) fail(err.message);
  });
  return done(pane, ready);
}
