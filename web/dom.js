// Small DOM and formatting helpers. Text always enters the page as text nodes.

const SVG_NS = "http://www.w3.org/2000/svg";

export function assert(condition, message) {
  if (!condition) {
    throw new Error(`Agora: ${message}`);
  }
}

function setProps(el, props) {
  for (const [key, value] of Object.entries(props)) {
    if (value === null || value === undefined || value === false) continue;
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else if (key === "dataset") Object.assign(el.dataset, value);
    else if (key === "text") el.textContent = value;
    else el.setAttribute(key, value === true ? "" : value);
  }
}

/** Builds an element from `tag.class.class`, attributes and children. */
export function h(spec, props = {}, ...children) {
  const [tag, ...classes] = spec.split(".");
  assert(tag.length > 0, `h() needs a tag in "${spec}"`);
  const el = document.createElement(tag);
  if (classes.length > 0) el.className = classes.join(" ");
  setProps(el, props);
  el.append(...present(children.flat()));
  return el;
}

/** Drops the gaps `condition && node` leaves, so they never print as "null" or "false". */
export function present(nodes) {
  return nodes.filter((node) => node !== null && node !== undefined && node !== false);
}

export function svg(tag, props = {}, ...children) {
  const el = document.createElementNS(SVG_NS, tag);
  setProps(el, props);
  el.append(...children);
  return el;
}

/** "45s", "3m 05s", "2h 04m". */
export function duration(secs) {
  assert(Number.isFinite(secs), "a duration needs a number of seconds");
  const total = Math.max(0, Math.round(secs));
  const pad = (n) => String(n).padStart(2, "0");
  if (total < 60) return `${total}s`;
  if (total < 3600) return `${Math.floor(total / 60)}m ${pad(total % 60)}s`;
  return `${Math.floor(total / 3600)}h ${pad(Math.floor((total % 3600) / 60))}m`;
}

/** "812", "48.2k", "1.3M". */
export function tokens(count) {
  assert(Number.isFinite(count) && count >= 0, "a token count is a non-negative number");
  if (count < 1000) return String(count);
  if (count < 1e6) return `${(count / 1000).toFixed(count < 1e5 ? 1 : 0)}k`;
  return `${(count / 1e6).toFixed(1)}M`;
}

/** Codex reports no cost: that is "no figure", never "$0.00". */
export function cost(usd) {
  if (usd === null || usd === undefined) return "no figure";
  return `$${usd.toFixed(usd < 10 ? 2 : 0)}`;
}

export function clock(at) {
  assert(Number.isFinite(at), "a time is Unix seconds");
  const date = new Date(at * 1000);
  const today = new Date().toDateString() === date.toDateString();
  const time = date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return today ? time : `${date.toLocaleDateString([], { month: "short", day: "numeric" })}, ${time}`;
}

export function nowSecs() {
  return Math.floor(Date.now() / 1000);
}

export function toast(text, tone = "note") {
  const host = document.getElementById("toasts");
  assert(host !== null, "the page has a toast host");
  const el = h("div.toast", { dataset: { tone } }, text);
  host.append(el);
  window.setTimeout(() => el.remove(), tone === "error" ? 7000 : 3500);
}

/** True when the view should hold still: calm mode or the system's reduced motion. */
export function still() {
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  return reduced || document.documentElement.dataset.calm === "on";
}
