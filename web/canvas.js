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
  const page = reachable ? Object.assign(stillPage(asset), { loading: "lazy" }) : null;
  const place = h("div.canvas-page", {}, page ?? absent(asset, file.path));
  place.style.setProperty("--tall", `${height}px`);
  // A click inside takes the keyboard along, and with it the keys of the inbox.
  place.addEventListener("pointerleave", () => page?.blur());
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
  pair: pairView,
  measure: measureView,
  quote: quoteView,
  sides: sidesView,
  diff: diffView,
  broken: brokenView,
};

/** A kind this version does not know is better named than passed over unseen. */
const unknownView = (card, { kind }) => h("p.canvas-broken", {}, `Aeon cannot show this: ${kind}`);

/**
 * The canvas, kept current by `update(card)`. `strip` is the element that stands where the agent
 * put the card's facets; `referencesOf(card)` is how its text finds files, items and pull requests.
 */
export function canvasView(strip, referencesOf) {
  const el = h("div.card-canvas");
  let drawn = [];

  function update(card) {
    const before = [...drawn];
    const references = referencesOf(card);
    drawn = card.canvas.map((block) => {
      if (block.kind === "facets") return { look: "facets", el: strip };
      const look = JSON.stringify([block, filesShown(card, block)]);
      const known = before.findIndex((part) => part.look === look);
      if (known >= 0) return before.splice(known, 1)[0];
      const part = { look, el: (VIEWS[block.kind] ?? unknownView)(card, block, references) };
      if (before.length > 0) part.el.dataset.fresh = "yes";
      return part;
    });
    const kept = new Set(drawn.map((part) => part.el));
    for (const child of [...el.children]) if (!kept.has(child)) child.remove();
    // A frame or a recording that moves starts again: what is in its place is not touched.
    drawn.forEach((part, index) => {
      if (el.children[index] !== part.el) el.insertBefore(part.el, el.children[index] ?? null);
    });
    el.hidden = drawn.length === 0;
  }

  return { el, update };
}

/**
 * Where a card shows nothing to see for oneself, that is said, not passed over. `onFind` asks
 * its agent to look for something; null when nobody can any more.
 */
export function gapView(onFind) {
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
  return h("div.proof-gap", {}, present([h("p", {}, h("strong", {}, "No evidence"), h("span", {}, "Nothing on this card shows that it is so.")), find, problem]));
}
