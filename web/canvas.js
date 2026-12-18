// The canvas of a card: whatever its agent made to show the decision. All untrusted: words become
// text, files come from the asset origin, a page stands in the shelf's sandboxed frame, unscripted.

import { assetUrl, stillPage } from "./asset.js";
import { diffFiles, patchFiles, patchLine } from "./diff.js";
import { h, icon, present } from "./dom.js";
import { inline, markdown } from "./markdown.js";
import { absent, assetOf, caption, filesShown, fileView, measureView, openFile, pairView, quoteView } from "./proof.js";

const PARTS = {
  picture: "A picture", compare: "A comparison", measure: "A measurement", quote: "A quote", sides: "Something for and against",
  diff: "Lines of the change", facets: "The facets", html: "A page", svg: "A drawing",
};
const SIDES = { pros: "Pros", cons: "Cons" };

function textView(card, { text }, references) {
  return h("div.prose.canvas-text", {}, markdown(text, references));
}

/** A page of the shelf, as tall as its agent said: from out here nobody can measure it. */
function pageView(card, { file, caption: said, height, scripted }) {
  const asset = assetOf(card, file);
  const reachable = asset?.kind === "html" && !asset.writing && assetUrl(asset);
  const page = reachable ? Object.assign(stillPage(asset), { loading: "lazy", inert: true, tabIndex: -1 }) : null;
  const place = h("div.canvas-page", {}, page ?? absent(asset, file.path));
  place.style.setProperty("--tall", `${height}px`);
  const open = reachable && h("button.proof-tool", { type: "button", onclick: openFile(card, asset) },
    icon(scripted ? "play" : "expand", 12), scripted ? "Open to run it" : "Open");
  return h("figure.proof", {}, place, caption(said ?? "Drawn by an agent", open));
}

/** Reasons on both sides of one balance. A side without any says so. */
function sidesView(card, block, references) {
  const side = ([key, name]) => h("section", { dataset: { side: key } }, h("h3", {}, name),
    block[key].length > 0 ? h("ul", {}, block[key].map((reason) => h("li", {}, inline(reason, references)))) : h("p.muted", {}, "None named"));
  return h("div.weighed", {}, block.title && h("h2", {}, block.title), h("div.sides", {}, Object.entries(SIDES).map(side)));
}

/** Lines of a patch. Without its headers each line still says by its first sign what it is. */
function diffView(card, { text, caption: said }) {
  const whole = /^@@/m.test(text);
  const lines = whole ? diffFiles(text) : h("div.changes", {}, patchFiles(`@@\n${text}`).flatMap((file) => file.lines).slice(1).map(patchLine));
  return h("figure.proof.copied", {}, said && h("figcaption", {}, h("strong", {}, said)), lines,
    h("p.proof-source", {}, "Copied by the card agent"));
}

/** What the agent meant to show and could not: named, with what it wrote within reach. */
function brokenView(card, { what, why, text }) {
  return h("div.canvas-broken", {}, h("p", {}, `${PARTS[what] ?? "The rest of the card"} cannot be shown: ${why}.`),
    text && h("details", {}, h("summary", {}, "What the agent wrote"), h("pre", {}, text)));
}

const VIEWS = {
  text: textView,
  file: (card, block) => (block.height === null ? fileView : pageView)(card, block),
  measure: measureView,
  quote: quoteView,
  sides: sidesView,
  diff: diffView,
  broken: brokenView,
};

/** A kind this version does not know is better named than passed over unseen. */
const unknownView = (card, { kind }) => h("p.canvas-broken", {}, `Aeon cannot show this: ${kind}`);

/** A new version on the shelf must not restart a recording or reload an open page mid-read. */
function keepPreview(part, files, refresh) {
  if (!part.el.querySelector("video, iframe") || !files.every((file) => file.url || file.writing)) return false;
  const writing = files.some((file) => file.writing);
  const notice = part.el.querySelector(".proof-update");
  if (notice && notice.dataset.writing === String(writing)) return true;
  notice?.remove();
  const message = writing ? "File is being written." : "File changed.";
  const button = !writing && h("button.button", { type: "button", onclick: refresh }, "Refresh");
  part.el.append(h("div.proof-update", { role: "status", dataset: { writing } }, message + " Showing the previous version.", button));
  return true;
}

/** Which parts a revision touched. When that is all of them, or nobody decides any more, none stands out. */
function touched({ state, revised, canvas }) {
  const blocks = state === "open" ? revised?.blocks ?? [] : [];
  return new Set(blocks.length < canvas.length ? blocks : []);
}

/**
 * The canvas, kept current by `update(card)`. `strip` is the element that stands where the agent
 * put the card's facets; `referencesOf(card)` is how its text finds files, items and pull requests.
 */
export function canvasView(strip, referencesOf) {
  const el = h("div.card-canvas");
  let drawn = [];
  let current;
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  function quiet() {
    if (!motion.matches) return;
    for (const stop of el.querySelectorAll('.playback button[aria-pressed="true"]')) stop.click();
  }
  motion.addEventListener("change", quiet);

  function update(card, refresh = null) {
    current = card;
    const before = [...drawn];
    const references = referencesOf(card);
    drawn = card.canvas.map((block, index) => {
      if (block.kind === "facets") return { look: "facets", el: strip };
      const look = JSON.stringify(block);
      const files = filesShown(card, block);
      const version = JSON.stringify(files);
      const known = before.findIndex((part) => part.look === look);
      if (known >= 0) {
        const part = before.splice(known, 1)[0];
        if (part.files === version) {
          part.el.querySelector(".proof-update")?.remove();
          return part;
        }
        if (part !== refresh && files && keepPreview(part, files, () => update(current, part))) return part;
      }
      const build = Object.hasOwn(VIEWS, block.kind) ? VIEWS[block.kind] : unknownView;
      const node = block.kind === "pair" ? pairView(card, block, card.canvas[index - 1]?.kind === "pair") : build(card, block, references);
      const part = { look, files: version, el: node };
      if (before.length > 0) part.el.dataset.fresh = "yes";
      return part;
    });
    const kept = new Set(drawn.map((part) => part.el));
    for (const child of [...el.children]) if (!kept.has(child)) child.remove();
    // A frame or a recording that moves starts again: what is in its place is not touched.
    drawn.forEach((part, index) => {
      const at = el.children[index] ?? null;
      if (at === part.el) return;
      if (el.moveBefore && part.el.parentNode === el) el.moveBefore(part.el, at);
      else el.insertBefore(part.el, at);
    });
    const marked = touched(card);
    drawn.forEach((part, index) => part.el.toggleAttribute("data-revised", marked.has(index)));
    el.hidden = drawn.length === 0;
  }

  return { el, update, leave: () => motion.removeEventListener("change", quiet) };
}

/**
 * What a card cannot show for itself is said, not passed over. `onFind` asks its agent to look
 * for something; null when nobody can any more.
 */
export function gapView({ title, text }, onFind) {
  const problem = h("p.problem", { role: "alert", hidden: true });
  const find = onFind && h("button.button", { type: "button", onclick: async () => {
    [find.disabled, problem.hidden] = [true, true];
    try {
      await onFind();
    } catch (err) {
      problem.textContent = `Not asked: ${err.message}`;
      problem.hidden = false;
      find.disabled = false;
    }
  } }, "Look for some");
  return h("div.proof-gap", {}, present([h("p", {}, h("strong", {}, title), h("span", {}, text)), find, problem]));
}
