// One item: its facts, what it was asked, how it ended, its live log and its diff.

import { get, getThrough, post } from "./api.js";
import { choices } from "./agents.js";
import { diffFiles } from "./diff.js";
import { assert, clock, cost, duration, h, icon, pageTitle, present, readingPlace, returnToPlace, toast, tokens } from "./dom.js";
import { active, elapsedTime, story, target, updateSignal } from "./queue.js";
import { inline, markdown } from "./markdown.js";
import { loadShelf, putItem, showAssets, state, subscribe } from "./state.js";

const LOG_PAGE = 500;
const LOG_RETRY_MS = 3000;
const NEAR_BOTTOM_PX = 60;
// From this page width the brief has room beside the log and starts open.
const ROOMY_PX = 1400;
/** Where the operator left each item's log when they had scrolled up, by item id. */
const logPlaces = new Map();

function fact(label, value) {
  if (value === null || value === undefined || value === "") return null;
  return h("div.item-fact", {}, h("dt", {}, label), h("dd", {}, value));
}

function updateLiveFacts(info, item, rows, meter) {
  const agent = active(item) && state.agents.find((each) => each.item_id === item.id);
  info.dataset.phase = agent?.phase ?? ({ succeeded: "done", failed: "failed", cancelled: "cancelled" }[item.state] ?? "idle");
  updateSignal(meter, item, agent);
  const live = agent || item;
  const started = item.started_at != null && !["queued", "blocked"].includes(item.state);
  const elapsed = elapsedTime(item, agent);
  const values = [
    started && elapsed != null ? duration(elapsed) : "",
    started && live.tokens != null ? tokens(live.tokens) : "",
    started ? cost(live.cost_usd) : "",
    active(item) && (agent || item.activity || item.cancel_requested) ? story(item, agent) : "",
  ];
  assert(rows.length === values.length, "every live fact has a row");
  for (const [index, row] of rows.entries()) {
    const value = row.lastElementChild;
    assert(value?.tagName === "DD", "a fact row ends with its value");
    if (value.textContent !== values[index]) value.textContent = values[index];
    row.hidden = values[index] === "";
  }
}

function actions(item) {
  const act = async (verb, done) => {
    try {
      const result = await post(`/api/items/${item.id}/${verb}`);
      assert(result.item?.id === item.id, "the action returned the requested item");
      assert(typeof result.item.state === "string", "the action returned an item state");
      putItem(result.item);
      toast(done);
    } catch (err) {
      toast(err.message, "error");
    }
  };
  const open = ["queued", "running", "blocked"].includes(item.state) && !item.cancel_requested;
  const again = ["failed", "cancelled", "blocked"].includes(item.state);
  const stopping = Boolean(item.cancel_requested) && item.state === "running";
  const cancel = () => act("cancel", `Cancelling #${item.id}`);
  const retry = () => act("retry", `Queued #${item.id} again`);
  return h(
    "div.item-actions.inline",
    {},
    open && h("button.button", { type: "button", dataset: { action: "cancel" }, onclick: cancel }, "Cancel item"),
    again && h("button.button.primary", { type: "button", dataset: { action: "retry" }, onclick: retry }, "Retry item"),
    stopping && h("span.muted", {}, "Stopping…"),
  );
}

function relations(label, ids) {
  if (ids.length === 0) return null;
  return fact(label, h("ul.relations", {}, ids.map((id) => {
    const item = state.items.get(id);
    return h("li", {}, h("a", { href: `#/item/${id}` }, h("span.ref", {}, `#${id}`), item && ` ${item.title}`),
      item && h(`span.relation-state.${item.state}`, { title: item.state, "aria-label": item.state, role: "img" }, icon(item.state, 14)));
  })));
}

/** Open items that cannot start before this one succeeds. */
function dependents(id) {
  return [...state.items.values()].filter((item) => (item.state === "queued" || item.state === "blocked") &&
    item.depends_on?.includes(id)).map((item) => item.id);
}

function itemFacts(item, rows) {
  assert(rows.length === 4, "the facts include time, usage, spend and activity");
  const [time, usage, spend, activity] = rows;
  const pr = item.pr_url && (/^https?:\/\//i.test(item.pr_url)
    ? h("a.ref", { href: item.pr_url, target: "_blank", rel: "noopener noreferrer" }, item.pr_url, " ↗")
    : item.pr_url);
  return h("dl.item-facts", {},
    fact("Repository", item.repo),
    fact("Agent", choices(item)),
    fact("Run", item.attempt > 0 ? String(item.attempt) : null),
    time, usage, spend,
    relations("Builds on", item.stack_on ? [item.stack_on] : []),
    relations("After", (item.depends_on ?? []).filter((id) => id !== item.stack_on)),
    relations("Unblocks", dependents(item.id)),
    fact("Works", target(item)),
    fact("Branch", item.branch),
    fact("Commit", item.commit_sha?.slice(0, 12)),
    fact("Pull request", pr),
    fact("Merged", item.merged_at ? clock(item.merged_at) : null),
    fact("Waiting", item.waiting), activity);
}

/** Opens the panel on this item's assets; there is no button while there are none. */
function assetsButton(id) {
  const count = h("span.count");
  const button = h("button.button.item-assets", { type: "button", onclick: () => showAssets(id) }, icon("assets", 16), "Assets", count);
  const show = () => {
    const { length } = state.shelves.get(id)?.assets ?? [];
    count.textContent = length;
    button.hidden = length === 0;
  };
  return { button, show };
}

function itemView(id) {
  const back = h("a.back.inline", { href: "#/queue" }, icon("back", 14), "Queue");
  const title = h("span");
  const heading = document.createDocumentFragment();
  heading.append(h("span.muted", {}, `#${id}`), " ", title);
  const tools = h("div");
  const assets = assetsButton(id);
  const badge = h("div.between");
  const meter = h("span");
  const facts = h("div");
  const brief = h("details.brief.item-brief", {}, h("summary", {}, "Brief"), h("div.prose"));
  const info = h("section.item-info.item-head", {}, badge, facts, brief);
  brief.hidden = true;
  const report = h("div.item-report");
  const work = h("div");
  const split = h("div.split", {}, info, h("section.run", {}, report, work));
  const header = pageTitle(heading, h("div.inline", {}, tools, assets.button));
  header.hidden = true;
  const status = h("p.empty.muted", {}, `Loading item #${id}.`);
  const page = h("div.page.detail", {}, back, status, header, split);
  let previous;
  function show(item) {
    assert(item.id === id && typeof item.title === "string", "the detail matches the requested item");
    assert(typeof item.state === "string", "the item has a state");
    // An event can come before the texts, which it may lack.
    status.hidden = typeof item.brief === "string";
    header.hidden = false;
    title.textContent = item.title;
    document.title = `#${id} ${item.title} · Aeon`;
    if (previous?.state !== item.state || previous.cancel_requested !== item.cancel_requested) {
      const focused = tools.contains(document.activeElement) && document.activeElement.dataset.action;
      tools.replaceChildren(actions(item));
      if (focused) {
        const next = tools.querySelector(`[data-action="${focused}"]`) ?? tools.querySelector("button") ?? back;
        next.focus({ preventScroll: true });
      }
    }
    badge.replaceChildren(h(`span.item-state.inline.${item.state}`, {}, icon(item.state), item.state), meter);
    const rows = ["Time", "Tokens", "Cost", "Now"].map((label) => h("div.item-fact", {}, h("dt", {}, label), h("dd")));
    const focusedPR = facts.contains(document.activeElement);
    facts.replaceChildren(itemFacts(item, rows));
    if (focusedPR) (facts.querySelector("a") ?? back).focus({ preventScroll: true });
    if (previous?.brief == null) brief.open = ["queued", "blocked"].includes(item.state) || page.clientWidth >= ROOMY_PX;
    if (item.brief !== previous?.brief) brief.lastElementChild.replaceChildren(markdown(item.brief ?? "", { repo: item.repo }));
    brief.hidden = !item.brief;
    if (item.error !== previous?.error || item.result !== previous?.result) {
      report.replaceChildren(...present([
        item.error && h("section.item-error", {}, h("h3", {}, "Why it failed"), h("p", {}, item.error)),
        item.result && h("section.item-result", {}, h("h3", {}, "Agent report"), h("div.prose", {}, markdown(item.result, { repo: item.repo }))),
      ]));
    }
    previous = item;
    return () => updateLiveFacts(info, item, rows, meter);
  }
  return { page, status, work, show, showAssetCount: assets.show };
}

function logLine(entry) {
  assert(typeof entry.text === "string", "a log row contains text");
  assert(["tool", "text", "note"].includes(entry.kind), "a log row has a recognized kind");
  return h(
    "div.log-line",
    { dataset: { kind: entry.kind, id: entry.id } },
    h("time", {}, clock(entry.at)),
    entry.kind === "tool" ? icon("terminal", 16) : h("i", { "aria-hidden": "true" }),
    h(entry.kind === "tool" ? "span.log-text.mono" : "span.log-text.prose", {}, entry.kind === "text" ? inline(entry.text) : entry.text),
  );
}

function followingLog(host) {
  return host.scrollHeight - host.scrollTop - host.clientHeight < NEAR_BOTTOM_PX;
}

/** Remembers the place in the log; behind the diff or still empty it has none to read. */
function keepLogPlace(host, id) {
  if (host.hidden || !host.querySelector(".log-line")) return;
  if (followingLog(host)) logPlaces.delete(id);
  else logPlaces.set(id, readingPlace(host, "id"));
}

function showLogPlace(host, id) {
  const place = logPlaces.get(id);
  if (!place || !returnToPlace(host, "id", place)) host.scrollTop = host.scrollHeight;
}

function logRows(host, id) {
  let last = 0;
  const add = (entries, { cut = false } = {}) => {
    assert(Array.isArray(entries), "log rows come as a list");
    assert(entries.every((entry, index) => Number.isSafeInteger(entry.id) &&
      (index === 0 || entry.id > entries[index - 1].id)), "log row ids are ordered");
    const fresh = entries.filter((entry) => entry.id > last);
    if (fresh.length === 0) return;
    const first = last === 0;
    const follow = !host.hidden && !first && followingLog(host);
    if (first) host.replaceChildren(...present([cut && h("p.empty.muted", {}, "Earlier rows are not shown.")]));
    host.append(...fresh.map(logLine));
    last = fresh[fresh.length - 1].id;
    if (first) showLogPlace(host, id);
    else if (follow) host.scrollTop = host.scrollHeight;
  };
  return { add, last: () => last };
}

/** Reads the log's tail when `tail` is set, else every row after the last one shown. */
async function readLog(id, rows, tail, signal) {
  if (tail) {
    // One row more than a page tells whether the tail leaves earlier rows out.
    const { log } = await get(`/api/items/${id}/log?limit=${LOG_PAGE + 1}`, { signal });
    if (signal.aborted) return;
    assert(Array.isArray(log), "the log comes as a list");
    assert(log.length <= LOG_PAGE + 1, "the log tail fits within the requested page");
    rows.add(log.slice(-LOG_PAGE), { cut: log.length > LOG_PAGE });
    return;
  }
  for (;;) {
    // `after=0` reads from the first row: a log that was empty has all of it to catch up.
    const after = rows.last();
    const { log } = await get(`/api/items/${id}/log?after=${after}&limit=${LOG_PAGE}`, { signal });
    if (signal.aborted) return;
    assert(Array.isArray(log), "the log comes as a list");
    assert(log.length <= LOG_PAGE, "the catch-up log fits within the requested page");
    assert(log.every((entry) => entry.id > after), "a catch-up page advances the log cursor");
    rows.add(log);
    if (log.length < LOG_PAGE) return;
  }
}

/** Loads the item's log and keeps appending what the live stream brings. */
function mountLog(host, id, signal) {
  const rows = logRows(host, id);
  // Live rows wait in `held` while a load reads the older ones: shown first, they would
  // move the cursor past rows the load has yet to bring.
  let held = [];
  let [loading, current, again, failing] = [false, false, false, false];
  let retry = 0;
  // Only the first load takes the tail: later ones must not skip a row.
  let tail = true;
  const load = async () => {
    // A load asked for while one runs (the link came back) makes that one read once more.
    again = loading;
    if (loading) return;
    loading = true;
    current = false;
    window.clearTimeout(retry);
    try {
      do {
        again = false;
        await readLog(id, rows, tail, signal);
        if (signal.aborted) return;
        tail = false;
      } while (again);
      rows.add(held);
      current = true;
      failing = false;
    } catch (err) {
      if (signal.aborted) return;
      // Tried again shortly: live rows are not shown until a load has closed the gap.
      if (!failing) toast(`Could not load the log: ${err.message}`, "error");
      failing = true;
      retry = window.setTimeout(load, LOG_RETRY_MS);
    } finally {
      held = [];
      loading = false;
    }
  };
  const onRow = (entry) => {
    if (entry.item_id !== id) return;
    if (current) rows.add([entry]);
    else if (loading) held.push(entry);
  };
  host.replaceChildren(h("p.empty.muted", {}, "Nothing yet. The log fills in as the agent works."));
  load();
  // After a dropped connection the stream has skipped rows: read them.
  const stops = [subscribe("log", onRow), subscribe("online", (online) => online && load())];
  return () => {
    window.clearTimeout(retry);
    stops.forEach((stop) => stop());
    keepLogPlace(host, id);
  };
}

async function loadDiff(host, id, signal) {
  const pane = h("div", {}, h("p.empty.muted", {}, "Reading the diff."));
  host.replaceChildren(pane);
  try {
    const result = await get(`/api/items/${id}/diff`, { signal });
    if (signal.aborted) return;
    assert(typeof result.diff === "string", "the diff is text");
    if (result.diff === "") {
      let why = "The item has not started yet.";
      if (result.from) why = "Nothing has changed since the item started.";
      if (result.truncated) why = "There are changes, but none that can be shown here.";
      pane.replaceChildren(h("p.empty.muted", {}, why));
      return;
    }
    assert(typeof result.from === "string" && typeof result.to === "string", "a diff names its two ends");
    const end = result.to === "worktree" ? "to the worktree as it is now" : `→ ${result.to.slice(0, 40)}`;
    pane.replaceChildren(diffFiles(result.diff),
      h("p.diff-range.muted.mono", {}, `${result.from.slice(0, 10)} ${end}`,
        result.truncated ? " (incomplete: not all of it is shown)" : ""));
  } catch (err) {
    if (signal.aborted) return;
    pane.replaceChildren(h("p.empty.muted", {}, `Could not read the diff: ${err.message}`));
  }
}

function mountTabs(host, id, signal) {
  const log = h("div.run-log", { role: "log", "aria-label": "Agent log", tabindex: "0" });
  const diff = h("div.diff-pane", { hidden: true });
  const tab = (name, label) => {
    const selected = name === "log" ? "true" : "false";
    return h("button.tab", { type: "button", "aria-pressed": selected, dataset: { tab: name } }, label);
  };
  const tabs = h("div.tabs", { role: "group", "aria-label": "Run activity" }, tab("log", "Log"), tab("diff", "Diff"));
  let diffRead;
  tabs.addEventListener("click", (event) => {
    const chosen = event.target.closest(".tab")?.dataset.tab;
    if (!chosen) return;
    assert(chosen === "log" || chosen === "diff", "the activity tab selects an existing pane");
    for (const each of tabs.children) each.setAttribute("aria-pressed", String(each.dataset.tab === chosen));
    keepLogPlace(log, id);
    log.hidden = chosen !== "log";
    diff.hidden = chosen !== "diff";
    if (chosen === "diff") {
      diffRead ??= loadDiff(diff, id, signal).finally(() => { diffRead = undefined; });
    } else {
      showLogPlace(log, id);
    }
  });
  host.replaceChildren(tabs, log, diff);
  return mountLog(log, id, signal);
}

export function mountItem(root, id) {
  assert(Number.isInteger(id) && id > 0, "an item page needs an item id");
  const view = itemView(id);
  root.replaceChildren(view.page);
  const controller = new AbortController();
  const { signal } = controller;
  const initial = state.items.get(id);
  let stopTabs = initial ? mountTabs(view.work, id, signal) : null;
  let refreshLive = () => {};
  const render = () => {
    refreshLive = view.show(state.items.get(id));
    refreshLive();
    stopTabs ??= mountTabs(view.work, id, signal);
  };
  let shelfRead = false;
  const showShelf = () => {
    view.showAssetCount();
    // The app holds the newest shelves; an older item's is read when its page is opened.
    if (shelfRead || !state.shelfLink.more || state.shelves.has(id)) return;
    shelfRead = true;
    loadShelf(id).catch((err) => toast(`Could not load the assets of #${id}: ${err.message}`, "error"));
  };
  getThrough(`/api/items/${id}`, { signal })
    .then(({ item }) => {
      if (signal.aborted) return;
      assert(item?.id === id, "the detail response matches the requested id");
      assert(typeof item.brief === "string", "the item detail includes its brief");
      const latest = state.items.get(id);
      // An event that came meanwhile is newer, but may lack the texts.
      const { brief, result } = item;
      putItem(latest && latest !== initial ? { ...latest, brief, result: latest.result === undefined ? result : latest.result } : item);
    })
    .catch((err) => {
      if (signal.aborted) return;
      view.status.hidden = false;
      view.status.textContent = err.message;
    });
  const stops = [
    subscribe("items", (changed) => {
      const related = () => state.items.get(changed)?.depends_on?.includes(id) || state.items.get(id)?.depends_on?.includes(changed);
      if (changed === id || (state.items.has(id) && related())) render();
    }),
    subscribe("agents", () => refreshLive()),
    subscribe("assets", showShelf),
  ];
  showShelf();
  return () => {
    controller.abort();
    stopTabs?.();
    stops.forEach((stop) => stop());
  };
}
