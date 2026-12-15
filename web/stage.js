// One asset at full size, with its neighbours a key, a click or a swipe away.

import { assetTitle, assetUrl, assetView, kindName, ownerOf } from "./asset.js";
import { assert, clock, EASE, fileSize, h, icon, iconButton, present, still } from "./dom.js";

const SWIPE_PX = 56;
/** How long the next version of a file may take to load before it is shown all the same. */
const TAKE_OVER_MS = 2000;
const DRAW_MS = 300;

/** Resolves once two frames have been drawn, or after `DRAW_MS` where none are, as in a background tab. */
function framesDrawn() {
  return new Promise((resolve) => {
    const timer = window.setTimeout(resolve, DRAW_MS);
    requestAnimationFrame(() => requestAnimationFrame(() => {
      window.clearTimeout(timer);
      resolve();
    }));
  });
}

/** A skipped list starts at one line per item. Carry over measured heights before restoring
 * scroll, or a wrapped list above the reader can shrink to a fraction of its size. */
function keepListHeights(last, next) {
  const before = last.querySelectorAll(".asset-text .prose :is(ol, ul)");
  if (!before.length) return;
  const after = next.querySelectorAll(".asset-text .prose :is(ol, ul)");
  const heights = Array.from(before, (list) => list.getBoundingClientRect().height);
  after.forEach((list, i) => {
    if (heights[i] && list.tagName === before[i].tagName && list.childElementCount >= before[i].childElementCount) {
      list.style.containIntrinsicBlockSize = `auto ${heights[i]}px`;
    }
  });
}

/**
 * `onStep(±1)` is called when the operator asks for a neighbour and `onRun` when they ask to run
 * the file on show; the caller then `show`s that.
 */
export function stage({ onStep, onRun }) {
  const frame = h("div.stage-frame");
  const caption = h("p.stage-caption");
  const facts = h("p.stage-facts");
  const previous = iconButton("back", "Previous asset", { onclick: () => onStep(-1) });
  const next = iconButton("next", "Next asset", { onclick: () => onStep(1) });
  const place = h("span.count");
  const zoom = iconButton("zoom", "Zoom", { onclick: () => setZoom(!zoomed()) });
  const open = h("a.icon-button", { target: "_blank", rel: "noopener noreferrer" }, icon("link"));
  const download = h("a.icon-button", { rel: "noreferrer", title: "Download", "aria-label": "Download" }, icon("download"));
  const tools = h("div.stage-tools", {}, previous, place, next, h("i"), zoom, open, download);
  const el = h("section.stage", { tabindex: "-1" }, frame, h("footer.stage-foot", {}, h("div", {}, caption, facts), tools));
  let current = null;
  const zoomed = () => current?.el.dataset.zoom === "actual";

  /** Offers zoom where it shows more: a picture already at its own size has none to give. */
  function offerZoom() {
    if (current?.el.dataset.next === "waiting") return;
    const image = current?.el.querySelector(".asset-surface > img");
    const more = image?.naturalWidth > 0 && (zoomed() || image.hasAttribute("data-whole") || image.naturalWidth > image.offsetWidth + 1);
    zoom.hidden = !more;
    current?.el.toggleAttribute("data-zoomable", more);
    zoom.setAttribute("aria-pressed", String(zoomed()));
    zoom.replaceChildren(icon(zoomed() ? "fit" : "zoom"));
  }

  function setZoom(actual, at = null) {
    if (zoom.hidden) return;
    const pane = current.el;
    const surface = pane.querySelector(".asset-surface");
    const was = surface.getBoundingClientRect();
    const point = at ?? { x: was.left + was.width / 2, y: was.top + was.height / 2 };
    const [fx, fy] = [(point.x - was.left) / was.width, (point.y - was.top) / was.height];
    pane.dataset.zoom = actual ? "actual" : "fit";
    offerZoom();
    const large = surface.getBoundingClientRect();
    // Keeps the point that was clicked under the pointer.
    pane.scrollLeft += large.left + fx * large.width - point.x;
    pane.scrollTop += large.top + fy * large.height - point.y;
    if (still()) return;
    const is = surface.getBoundingClientRect();
    surface.animate([{ transformOrigin: "0 0", transform: `translate(${was.left - is.left}px, ${was.top - is.top}px) scale(${was.width / is.width})` },
      { transformOrigin: "0 0", transform: "none" }], { duration: 260, easing: EASE });
  }

  function wirePointer() {
    let start = null;
    let moved = false;
    frame.addEventListener("pointerdown", (event) => {
      const pane = current?.el;
      if (!pane || event.button !== 0 || event.target.closest("video, a, summary, button")) return;
      start = { x: event.clientX, y: event.clientY, left: pane.scrollLeft, top: pane.scrollTop };
      moved = false;
    });
    frame.addEventListener("pointermove", (event) => {
      if (!start || event.pointerType !== "mouse" || !zoomed()) return;
      if (event.buttons === 0) {
        start = null;
        return;
      }
      moved ||= Math.abs(event.clientX - start.x) + Math.abs(event.clientY - start.y) > 4;
      current.el.scrollLeft = start.left + start.x - event.clientX;
      current.el.scrollTop = start.top + start.y - event.clientY;
    });
    frame.addEventListener("pointerup", (event) => {
      if (!start) return;
      const [dx, dy] = [event.clientX - start.x, event.clientY - start.y];
      start = null;
      if (event.pointerType === "mouse" || zoomed()) return;
      if (Math.abs(dx) > SWIPE_PX && Math.abs(dx) > 2 * Math.abs(dy)) {
        moved = true;
        onStep(dx < 0 ? 1 : -1);
      }
    });
    // The browser took the touch over, to scroll.
    frame.addEventListener("pointercancel", () => { start = null; });
    frame.addEventListener("click", (event) => {
      const image = event.target.closest(".asset-surface > img");
      if (image && !moved) setZoom(!zoomed(), { x: event.clientX, y: event.clientY });
    });
    frame.addEventListener("dragstart", (event) => event.preventDefault());
  }

  function describe(asset, siblings) {
    const url = assetUrl(asset);
    const at = siblings.findIndex((each) => each.id === asset.id);
    const owner = ownerOf(asset);
    el.setAttribute("aria-label", assetTitle(asset));
    caption.textContent = asset.caption ?? "";
    caption.hidden = !asset.caption;
    const size = h("span.stage-size", {}, current.size ?? "");
    facts.replaceChildren(...present([
      owner === null ? h("span", {}, "Orchestrator") : h("a.ref", { href: `#/item/${owner}` }, `#${owner}`),
      h("span", {}, kindName(asset)), size,
      asset.size !== null && h("span", {}, fileSize(asset.size)),
      asset.modified_at !== null && h("span", {}, clock(asset.modified_at)),
      url && asset.problem && h("span.stage-problem", {}, asset.problem),
    ]));
    place.textContent = `${at + 1} / ${siblings.length}`;
    previous.disabled = at <= 0;
    next.disabled = at >= siblings.length - 1;
    offerZoom();
    download.hidden = !url;
    open.hidden = !url || asset.kind === "pdf";
    if (!url) return;
    open.href = url;
    open.title = asset.kind === "html" ? "Open in a new tab, without its scripts" : "Open in a new tab";
    open.setAttribute("aria-label", open.title);
    const file = new URL(url);
    file.searchParams.set("download", "1");
    download.href = file.href;
  }

  /** Whether the view on the stage still shows `asset`: every shelf update brings new objects. */
  function upToDate(asset) {
    const url = assetUrl(asset);
    // While a file is rewritten its last version stays up.
    if (current.url) return url === current.url || asset.writing;
    return !url && current.asset.writing === asset.writing && current.asset.problem === asset.problem;
  }

  /** Puts `asset` on the stage; `step` is the direction the operator moved in, or 0. */
  function show(asset, siblings, { step, running }) {
    const old = current;
    const rewritten = old?.asset.id === asset.id && old.running === running;
    if (rewritten && upToDate(asset)) return describe(asset, siblings);
    old?.controller.abort();
    const controller = new AbortController();
    current = { asset, url: assetUrl(asset), running, controller, size: rewritten ? old.size : null };
    const shown = current;
    const { el: view, ready } = assetView(asset, {
      signal: controller.signal,
      running,
      onRun,
      onFacts(text) {
        shown.size = text;
        if (current === shown) facts.querySelector(".stage-size").textContent = text;
      },
    });
    Object.assign(current, { el: view, ready });
    view.dataset.zoom = rewritten ? old.el.dataset.zoom : "fit";
    const last = onScreen();
    if (rewritten) takeOver(shown, last);
    else enter(view, last, { step, stop: old?.running });
    describe(asset, siblings);
    ready.then(() => current === shown && offerZoom());
  }

  /** The view the operator sees. Drops those on their way out, or not yet in. */
  function onScreen() {
    for (const view of frame.querySelectorAll("[data-leaving], [data-next=waiting]")) view.remove();
    assert(frame.childElementCount <= 1, "one file is on the stage");
    return frame.firstElementChild;
  }

  /** The next version of a file replaces `last` once it can be seen, at the place being read. */
  function takeOver(next, last) {
    const scrollers = (view) => present([view, view.querySelector(".asset-surface")]);
    next.el.dataset.next = "waiting";
    frame.append(next.el);
    const limit = new Promise((resolve) => window.setTimeout(resolve, TAKE_OVER_MS));
    const place = () => {
      const places = scrollers(last).map((each) => [each.scrollLeft, each.scrollTop]);
      scrollers(next.el).forEach((each, at) => each.scrollTo(...(places[at] ?? [0, 0])));
    };
    Promise.race([next.ready, limit]).then(async () => {
      if (current !== next) return;
      if (next.asset.kind === "markdown") keepListHeights(last, next.el);
      // Browser draws skipped lists a frame after a scroll reaches them: swap now and they flash blank.
      place();
      await framesDrawn();
      if (current !== next) return;
      place();
      next.el.dataset.next = "shown";
      if (last.contains(document.activeElement)) el.focus({ preventScroll: true });
      last.remove();
      offerZoom();
    });
  }

  function enter(view, last, { step, stop }) {
    frame.append(view);
    if (!last) return;
    last.querySelector("video")?.pause();
    // What runs ends now: the chat may already be back on screen.
    if (still() || stop) return last.remove();
    last.dataset.leaving = "yes";
    last.inert = true;
    const fade = last.animate([{ opacity: 1, transform: "none" }, { opacity: 0, transform: `translateX(${step * -28}px)` }],
      { duration: 160, easing: "ease-out", fill: "forwards" });
    fade.finished.then(() => last.remove(), () => last.remove());
    view.animate([{ opacity: 0, transform: `translateX(${step * 28}px)` }, { opacity: 1, transform: "none" }], { duration: 220, easing: EASE });
  }

  function clear() {
    current?.controller.abort();
    current = null;
    // Also ends what a page or a video among the assets was doing.
    frame.replaceChildren();
  }

  wirePointer();
  new ResizeObserver(offerZoom).observe(frame);
  return { el, show, clear, ready: () => current?.ready, zoomed };
}
