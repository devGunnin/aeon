// A JSON value as a tree that folds. Branches are built when they are first opened.

import { h } from "./dom.js";

const OPEN_DEPTH = 2;
const OPEN_ENTRIES = 40;
const PAGE = 200;

function row(key, value, depth) {
  const label = key === null ? null : h("span.json-key", {}, `${key}: `);
  if (value === null || typeof value !== "object") {
    return h("div.json-row", {}, label, h(`span.json-${value === null ? "null" : typeof value}`, {}, JSON.stringify(value)));
  }
  return branch(label, value, depth);
}

function branch(label, value, depth) {
  const list = Array.isArray(value);
  const keys = list ? null : Object.keys(value);
  const count = list ? value.length : keys.length;
  const size = list ? `[${count}]` : `{${count}}`;
  if (count === 0) return h("div.json-row", {}, label, h("span.muted", {}, list ? "[]" : "{}"));
  const rows = h("div.json-rows");
  let shown = 0;
  const more = h("button.json-more.ref", { type: "button", onclick: () => fill() });
  function fill() {
    const end = Math.min(shown + PAGE, count);
    for (; shown < end; shown += 1) {
      const key = list ? shown : keys[shown];
      rows.append(row(key, value[key], depth + 1));
    }
    more.textContent = `${count - shown} more`;
    if (shown < count) rows.append(more);
    else more.remove();
  }
  const open = depth === 0 || (depth < OPEN_DEPTH && count <= OPEN_ENTRIES);
  if (open) fill();
  return h("details.json-branch", { open, ontoggle: () => shown === 0 && fill() },
    h("summary", {}, label, h("span.muted", {}, size)), rows);
}

export function jsonTree(value) {
  return h("div.json", {}, row(null, value, 0));
}
