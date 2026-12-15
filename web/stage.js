// One asset at full size, with its neighbours a key, a click or a swipe away.

import { assetTitle, assetUrl, assetView, kindName, ownerOf } from "./asset.js";
import { clock, EASE, fileSize, h, icon, iconButton, present, still } from "./dom.js";

const SWIPE_PX = 56;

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
    for (const link of [open, download]) link.hidden = !url;
    if (!url) return;
    open.href = url;
    open.title = asset.kind === "html" ? "Open in a new tab, without its scripts" : "Open in a new tab";
    open.setAttribute("aria-label", open.title);
    download.href = `${url}&download=1`;
  }

  /** Puts `asset` on the stage; `step` is the direction the operator moved in, or 0. */
  function show(asset, siblings, { step, running }) {
    const same = current?.asset.id === asset.id && current.running === running;
    // While a file is rewritten its last version stays up.
    if (same && (current.asset === asset || (asset.writing && current.asset.src))) return describe(asset, siblings);
    const old = current;
    const controller = new AbortController();
    current = { asset, running, controller, size: null };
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
    view.dataset.zoom = "fit";
    describe(asset, siblings);
    el.setAttribute("aria-label", assetTitle(asset));
    ready.then(() => current === shown && offerZoom());
    leave(old, step);
    frame.append(view);
    if (old && !still()) {
      view.animate([{ opacity: 0, transform: `translateX(${step * 28}px)` }, { opacity: 1, transform: "none" }], { duration: 220, easing: EASE });
    }
  }

  function leave(old, step) {
    // A quick run of steps leaves no pile behind: only the last one is seen going.
    for (const view of frame.querySelectorAll("[data-leaving]")) view.remove();
    if (!old) return;
    old.controller.abort();
    old.el.querySelector("video")?.pause();
    // What runs ends now: the chat may already be back on screen.
    if (still() || old.running) return old.el.remove();
    old.el.dataset.leaving = "yes";
    old.el.inert = true;
    const fade = old.el.animate([{ opacity: 1, transform: "none" }, { opacity: 0, transform: `translateX(${step * -28}px)` }],
      { duration: 160, easing: "ease-out", fill: "forwards" });
    fade.finished.then(() => old.el.remove(), () => old.el.remove());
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
