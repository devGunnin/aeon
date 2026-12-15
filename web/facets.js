// What a change does, as levels in an order that never varies, so that two cards compare at
// a glance. A facet nobody checked has no level, and never looks like an untouched one.

import { assert, h } from "./dom.js";

export const STEPS = 3;
const WEIGHTS = ["Untouched", "Small, easy to undo", "Needs care", "Breaks others or cannot be undone"];
const SIZES = ["No change", "A small change", "A medium change", "A large change"];
const GROUNDS = {
  measured: "Counted by Aeon.",
  checked: "Read in the diff by the card agent.",
  inferred: "The card agent’s judgement: the diff does not say it outright.",
};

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
  return { weight: (basis === "measured" ? SIZES : WEIGHTS)[facet.level], grounds: GROUNDS[basis] };
}

export function valueText(facet) {
  const basis = standing(facet);
  if (basis === "unchecked") return "not checked";
  return basis === "inferred" ? `≈ ${facet.value}` : facet.value;
}

function meter(facet) {
  const cells = standing(facet) === "unchecked" ? [] : Array.from({ length: STEPS }, (_, step) =>
    h("i", { "data-on": step < facet.level }));
  return h("span.facet-meter", { "aria-hidden": "true" }, cells);
}

function facetButton(facet, onPick) {
  const { weight, grounds } = reading(facet);
  const value = valueText(facet);
  return h("button.facet", {
    type: "button", title: `${weight}. ${grounds}`, "aria-label": `${facet.label}: ${value}. ${weight}. ${grounds}`,
    "aria-expanded": "false", dataset: { facet: facet.key, basis: standing(facet), level: facet.level ?? "" },
    onclick: () => onPick(facet.key),
  }, meter(facet), h("strong", {}, facet.label), h("span.facet-value", {}, value));
}

const KEYS = {
  inferred: "Striped: the card agent’s judgement",
  unchecked: "Dashed: not checked",
};

/** The strip of a card. `onPick(key)` is called with the facet whose evidence is asked for. */
export function facetStrip(facets, onPick) {
  const drawn = new Set(facets.map(standing));
  const keys = Object.keys(KEYS).filter((basis) => drawn.has(basis));
  return h("div.facet-strip", {},
    h("div.facets", { role: "group", "aria-label": "What the change does" }, facets.map((facet) => facetButton(facet, onPick))),
    keys.length > 0 && h("p.facet-keys", {}, keys.map((basis) => h("span", { dataset: { basis } }, h("i"), KEYS[basis]))));
}

/** The same strip as a fingerprint, for a row of the list. */
export function fingerprint(facets) {
  const bars = facets.map((facet) => {
    const bar = h("i", { dataset: { basis: standing(facet) } });
    bar.style.setProperty("--level", facet.level ?? 0);
    return bar;
  });
  const told = facets.filter(({ level }) => level !== 0).map((facet) => `${facet.label}: ${valueText(facet)}`);
  return h("span.fingerprint", { role: "img", "aria-label": told.join(", ") || "Nothing is touched" }, bars);
}
