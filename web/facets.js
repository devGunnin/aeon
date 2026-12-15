// What a change does, as levels in an order that never varies, so that two cards compare at
// a glance. A facet nobody checked has no level, and never looks like one with nothing to see.

import { assert, h } from "./dom.js";

export const STEPS = 3;
const WEIGHTS = ["Nothing found", "Small, easy to undo", "Needs care", "Breaks others or cannot be undone"];
const SIZES = ["No change", "A small change", "A medium change", "A large change"];
/** A facet the card agent made up says how much there is of it, not how hard it is to undo. */
const AMOUNTS = ["None", "Low", "Medium", "High"];
const GROUNDS = {
  measured: "Counted by Aeon.",
  cited: "The card agent’s reading of the cited lines. Aeon checked only that they are in the diff.",
  inferred: "The card agent’s judgement: the diff does not say it outright.",
};

/** Made up for one card, so it compares with no other card's. */
export function isOwn({ key }) {
  return key.startsWith("own:");
}

/** How a facet is drawn: an unknown basis counts as unchecked, never as certain. */
export function standing({ level, basis }) {
  if (level === null || !Object.hasOwn(GROUNDS, basis ?? "")) return "unchecked";
  assert(Number.isInteger(level) && level >= 0 && level <= STEPS, "a checked facet has a level");
  return basis;
}

/** The facet in words: what its level means, and how far to trust it. */
export function reading(facet) {
  const basis = standing(facet);
  if (basis === "unchecked") return { weight: "Not checked", grounds: "Nobody read the diff for this." };
  if (basis === "measured") return { weight: SIZES[facet.level], grounds: GROUNDS.measured };
  if (isOwn(facet)) return { weight: AMOUNTS[facet.level], grounds: basis === "cited" ? GROUNDS.cited : "The card agent’s judgement." };
  const grounds = facet.level === 0 ? "The card agent’s judgement, not proof." : GROUNDS[basis];
  return { weight: WEIGHTS[facet.level], grounds };
}

export function valueText(facet) {
  const basis = standing(facet);
  if (basis === "unchecked") return "not checked";
  return basis === "inferred" && facet.level > 0 ? `≈ ${facet.value}` : facet.value;
}

function meter(facet) {
  const cells = standing(facet) === "unchecked" ? [] : Array.from({ length: STEPS }, (_, step) =>
    h("i", { "data-on": step < facet.level }));
  return h("span.facet-meter", { "aria-hidden": "true" }, cells);
}

/** Files where Aeon's search found a sign that the card agent did not cite. */
export function missedText({ missed }) {
  return missed.files === 0 ? "" : `${missed.files} more ${missed.files === 1 ? "file" : "files"} to look at`;
}

function facetButton(facet, onPick) {
  const { weight, grounds } = reading(facet);
  const value = valueText(facet);
  const missed = missedText(facet);
  const told = [`${weight}.`, grounds, missed && `${missed}.`].filter(Boolean).join(" ");
  return h("button.facet", {
    type: "button", title: told, "aria-label": `${facet.label}: ${value}. ${told}`,
    "aria-expanded": "false", dataset: { facet: facet.key, basis: standing(facet), level: facet.level ?? "" },
    onclick: () => onPick(facet.key),
  }, meter(facet), h("strong", {}, facet.label),
    h("span.facet-value", {}, value, missed && h("span.facet-missed", {}, missed)));
}

const KEYS = {
  inferred: "Striped: the card agent’s judgement",
  unchecked: "Dashed: not checked",
};

/** The strip of a card. `onPick(key)` is called with the facet whose evidence is asked for. */
export function facetStrip(facets, onPick) {
  // Nothing is striped where nothing was found.
  const drawn = new Set(facets.filter(({ level }) => level !== 0).map(standing));
  const keys = Object.keys(KEYS).filter((basis) => drawn.has(basis));
  return h("div.facet-strip", {},
    h("div.facets", { role: "group", "aria-label": "At a glance" }, facets.map((facet) => facetButton(facet, onPick))),
    keys.length > 0 && h("p.facet-keys", {}, keys.map((basis) => h("span", { dataset: { basis } }, h("i"), KEYS[basis]))));
}

/** The facets that every card about a change has, as a fingerprint for a row of the list. */
export function fingerprint(all) {
  const facets = all.filter((facet) => !isOwn(facet));
  if (facets.length === 0) return null;
  const bars = facets.map((facet) => {
    const bar = h("i", { dataset: { basis: standing(facet) } });
    bar.style.setProperty("--level", facet.level ?? 0);
    return bar;
  });
  const told = facets.filter(({ level }) => level !== 0).map((facet) => `${facet.label}: ${valueText(facet)}`);
  return h("span.fingerprint", { role: "img", "aria-label": told.join(", ") || "Nothing found" }, bars);
}
