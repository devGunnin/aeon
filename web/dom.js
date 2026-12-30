// Small DOM and formatting helpers. Text always enters the page as text nodes.

const SVG_NS = "http://www.w3.org/2000/svg";

export function assert(condition, message) {
  if (!condition) {
    throw new Error(`Aeon: ${message}`);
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

function svg(tag, props = {}, ...children) {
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

/** "812 B", "48 KB", "1.3 MB". */
export function fileSize(bytes) {
  assert(Number.isFinite(bytes) && bytes >= 0, "a file size is a non-negative number");
  if (bytes < 1000) return `${bytes} B`;
  if (bytes < 1e6) return `${Math.round(bytes / 1000)} KB`;
  return `${(bytes / 1e6).toFixed(bytes < 1e8 ? 1 : 0)} MB`;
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

/** The style sheet's `--ease`, for moves started from a script. */
export const EASE = "cubic-bezier(.2,.75,.2,1)";

/** True when the system asks for reduced motion. Calm mode only changes chat replies. */
export function still() {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** A row's distance from the top of the scrolled content in the layout, whatever is animating. */
function rowTop(scroller, row) {
  const onPage = (el) => (el ? el.offsetTop + onPage(el.offsetParent) : 0);
  return onPage(row) - onPage(scroller.firstElementChild);
}

/** The row being read, by its `data-<key>`, and how far past the scroll position it starts.
 *  A row with an empty key cannot be found again: its neighbours hold the place. */
export function readingPlace(scroller, key) {
  const edge = scroller.getBoundingClientRect().top;
  const top = scroller.scrollTop;
  const place = { id: null, offset: 0, top };
  const rows = key ? [...scroller.querySelectorAll(`[data-${key}]`)] : [];
  // Above the first row there is only the distance scrolled.
  if (rows.length === 0 || rows[0].getBoundingClientRect().top > edge) return place;
  for (const row of rows) {
    if (!row.dataset[key]) continue;
    [place.id, place.offset] = [row.dataset[key], rowTop(scroller, row) - top];
    if (row.getBoundingClientRect().bottom > edge) break;
  }
  return place;
}

/** The scroll position that shows `place` in a rebuilt list; null when its row is not there. */
function topOf(scroller, key, place) {
  if (place.id === null) return place.top;
  const row = scroller.querySelector(`[data-${key}="${CSS.escape(place.id)}"]`);
  return row && rowTop(scroller, row) - place.offset;
}

/** Scrolls a rebuilt list to a `readingPlace`; false when that row is no longer there. */
export function returnToPlace(scroller, key, place) {
  const top = topOf(scroller, key, place);
  if (top === null) return false;
  scroller.scrollTop = top;
  return true;
}

// A view still without its content by now has failed to load.
const RESTORE_MS = 60_000;

/**
 * Scrolls a view back to `place`, retrying as its content loads, until it fits or the
 * operator takes over. The returned function stops that and gives the place to remember.
 */
export function restoreScroll(scroller, key, place = { id: null, offset: 0, top: 0 }) {
  assert(Number.isFinite(place.top) && place.top >= 0, "a remembered place has a distance from the top");
  const takeovers = ["wheel", "touchmove", "pointerdown", "keydown"];
  let waiting = true;
  const settle = () => {
    waiting = false;
    window.clearTimeout(timeout);
    grown.disconnect();
    for (const type of takeovers) scroller.removeEventListener(type, settle);
  };
  const apply = () => {
    const found = topOf(scroller, key, place);
    const top = found ?? place.top;
    scroller.scrollTop = top;
    const gone = found === null && scroller.querySelector(`[data-${key}]`) !== null;
    // Fractional scroll positions can land just short of the target.
    if (gone || scroller.scrollTop >= top - 1) settle();
  };
  const grown = new ResizeObserver(apply);
  const timeout = window.setTimeout(settle, RESTORE_MS);
  for (const type of takeovers) scroller.addEventListener(type, settle, { passive: true });
  if (scroller.firstElementChild) grown.observe(scroller.firstElementChild);
  apply();
  return () => {
    const left = waiting ? place : readingPlace(scroller, key);
    settle();
    return left;
  };
}

const paths = {
  chat: "M20.5 11.5a8.5 8.5 0 0 1-8.7 8.4c-1.5 0-2.9-.3-4.1-.9L3 20.4l1.4-4.5A8.6 8.6 0 1 1 20.5 11.5Z",
  inbox: "M3 13.5 6 5h12l3 8.5V19H3zM3 13.5h5.5c0 4.5 7 4.5 7 0H21",
  direction: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm6.7-2.3L16.5 7.5l-2.2 6.8-6.8 2.2Z",
  merge: "M6 9v12m0-12a3 3 0 1 0 0-6 3 3 0 1 0 0 6Zm0 1c0 6 6 8 9 8m0 0a3 3 0 1 0 6 0 3 3 0 1 0-6 0Z",
  compare: "M9 4H4v16h5m6-16h5v16h-5M12 2v20",
  down: "M12 4v16m-7-7 7 7 7-7",
  agents: "M5 10a3.5 3.5 0 1 0 7 0 3.5 3.5 0 0 0-7 0ZM2 20a6.5 5 0 0 1 13 0M15 6a3.5 3.5 0 0 1 0 7M17 15a6 5 0 0 1 5 5",
  queue: "M3 5h18v4H3zM3 13h18M3 17h13M3 21h8",
  memory: "m12 3 10 5-10 5L2 8zM2 12l10 5 10-5M2 16l10 5 10-5",
  directives: "M5 20V4m0 1c5-4 9 3 15-1v10c-6 4-10-3-15 1",
  profile: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm6-2a3 3 0 1 0 6 0 3 3 0 1 0-6 0ZM6 18.5a7 6 0 0 1 12 0",
  usage: "M3.5 17a8.5 8.5 0 1 1 17 0M12 17l4-5.5M7 20h10",
  calm: "M2 10q2.5-4 5 0t5 0 5 0 5 0M2 15q2.5-4 5 0t5 0 5 0 5 0",
  dark: "M21 13A9 9 0 1 1 11 3 8 8 0 0 0 21 13Z",
  light: "M7.5 12a4.5 4.5 0 1 0 9 0 4.5 4.5 0 1 0-9 0M12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M4 20l1.5-1.5m13-13L20 4",
  auto: "M3 4h18v13H3zM8 21h8m-4-4v4",
  next: "m9 5 7 7-7 7", back: "m14 6-6 6 6 6",
  up: "M12 20V4m-7 7 7-7 7 7",
  wave: "M3 10v4m4.5-8v12M12 3v18m4.5-14v10M21 10v4",
  mic: "M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0Zm-3 6a6 6 0 0 0 12 0m-6 6v4m-3 0h6",
  search: "M3 10a7 7 0 1 0 14 0 7 7 0 0 0-14 0Zm12 5 6 6",
  list: "M4 5h.5M4 12h.5M4 19h.5M9 5h11M9 12h11M9 19h11",
  board: "M3 5h4v14H3zM10 5h4v9h-4zM17 5h4v11h-4z",
  tree: "M3 4h6v5H3zM15 4h6v5h-6zM15 15h6v5h-6zM9 6.5h6M12 6.5v11h3",
  blocked: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0ZM6 18 18 6",
  failed: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm6-3 6 6m0-6-6 6",
  cancelled: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm5 0h8",
  succeeded: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm5 0 3 3 5-6",
  queued: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0ZM12 7v5l3 2",
  running: "M12 3a9 9 0 1 1-9 9M3.6 9l.1-.3M5.4 5.9l.2-.2M8.4 3.8l.3-.1M12 8v8a4 4 0 0 0 0-8Z",
  shipping: "M12 16V3m-5 5 5-5 5 5M4 14v6h16v-6",
  link: "M6 18 18 6M7 6h11v11",
  assets: "M3 8h13v13H3zM7 8V3h14v14h-5M3 18l4-4 3 3 2-2 4 4",
  image: "M3 5h18v14H3zM3 16l5-5 4.5 4.5L15.5 13 21 18M14.5 9.2a1.3 1.3 0 1 0 2.6 0 1.3 1.3 0 0 0-2.6 0Z",
  close: "M6 6l12 12M18 6 6 18",
  check: "m5 12.5 4.5 4.5L19 7",
  expand: "M14 4h6v6m0-6-7 7M10 20H4v-6m0 6 7-7",
  shrink: "M20 10h-6V4m0 6 7-7M4 14h6v6m0-6-7 7",
  download: "M12 3v13m-5-5 5 5 5-5M4 20h16",
  upload: "M12 16V3m-5 5 5-5 5 5M4 20h16",
  lock: "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",
  zoom: "M3 10a7 7 0 1 0 14 0 7 7 0 0 0-14 0Zm12 5 6 6M7 10h6M10 7v6",
  fit: "M3 10a7 7 0 1 0 14 0 7 7 0 0 0-14 0Zm12 5 6 6M7 10h6",
  play: "M8 5v14l11-7Z", stop: "M6 6h12v12H6Z",
  page: "M3 4h18v16H3zM3 9h18M6 6.5h.5M9 6.5h.5",
  file: "M6 3h8l5 5v13H6zM14 3v5h5",
  pdf: "M6 3h8l5 5v13H6zM14 3v5h5M9 13h7M9 17h5",
  again: "M20 11a8 8 0 1 0-2 6M20 5v6h-6",
  arrow: "M4 12h16m-6-6 6 6-6 6",
  plus: "M12 5v14M5 12h14",
  info: "M3 12a9 9 0 1 0 18 0 9 9 0 0 0-18 0M12 11v5m0-9v.5",
  sliders: "M3 7h4m4 0h10M3 17h10m4 0h4M7 7a2 2 0 1 0 4 0 2 2 0 1 0-4 0M13 17a2 2 0 1 0 4 0 2 2 0 1 0-4 0",
  terminal: "m4 6 6 6-6 6m8 0h8", branch: "M6 3v12m12-6c0 6-6 3-10 7m-5 2a3 3 0 1 0 6 0 3 3 0 1 0-6 0ZM15 6a3 3 0 1 0 6 0 3 3 0 1 0-6 0Z",
};

export function icon(name, size = 18) {
  assert(Object.hasOwn(paths, name), `unknown icon ${name}`);
  assert(Number.isFinite(size) && size > 0, "an icon needs a positive size");
  return svg("svg", {
    "aria-hidden": "true", width: size, height: size, viewBox: "0 0 24 24", fill: "none",
    stroke: "currentColor", "stroke-width": 1.7, "stroke-linecap": "round", "stroke-linejoin": "round",
  }, svg("path", { d: paths[name] }));
}

export function iconButton(name, label, props = {}) {
  assert(typeof label === "string" && label.trim(), "an icon button needs an accessible name");
  return h("button.icon-button", { type: "button", title: label, "aria-label": label, ...props }, icon(name));
}

export function pageTitle(title, tools = null, subtitle = null) {
  assert(title, "a page has a title");
  assert(tools === null || tools instanceof Node, "page actions are DOM nodes");
  return h("header.page-title", {}, h("div", {}, h("h1", {}, title), subtitle && h("p", {}, subtitle)), tools);
}

const THINKING = [5, 9, 13, 9, 5];
const WORKING = [7, 14, 9, 18, 10];

export function signal(phase) {
  assert(["starting", "thinking", "tool", "shipping"].includes(phase), "only active phases have signals");
  const heights = phase === "thinking" ? THINKING : WORKING;
  const bars = heights.map((height, index) => {
    const bar = h("i");
    bar.style.height = `${height}px`;
    bar.style.animationDelay = `${index * -280}ms`;
    return bar;
  });
  return h(`span.signal.${phase}`, { "aria-hidden": "true" }, bars);
}
