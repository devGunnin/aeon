// The Usage tab: subscription limits per provider, their pace, and how they moved.

import { get } from "./api.js";
import { assert, cost, h, nowSecs, pageTitle, tokens } from "./dom.js";
import { lineChart, spendChart } from "./usage-charts.js";

const NAMES = { claude: "Claude", codex: "Codex", agy: "agy" };
const RANGES = [["week", "7 days", 7], ["month", "30 days", 30]];
const RELOAD_MS = 5 * 60 * 1000;
const DAY = 86400;

/** "45m", "3h 05m", "2d 4h". */
export function span(secs) {
  assert(Number.isFinite(secs), "a span is seconds");
  const minutes = Math.max(0, Math.floor(secs / 60));
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, "0")}m`;
  return `${Math.floor(minutes / 1440)}d ${Math.floor((minutes % 1440) / 60)}h`;
}

/** "5h" → "5-hour", "Gemini weekly" → "Gemini · weekly". */
function windowName(label) {
  const words = label.replace(/\b5h\b/, "5-hour").split(" ");
  const name = words.length > 1 ? `${words.slice(0, -1).join(" ")} · ${words.at(-1)}` : words[0];
  return name[0].toUpperCase() + name.slice(1);
}

function paceNote(window, now) {
  const parts = [];
  if (window.used > 0 && window.resets_at > now) parts.push(`Resets in ${span(window.resets_at - now)}`);
  const pace = window.pace;
  if (pace?.runs_out_at != null && pace.runs_out_at <= now) return ["Limit reached", true];
  if (pace?.runs_out_at != null) {
    parts.push(`runs out in ~${span(pace.runs_out_at - now)} at this pace`);
    return [parts.join(", "), true];
  }
  if (pace) parts.push(`on pace for ${Math.round(pace.projected)}%`);
  return [parts.join(", ") || "No usage in this window", false];
}

function windowRow(window, now) {
  assert(typeof window.label === "string" && Number.isFinite(window.used), "a window has a label and a percentage");
  const used = Math.min(100, Math.max(0, window.used));
  const projected = Math.min(100, Math.max(used, window.pace?.projected ?? used));
  const [note, short] = paceNote(window, now);
  const fill = h("i.fill");
  fill.style.width = `${used}%`;
  const ahead = h("i.ahead");
  ahead.style.left = `${used}%`;
  ahead.style.width = `${projected - used}%`;
  const name = windowName(window.label);
  return h(`div.window${short ? ".short" : ""}`, {},
    h("div.reading", {}, h("span", {}, name), h("strong", {}, `${Math.round(used)}%`)),
    h("div.meter", { role: "meter", "aria-label": `${name} used`, "aria-valuemin": 0,
      "aria-valuemax": 100, "aria-valuenow": Math.round(used) }, fill, ahead),
    h("small", {}, note));
}

function providerCard(report, now) {
  assert(Object.hasOwn(NAMES, report.provider), `unknown provider ${report.provider}`);
  assert(Array.isArray(report.windows), "a provider report lists its windows");
  const head = h("header", {}, h("h2", {}, NAMES[report.provider]), report.plan && h("span.plan", {}, report.plan));
  if (report.error) {
    return h("article.provider.unavailable", {}, head,
      h("p", {}, h("strong", {}, "Not available"), h("small", {}, report.error)));
  }
  return h("article.provider", {}, head, ...report.windows.map((window) => windowRow(window, now)));
}

/** Local days ending today, oldest first, each `{ start, label, cost, tokens, items, priced }`. */
export function spendByDay(spend, days, now) {
  assert(Array.isArray(spend) && Number.isInteger(days) && days > 0, "spend needs rows and a day count");
  const today = new Date(now * 1000);
  today.setHours(0, 0, 0, 0);
  const buckets = Array.from({ length: days }, (_, index) => {
    const start = new Date(today);
    start.setDate(today.getDate() - (days - 1 - index));
    return { start: start.getTime() / 1000, cost: 0, tokens: 0, items: 0, priced: 0 };
  });
  for (const row of spend) {
    const index = buckets.findLastIndex((bucket) => bucket.start <= row.at);
    if (index < 0) continue;
    const bucket = buckets[index];
    bucket.items += 1;
    bucket.tokens += row.tokens;
    if (row.cost_usd != null) {
      bucket.cost += row.cost_usd;
      bucket.priced += 1;
    }
  }
  return buckets;
}

/** "Claude" for a provider's one weekly limit, "agy Gemini" for one of its groups. */
function seriesName(series) {
  const group = series.label.replace(/ ?weekly$/, "");
  return group ? `${NAMES[series.provider]} ${group}` : NAMES[series.provider];
}

function stat(label, value, note = null) {
  return h("div.stat", {}, h("small", {}, label), h("strong", {}, value), note && h("small", {}, note));
}

function trends(data, days, now) {
  const buckets = spendByDay(data.spend, days, now);
  const total = buckets.reduce((sum, day) => sum + day.cost, 0);
  const priced = buckets.some((day) => day.priced > 0);
  const count = buckets.reduce((sum, day) => sum + day.items, 0);
  const used = buckets.reduce((sum, day) => sum + day.tokens, 0);
  const today = buckets.at(-1);
  const weekly = data.history.filter((series) => / weekly$|^weekly$/.test(series.label));
  return [
    h("div.stats", {},
      stat("Agora spend", priced ? cost(total) : "no figure", `${count} item${count === 1 ? "" : "s"} finished`),
      stat("Per day", priced ? cost(total / days) : "no figure", `today ${today.priced ? cost(today.cost) : "none"}`),
      stat("Tokens", tokens(used), "across all engines")),
    h("figure.chart", {}, h("figcaption", {}, h("h3", {}, "Spend per day"),
      h("small", {}, "Engine-reported cost of Agora's items, by the day they finished.")),
      spendChart(buckets)),
    h("figure.chart", {}, h("figcaption", {}, h("h3", {}, "Weekly limits"),
      h("small", {}, "Share of each weekly limit used, checked every 15 minutes while Agora runs.")),
      lineChart(weekly.map((series) => ({ ...series, name: seriesName(series) })), now - days * DAY, now)),
  ];
}

export function mountUsage(root) {
  let range = "week";
  let data = null;
  let latest = 0;
  const note = h("p", {}, "Subscription limits as Claude, Codex and agy report them.");
  const cards = h("div.providers", { "aria-busy": "true" }, h("p.muted", {}, "Checking each provider…"));
  const body = h("div.trends");
  const toggle = h("div.segmented", { role: "group", "aria-label": "Period" });
  const reload = h("button.button.quiet", { type: "button", onclick: () => load() }, "Refresh");
  const header = h("header.page-title", {}, h("div", {}, h("h1", {}, "Usage"), note), reload);
  root.replaceChildren(h("div.page.usage-page", {}, header, cards,
    h("section.over-time", {}, h("div.between", {}, h("h2", {}, "Over time"), toggle), body)));

  for (const [key, label] of RANGES) {
    toggle.append(h("button", { type: "button", "aria-pressed": String(key === range), dataset: { range: key },
      onclick: () => { range = key; paint(); } }, label));
  }
  function paint() {
    for (const button of toggle.children) button.setAttribute("aria-pressed", String(button.dataset.range === range));
    if (!data) return;
    const days = RANGES.find(([key]) => key === range)[2];
    body.replaceChildren(...trends(data, days, nowSecs()));
  }
  async function load() {
    const request = ++latest;
    reload.disabled = true;
    try {
      const answer = await get("/api/usage");
      if (request !== latest || !cards.isConnected) return;
      assert(Array.isArray(answer.providers) && Array.isArray(answer.history), "usage lists providers and history");
      data = answer;
      const now = nowSecs();
      const age = now - answer.checked_at;
      note.textContent = `Subscription limits as Claude, Codex and agy report them. Checked ${age < 60 ? "just now" : `${span(age)} ago`}.`;
      // Motion only for the first reading; later ones update in place.
      if (cards.childElementCount && !cards.hasAttribute("aria-busy")) cards.classList.add("settled");
      cards.replaceChildren(...answer.providers.map((report) => providerCard(report, now)));
      cards.removeAttribute("aria-busy");
      paint();
    } catch (err) {
      if (request === latest) cards.replaceChildren(h("p", {}, `Could not read usage: ${err.message}`));
    } finally {
      if (request === latest) reload.disabled = false;
    }
  }
  load();
  const timer = window.setInterval(load, RELOAD_MS);
  return () => {
    window.clearInterval(timer);
    latest += 1;
  };
}
