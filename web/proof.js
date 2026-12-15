// The evidence on a card: two pictures as one comparison, recordings, measurements and copied
// output. Files are drawn by asset.js, from the asset origin; every other word is only text.

import { assetTitle, assetUrl, thumbnail } from "./asset.js";
import { assert, h, icon, present, still } from "./dom.js";
import { showAssets, state } from "./state.js";

/** Narrower than this a picture is a whole page: its top is shown, at a size one can read. */
const PAGE_RATIO = 0.4;
/** Two pictures of about the same shape can lie on top of each other. */
const SAME_SHAPE = 0.02;
const DEFAULT_RATIO = 16 / 10;
const SOURCES = { report: "From the worker’s report", log: "From the worker’s log" };
const UNCONFIRMED = "The card agent’s word: not found in the worker’s report or log";

/** The file of the card's shelf that `shown` names, if it is still there. */
function assetOf(card, shown) {
  return state.shelves.get(card.item_id)?.assets.find((asset) => asset.path === shown.path) ?? null;
}

/** The files a card shows, with whatever decides how they look: a change draws them anew. */
export function shownFiles(card) {
  const files = card.proof.flatMap(({ before, after, file, kind }) => (kind === "pair" ? [before, after] : present([file])));
  if (files.length === 0) return null;
  const { origin, loaded, error } = state.shelfLink;
  return [origin, loaded, error, files.map((file) => {
    const asset = assetOf(card, file);
    return asset && [asset.src, asset.kind, asset.title, asset.excerpt, asset.writing];
  })];
}

/** The sizes of recordings, known once they were loaded: a card drawn anew does not jump. */
const filmed = new Map();

function ratioOf(card, shown) {
  const { width, height } = filmed.get(assetOf(card, shown)?.src) ?? shown;
  return width && height ? width / height : null;
}

/** Gives the place of these files the shape of the tallest one. */
function shapePlace(host, card, files) {
  const ratio = Math.max(PAGE_RATIO, Math.min(...files.map((file) => ratioOf(card, file) ?? DEFAULT_RATIO)));
  host.style.setProperty("--ratio", ratio);
  host.dataset.shape = ratio < 1 ? "tall" : "wide";
  // Two pictures of one width keep one scale, though one of them is shorter.
  const places = host.querySelectorAll(".proof-media");
  files.forEach((file, index) => {
    const own = ratioOf(card, file) ?? ratio;
    places[index].style.setProperty("--tall", Math.min(1, ratio / Math.max(own, PAGE_RATIO)));
    places[index].dataset.page = own < PAGE_RATIO ? "yes" : "no";
  });
}

/** What stands in for a file that cannot be shown, and why. */
function absence(asset, path) {
  const { loaded, origin, error } = state.shelfLink;
  if (error) return `The shelf could not be loaded: ${error}`;
  if (!loaded) return "Loading…";
  if (!asset) return `${path} is no longer on the shelf.`;
  if (asset.writing) return `${path} is still being written.`;
  if (!origin) return "Agent files cannot be shown at this address.";
  return asset.problem ?? `${path} cannot be shown.`;
}

/** An animated picture cannot be stopped itself: a canvas with its first frame stands in for it. */
function holdable(img) {
  const canvas = h("canvas", { role: "img", "aria-label": img.alt });
  img.addEventListener("load", () => {
    Object.assign(canvas, { width: img.naturalWidth, height: img.naturalHeight });
    canvas.getContext("2d").drawImage(img, 0, 0);
  }, { once: true });
  return {
    nodes: [img, canvas],
    play(on) {
      img.hidden = !on;
      canvas.hidden = on;
    },
  };
}

/** One picture or recording in its place: `nodes` to show, and `play(on)` when it moves. */
function visual(card, shown) {
  const asset = assetOf(card, shown);
  const url = asset && !asset.writing ? assetUrl(asset) : null;
  if (!url) return { asset, nodes: [h("p.proof-absent", {}, absence(asset, shown.path))] };
  const failed = (event) => event.target.replaceWith(h("p.proof-absent", {}, `${shown.path} could not be read.`));
  const ready = (event) => { event.target.dataset.loaded = "yes"; };
  if (asset.kind === "video") {
    const video = h("video", { playsinline: true, preload: "metadata", crossorigin: "anonymous",
      src: url, "aria-label": assetTitle(asset), onloadedmetadata: ready, onerror: failed });
    video.addEventListener("loadedmetadata", () => filmed.set(asset.src, { width: video.videoWidth, height: video.videoHeight }));
    video.muted = true;
    const play = (on) => (on && !video.ended ? video.play() : video.pause());
    return { asset, video, play, nodes: [video] };
  }
  const img = h("img", { alt: assetTitle(asset), decoding: "async", loading: shown.moves ? "eager" : "lazy", crossorigin: "anonymous",
    draggable: "false", onload: ready, onerror: failed, src: url });
  return { asset, ...(shown.moves ? holdable(img) : { nodes: [img] }) };
}

/**
 * Plays what moves in `host` while it is on the screen, recordings from one start, and returns
 * the button that stops and plays them all. Nothing moves by itself under reduced motion.
 */
function playButton(host, parts) {
  const moving = parts.filter((part) => part.play);
  if (moving.length === 0) return null;
  let [wanted, inView] = [!still(), false];
  const button = h("button.proof-tool", { type: "button", onclick: () => want(!wanted) });
  const run = () => Promise.all(moving.map((part) => part.play(wanted && inView))).catch((err) => {
    // Stopped again before it began, or a file that says so in its place.
    if (err.name === "NotAllowedError") want(false);
  });
  const want = (on) => {
    wanted = on;
    button.replaceChildren(icon(on ? "stop" : "play", 12), on ? "Stop" : "Play");
    run();
  };
  want(wanted);
  const videos = present(moving.map((part) => part.video));
  for (const video of videos) {
    video.addEventListener("ended", () => {
      if (!videos.every((each) => each.ended)) return;
      for (const each of videos) each.currentTime = 0;
      run();
    });
    video.addEventListener("error", () => {
      want(false);
      button.hidden = true;
    });
  }
  new IntersectionObserver(([{ isIntersecting }]) => {
    inView = isIntersecting;
    run();
  }, { threshold: 0.4 }).observe(host);
  return button;
}

function openFile(card, asset) {
  return (event) => showAssets(card.item_id, asset.id, event.currentTarget);
}

/** A file in its place. A click opens it in the asset panel, where a recording has its sound. */
function frame(card, shown, name) {
  const part = visual(card, shown);
  const shows = [name && h("span.proof-name", {}, name), h("span.proof-media", {}, part.nodes)];
  const el = part.asset && part.nodes[0].tagName !== "P"
    ? h("button.proof-frame", { type: "button", onclick: openFile(card, part.asset), "aria-label": present([name, `open ${assetTitle(part.asset)}`]).join(": ") }, shows)
    : h("div.proof-frame", {}, shows);
  return { ...part, el };
}

/** Gives `host`, which holds `parts` showing `files`, its shape: a recording's is known late. */
function keepShape(host, card, files, parts) {
  shapePlace(host, card, files);
  for (const { video } of parts) video?.addEventListener("loadedmetadata", () => shapePlace(host, card, files));
}

function caption(text, ...tools) {
  const shown = present(tools);
  return (text || shown.length > 0) && h("figcaption", {}, h("span", {}, text ?? ""), shown);
}

/** The two as one picture, with an edge between them to move. */
function slider(host) {
  const range = h("input.proof-slide", { type: "range", min: 0, max: 100, value: 50, hidden: true, "aria-label": "Edge between before and after" });
  const place = () => host.style.setProperty("--edge-at", range.value / 100);
  range.addEventListener("input", place);
  place();
  const button = h("button.proof-tool", { type: "button", "aria-pressed": "false", onclick: () => {
    const on = range.hidden;
    range.hidden = !on;
    host.dataset.view = on ? "slide" : "beside";
    button.setAttribute("aria-pressed", String(on));
    button.textContent = on ? "Side by side" : "Overlay";
    if (on) range.focus({ preventScroll: true });
  } }, "Overlay");
  return { range, button };
}

function pairView(card, proof) {
  const files = [proof.before, proof.after];
  const parts = [frame(card, proof.before, "Before"), frame(card, proof.after, "After")];
  const host = h("div.proof-pair", { dataset: { view: "beside" } }, parts.map((part) => part.el));
  keepShape(host, card, files, parts);
  const ratios = files.map((file) => ratioOf(card, file));
  const alike = ratios.every((ratio) => ratio >= PAGE_RATIO) && Math.abs(ratios[0] / ratios[1] - 1) < SAME_SHAPE;
  const slide = alike && parts.every((part) => part.nodes[0].tagName === "IMG") ? slider(host) : null;
  if (slide) host.append(slide.range);
  return h("figure.proof", {}, host, caption(proof.caption, playButton(host, parts), slide?.button));
}

function fileView(card, proof) {
  const asset = assetOf(card, proof.file);
  if (asset && !["image", "video"].includes(asset.kind)) {
    return h("figure.proof", {}, h("button.tile.proof-tile", { type: "button", onclick: openFile(card, asset) },
      h("span.thumb", {}, h("span.thumb-layer", {}, thumbnail(asset, (_, load) => load()))),
      h("span.tile-name", {}, proof.caption ?? assetTitle(asset))));
  }
  const part = frame(card, proof.file, null);
  const host = h("div.proof-one", {}, part.el);
  keepShape(host, card, [proof.file], [part]);
  return h("figure.proof", {}, host, caption(proof.caption, playButton(host, [part])));
}

/** "1,240 ms". Only as many digits as tell two measurements apart. */
function amount(number, unit) {
  const digits = Math.abs(number) < 10 ? 3 : 1;
  const text = number.toLocaleString("en", { maximumFractionDigits: digits });
  return unit ? `${text}${unit === "%" ? "" : " "}${unit}` : text;
}

/** How far apart the two are. A share of nothing, or of less than nothing, says nothing. */
function difference({ before, after, unit }) {
  const change = after - before;
  if (change === 0) return "no change";
  const sign = change > 0 ? "+" : "−";
  const share = before > 0 && after >= 0 ? (Math.abs(change) / before) * 100 : null;
  const percent = share !== null && `${sign}${share.toLocaleString("en", { maximumSignificantDigits: share < 1 ? 1 : 2 })}%`;
  return present([`${sign}${amount(Math.abs(change), unit)}`, unit !== "%" && percent]).join(", ");
}

function sourceLine(source, quote = null) {
  assert(source === null || SOURCES[source], `unknown source ${source}`);
  return h("p.proof-source", { dataset: { found: source ? "yes" : "no" } }, SOURCES[source] ?? UNCONFIRMED, quote && [": ", h("q", {}, quote)]);
}

/** Bars from zero, on one scale. What is below zero has no length, so then there are only numbers. */
function measureView(proof) {
  const { label, before, after, unit } = proof;
  const most = Math.max(before ?? 0, after);
  const drawn = before !== null && most > 0 && Math.min(before, after) >= 0;
  const bar = (value) => {
    const el = h("i", { "aria-hidden": "true" });
    el.style.setProperty("--share", value / most);
    return el;
  };
  const row = (name, value) => [h("span.measure-when", {}, name), drawn && bar(value), h("b", {}, amount(value, unit))];
  const rows = before === null ? [h("b", {}, amount(after, unit))] : [...row("Before", before), ...row("After", after)];
  return h("figure.proof.measure", { dataset: { drawn: drawn ? "yes" : "no" } },
    h("figcaption", {}, h("strong", {}, label), before !== null && h("span", {}, difference(proof))),
    h("div.measure-bars", {}, present(rows.flat())),
    sourceLine(proof.source, proof.quote));
}

function quoteView(proof) {
  return h("figure.proof.copied", {}, proof.caption && h("figcaption", {}, h("strong", {}, proof.caption)),
    h("pre", {}, proof.text), sourceLine(proof.source));
}

const VIEWS = {
  pair: pairView,
  file: fileView,
  measure: (_, proof) => measureView(proof),
  quote: (_, proof) => quoteView(proof),
};

/**
 * The evidence of a card, or the gap where it should be. `onFind` asks the card agent to look
 * for some; null when nobody can any more.
 */
export function proofView(card, onFind) {
  // Not written yet, or the change itself is on the card.
  if (card.title === null || (card.proof.length === 0 && card.kind === "profile")) return [];
  if (card.proof.length > 0) {
    // A kind this version does not know is better named than left out unseen.
    return card.proof.map((proof) => (VIEWS[proof.kind] ?? (() => h("p.proof-absent", {}, `Aeon cannot show this: ${proof.kind}`)))(card, proof));
  }
  const problem = h("p.problem", { role: "alert", hidden: true });
  const find = onFind && h("button.button", { type: "button", disabled: card.work !== null, onclick: async () => {
    [find.disabled, problem.hidden] = [true, true];
    try {
      await onFind();
    } catch (err) {
      problem.textContent = `Not asked: ${err.message}`;
      problem.hidden = false;
    }
    find.disabled = false;
  } }, "Look for some");
  return [h("div.proof-gap", {}, h("p", {}, h("strong", {}, "No evidence"), h("span", {}, "Nothing on this card shows that it is so.")), find, problem)];
}

const SIDES = { pros: "Pros", cons: "Cons" };

/** Pros and cons as two sides of one balance. A side without any says so. */
export function sidesView(reasons) {
  if (reasons.pros.length + reasons.cons.length === 0) return null;
  return h("div.sides", {}, Object.entries(SIDES).map(([side, name]) =>
    h("section", { dataset: { side } }, h("h2", {}, name),
      reasons[side].length > 0 ? h("ul", {}, reasons[side].map((reason) => h("li", {}, reason))) : h("p.muted", {}, "None named"))));
}

/** The same within one answer, where the marks alone say which side a reason is on. */
export function optionSides(option) {
  const sides = Object.entries(SIDES).filter(([side]) => option[side].length > 0);
  return sides.length > 0 && h("span.sides", {}, sides.map(([side, name]) =>
    h("ul", { "aria-label": name, dataset: { side } }, option[side].map((reason) => h("li", {}, reason)))));
}
