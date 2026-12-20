// The Usage tab: subscription limits per provider, their pace, and how they moved.

import { get } from "./api.js";
import { assert, cost, h, nowSecs, pageTitle, tokens } from "./dom.js";
import { lineChart, spendChart } from "./usage-charts.js";

const NAMES = { claude: "Claude", codex: "Codex", agy: "agy" };
const RANGES = [["week", "7 days", 7], ["month", "30 days", 30]];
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

const STATUSES = {
  "On pace": "on_pace", "At risk": "at_risk", "Nearly out": "nearly_out", Out: "out",
  "No pace yet": "unknown", "No usage yet": "unknown",
};

/** A limit as a bar colored by its status, with the note the daemon wrote for it. */
function windowRow(window) {
  assert(typeof window.label === "string" && Number.isFinite(window.used), "a window has a label and a percentage");
  assert(Object.values(STATUSES).includes(window.status), `unknown window status ${window.status}`);
  const used = Math.min(100, Math.max(0, window.used));
  const percent = used > 0 ? Math.max(1, Math.floor(used + 1e-9)) : 0;
  const projected = Math.min(100, Math.max(used, window.pace?.projected ?? used));
  const fill = h("i.fill");
  fill.style.width = `${used}%`;
  const ahead = h("i.ahead");
  ahead.style.left = `${used}%`;
  ahead.style.width = `${projected - used}%`;
  const name = windowName(window.label);
  const [lead] = window.note.split(" · ", 1);
  const note = window.status === "unknown" ? window.note : [h("b", {}, lead), window.note.slice(lead.length)];
  return h("div.window", { dataset: { status: window.status } },
    h("div.reading", {}, h("span", {}, name), h("strong", {}, `${percent}%`)),
    h("div.meter", { role: "meter", "aria-label": `${name} used`, "aria-valuemin": 0,
      "aria-valuemax": 100, "aria-valuenow": used }, fill, ahead),
    h("small", {}, note));
}

function providerCard(report) {
  assert(Object.hasOwn(NAMES, report.provider), `unknown provider ${report.provider}`);
  assert(Array.isArray(report.windows), "a provider report lists its windows");
  const head = h("header", {}, h("h2", {}, NAMES[report.provider]), report.plan && h("span.plan", {}, report.plan));
  if (report.error) {
    return h("article.provider.unavailable", {}, head,
      h("p", {}, h("strong", {}, "Not available"), h("small", {}, report.error)));
  }
  return h("article.provider", {}, head, ...report.windows.map(windowRow));
}

/** The daemon supplies the status. Only the faint projection depends on the rest of the note. */
function parsedWindow(line) {
  const [, label, percent, note] = line.match(/^  (\S.*?) +[█░]+ +(\d{1,3})% +(.+)$/) ?? [];
  if (!label || Number(percent) > 100) return null;
  const [lead] = note.split(" · ", 1);
  if (!Object.hasOwn(STATUSES, lead)) return null;
  const used = Number(percent);
  const end = note.match(/ends near (\d+)%$/);
  const projected = note.endsWith("before reset") ? 100 : Number(end?.[1] ?? used);
  return { label, used, status: STATUSES[lead], note, pace: { projected } };
}

function parsedReport(block) {
  const [title, ...lines] = block.split("\n");
  const [, name, plan, error] = title.match(/^([^ :]+)(?: · (.+)|: not available \((.+)\))?$/) ?? [];
  const provider = Object.keys(NAMES).find((key) => NAMES[key] === name);
  if (!provider) return null;
  if (error) return lines.length ? null : { provider, error, windows: [] };
  if (!lines.length) return null;
  const windows = lines.map(parsedWindow);
  return windows.every(Boolean) ? { provider, plan, windows } : null;
}

/** The `/usage` chat answer drawn as the Usage tab's bars, or null for any other text. */
export function usageReply(text) {
  assert(typeof text === "string", "a chat answer is text");
  if (!/^Subscription usage, checked .+\.\n\n/.test(text)) return null;
  const [heading, ...blocks] = text.split("\n\n");
  const reports = blocks.map(parsedReport);
  // An answer this version cannot read, such as an older one, stays plain text.
  if (!reports.length || !reports.every(Boolean)) return null;
  return h("div.usage-reply", {}, h("p", {}, heading), h("div.providers", {}, ...reports.map(providerCard)));
}

/** Local days ending today, oldest first, each `{ start, cost, orchestrator, setup, tokens, items, priced }`:
 * `cost` includes the `orchestrator` and `setup` parts, and `items` counts finished items only. */
export function spendByDay(spend, days, now) {
  assert(Array.isArray(spend) && Number.isInteger(days) && days > 0, "spend needs rows and a day count");
  const today = new Date(now * 1000);
  today.setHours(0, 0, 0, 0);
  const buckets = Array.from({ length: days }, (_, index) => {
    const start = new Date(today);
    start.setDate(today.getDate() - (days - 1 - index));
    return { start: start.getTime() / 1000, cost: 0, orchestrator: 0, setup: 0, tokens: 0, items: 0, priced: 0 };
  });
  for (const row of spend) {
    const index = buckets.findLastIndex((bucket) => bucket.start <= row.at);
    if (index < 0) continue;
    const bucket = buckets[index];
    // The answers of the setup assistant are spend of their own, never items.
    const part = ["orchestrator", "setup"].find((source) => source === row.source);
    if (!part) bucket.items += 1;
    bucket.tokens += row.tokens;
    if (row.cost_usd != null) {
      bucket.cost += row.cost_usd;
      if (part) bucket[part] += row.cost_usd;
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
  const orchestrator = buckets.reduce((sum, day) => sum + day.orchestrator, 0);
  const setup = buckets.reduce((sum, day) => sum + day.setup, 0);
  const assisted = setup ? `, setup assistant ${setup < 0.005 ? "under $0.01" : cost(setup)}` : "";
  const priced = buckets.some((day) => day.priced > 0);
  const count = buckets.reduce((sum, day) => sum + day.items, 0);
  const used = buckets.reduce((sum, day) => sum + day.tokens, 0);
  const today = buckets.at(-1);
  const weekly = data.history.filter((series) => / weekly$|^weekly$/.test(series.label));
  return [
    h("div.stats", {},
      stat("Aeon spend", priced ? cost(total) : "no figure",
        `${count} item${count === 1 ? "" : "s"} finished${orchestrator ? `, orchestrator ${cost(orchestrator)}` : ""}${assisted}`),
      stat("Per day", priced ? cost(total / days) : "no figure", `today ${today.priced ? cost(today.cost) : "none"}`),
      stat("Tokens", tokens(used), "across all engines")),
    h("figure.chart", {}, h("figcaption", {}, h("h3", {}, "Spend per day"),
      h("small", {}, "Engine-reported cost of Aeon's items, by the day they finished, of the orchestrator's turns and of the setup assistant's answers.")),
      spendChart(buckets)),
    h("figure.chart", {}, h("figcaption", {}, h("h3", {}, "Weekly limits"),
      h("small", {}, "Share of each weekly limit used, checked every 15 minutes while Aeon runs.")),
      lineChart(weekly.map((series) => ({ ...series, name: seriesName(series) })), now - days * DAY, now)),
  ];
}

export function mountUsage(root) {
  let range = "week";
  let data = null;
  let latest = 0;
  const note = h("p", {}, "Subscription limits as Claude, Codex and agy report them.");
  const legend = h("ul.usage-key", {},
    h("li", { dataset: { status: "on_pace" } }, h("b", {}, "On pace"), " lasts until reset"),
    h("li", { dataset: { status: "at_risk" } }, h("b", {}, "At risk"), " runs out before reset"),
    h("li", { dataset: { status: "out" } }, h("b", {}, "Nearly out"), " 90% or more used"));
  const cards = h("div.providers", { "aria-busy": "true" }, h("p.muted", {}, "Checking each provider…"));
  const body = h("div.trends");
  const toggle = h("div.segmented", { role: "group", "aria-label": "Period" });
  const reload = h("button.button.quiet", { type: "button", onclick: () => load() }, "Refresh");
  const header = h("header.page-title", {}, h("div", {}, h("h1", {}, "Usage"), note), reload);
  root.replaceChildren(h("div.page.usage-page", {}, header, cards, legend,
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
      cards.replaceChildren(...answer.providers.map(providerCard));
      cards.removeAttribute("aria-busy");
      paint();
    } catch (err) {
      if (request === latest) cards.replaceChildren(h("p", {}, `Could not read usage: ${err.message}`));
    } finally {
      if (request === latest) reload.disabled = false;
    }
  }
  load();
  return () => {
    latest += 1;
  };
}
