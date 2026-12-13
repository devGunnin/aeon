// One item: its facts, what it was asked, how it ended, its live log and its diff.

import { get, post } from "./api.js";
import { meander } from "./agents.js";
import { assert, clock, cost, duration, h, nowSecs, present, toast, tokens } from "./dom.js";
import { inline, markdown } from "./markdown.js";
import { putItem, state, subscribe } from "./state.js";

const LOG_PAGE = 500;
const LOG_RETRY_MS = 3000;
const NEAR_BOTTOM_PX = 60;

function fact(label, value) {
  if (value === null || value === undefined || value === "") return null;
  return h("div.item-fact", {}, h("dt", {}, label), h("dd", {}, value));
}

/** The orchestrator's follow-up, whose usage the item's totals include. */
function followUpText(record) {
  if (!record) return null;
  if (record.limit === 0) return "off";
  assert(record.exchanges <= record.limit, "a run stays within its follow-up limit");
  const side = (name, count, usd) => `${name} ${tokens(count)} tokens, ${cost(usd)}`;
  return [
    `${record.exchanges} of ${record.limit} exchanges`,
    side("first turn", record.first_tokens, record.first_cost_usd),
    side("worker after", record.worker_tokens, record.worker_cost_usd),
    side("orchestrator", record.orchestrator_tokens, record.orchestrator_cost_usd),
  ].join(" · ");
}

function updateLiveFacts(head, item, rows) {
  const agent = state.agents.find((each) => each.item_id === item.id);
  head.dataset.phase = phaseOf(item, agent);
  const live = agent ?? item;
  const end = item.finished_at ?? nowSecs();
  const values = [
    item.started_at ? duration(agent?.elapsed_secs ?? end - item.started_at) : "",
    item.started_at ? tokens(live.tokens) : "",
    item.started_at ? cost(live.cost_usd) : "",
    agent?.activity ?? "",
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
      putItem((await post(`/api/items/${item.id}/${verb}`)).item);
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
    "div.item-actions",
    {},
    open && h("button.button", { type: "button", onclick: cancel }, "Cancel item"),
    again && h("button.button.button-primary", { type: "button", onclick: retry }, "Retry item"),
    stopping && h("span.state", { dataset: { state: "blocked" } }, "stopping"),
  );
}

function phaseOf(item, agent) {
  if (agent) return agent.phase;
  return { succeeded: "done", failed: "failed", cancelled: "cancelled" }[item.state] ?? "idle";
}

function section(className, title, body) {
  return h(`section.${className}`, {}, h("h2", {}, title), body);
}

function renderHead(head, item) {
  assert(typeof item.title === "string" && typeof item.state === "string", "an item has a title and a state");
  const liveRows = ["Time", "Tokens", "Cost", "Now"].map((label) =>
    h("div.item-fact", {}, h("dt", {}, label), h("dd")),
  );
  const [time, usage, spend, activity] = liveRows;
  const pr = item.pr_url && h("a", { href: item.pr_url, target: "_blank", rel: "noopener noreferrer" }, item.pr_url);
  const facts = h(
    "dl.item-facts",
    {},
    fact("Repository", item.repo),
    fact("Agent", [item.engine, item.model, item.effort].filter(Boolean).join(" ")),
    fact("Run", item.attempt > 0 ? String(item.attempt) : null),
    time,
    usage,
    spend,
    fact("Follow-up", followUpText(item.follow_up)),
    fact("Branch", item.branch),
    fact("Commit", item.commit_sha?.slice(0, 12)),
    fact("Pull request", pr),
    fact("Merged", item.merged_at ? clock(item.merged_at) : null),
    fact("Waiting", item.waiting),
    activity,
  );
  const briefText = h("div.prose", {}, markdown(item.brief ?? ""));
  const brief = h("details.item-brief", {}, h("summary", {}, "The brief"), briefText);
  const parts = [
    h("a.back", { href: "#/queue" }, "Queue"),
    h("h1.page-title", {}, h("span.item-id", {}, `#${item.id}`), ` ${item.title}`),
    h("p.item-state", {}, h("span.state", { dataset: { state: item.state } }, item.state)),
    meander(),
    facts,
    actions(item),
    item.error && section("item-error", "Why it failed", h("p", {}, item.error)),
    item.result && section("item-result", "The agent's report", h("div.prose", {}, markdown(item.result))),
    item.brief && brief,
  ];
  head.replaceChildren(...present(parts));
  return () => updateLiveFacts(head, item, liveRows);
}

function logLine(entry) {
  return h(
    "div.log-line",
    { dataset: { kind: entry.kind } },
    h("time", {}, clock(entry.at)),
    h("span.log-text", {}, entry.kind === "text" ? inline(entry.text) : entry.text),
  );
}

/** Shows an item's log rows in id order; `add` skips the ones already shown. */
function logRows(host) {
  let last = 0;
  const add = (entries, { cut = false } = {}) => {
    assert(Array.isArray(entries), "log rows come as a list");
    const fresh = entries.filter((entry) => entry.id > last);
    if (fresh.length === 0) return;
    const follow = host.scrollHeight - host.scrollTop - host.clientHeight < NEAR_BOTTOM_PX;
    if (last === 0) host.replaceChildren(...present([cut && h("p.empty", {}, "Earlier rows are not shown.")]));
    last = fresh[fresh.length - 1].id;
    host.append(...fresh.map(logLine));
    if (follow) host.scrollTop = host.scrollHeight;
  };
  return { add, last: () => last };
}

/** Reads the log's tail when `tail` is set, else every row after the last one shown. */
async function readLog(id, rows, tail) {
  if (tail) {
    // One row more than a page tells whether the tail leaves earlier rows out.
    const { log } = await get(`/api/items/${id}/log?limit=${LOG_PAGE + 1}`);
    assert(Array.isArray(log), "the log comes as a list");
    rows.add(log.slice(-LOG_PAGE), { cut: log.length > LOG_PAGE });
    return;
  }
  for (;;) {
    // `after=0` reads from the first row: a log that was empty has all of it to catch up.
    const { log } = await get(`/api/items/${id}/log?after=${rows.last()}&limit=${LOG_PAGE}`);
    assert(Array.isArray(log), "the log comes as a list");
    rows.add(log);
    if (log.length < LOG_PAGE) return;
  }
}

/** Loads the item's log and keeps appending what the live stream brings. */
function mountLog(host, id) {
  const rows = logRows(host);
  // Live rows wait in `held` while a load reads the older ones: shown first, they would
  // move the cursor past rows the load has yet to bring.
  let held = [];
  let [loading, current, again, failing, mounted] = [false, false, false, false, true];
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
        await readLog(id, rows, tail);
        tail = false;
      } while (again);
      rows.add(held);
      current = true;
      failing = false;
    } catch (err) {
      // Tried again shortly: live rows are not shown until a load has closed the gap.
      if (!failing) toast(`Could not load the log: ${err.message}`, "error");
      failing = true;
      if (mounted) retry = window.setTimeout(load, LOG_RETRY_MS);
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
  host.replaceChildren(h("p.empty", {}, "Nothing yet. The log fills in as the agent works."));
  load();
  // After a dropped connection the stream has skipped rows: read them.
  const stops = [subscribe("log", onRow), subscribe("online", (online) => online && load())];
  return () => {
    mounted = false;
    window.clearTimeout(retry);
    stops.forEach((stop) => stop());
  };
}

function diffLine(line) {
  let kind = "same";
  if (line.startsWith("diff --git")) kind = "file";
  else if (line.startsWith("@@")) kind = "hunk";
  else if (/^(\+\+\+|---|index |new file|deleted file|similarity|rename )/.test(line)) kind = "meta";
  else if (line.startsWith("+")) kind = "add";
  else if (line.startsWith("-")) kind = "del";
  return h("span.diff-line", { dataset: { kind } }, `${line}\n`);
}

async function loadDiff(host, id) {
  host.replaceChildren(h("p.empty", {}, "Reading the diff."));
  try {
    const result = await get(`/api/items/${id}/diff`);
    assert(typeof result.diff === "string", "the diff is text");
    if (result.diff === "") {
      let why = "The item has not started yet.";
      if (result.from) why = "Nothing has changed since the item started.";
      if (result.truncated) why = "There are changes, but none that can be shown here.";
      host.replaceChildren(h("p.empty", {}, why));
      return;
    }
    assert(typeof result.from === "string" && typeof result.to === "string", "a diff names its two ends");
    const end = result.to === "worktree" ? "the worktree as it is now" : result.to.slice(0, 40);
    const range = `${result.from.slice(0, 10)} to ${end}`;
    host.replaceChildren(
      h("p.diff-range", {}, range, result.truncated ? " (incomplete: not all of it is shown)" : ""),
      h("pre.diff", {}, result.diff.replace(/\n$/, "").split("\n").map(diffLine)),
    );
  } catch (err) {
    host.replaceChildren(h("p.empty", {}, `Could not read the diff: ${err.message}`));
  }
}

function mountTabs(host, id) {
  const log = h("div.log", { role: "log", "aria-label": "Agent log", tabindex: "0" });
  const diff = h("div.diff-pane", { hidden: true });
  const tab = (name, label) => {
    const selected = name === "log" ? "true" : "false";
    return h("button.tab", { type: "button", role: "tab", "aria-selected": selected, dataset: { tab: name } }, label);
  };
  const tabs = h("div.tabs", { role: "tablist" }, tab("log", "Log"), tab("diff", "Diff"));
  tabs.addEventListener("click", (event) => {
    const chosen = event.target.closest(".tab")?.dataset.tab;
    if (!chosen) return;
    for (const each of tabs.children) each.setAttribute("aria-selected", String(each.dataset.tab === chosen));
    log.hidden = chosen !== "log";
    diff.hidden = chosen !== "diff";
    if (chosen === "diff") loadDiff(diff, id);
  });
  host.replaceChildren(tabs, log, diff);
  return mountLog(log, id);
}

export function mountItem(root, id) {
  assert(Number.isInteger(id) && id > 0, "an item page needs an item id");
  const head = h("header.item-head", {});
  const work = h("section.item-work", {});
  root.replaceChildren(h("div.page", {}, head, work));
  let refreshLive = () => {};
  const render = () => {
    const item = state.items.get(id);
    if (!item) return;
    refreshLive = renderHead(head, item);
    refreshLive();
  };
  head.append(h("p.empty", {}, `Loading item #${id}.`));
  get(`/api/items/${id}`)
    .then(({ item }) => putItem(item))
    .catch((err) => head.replaceChildren(h("a.back", { href: "#/queue" }, "Queue"), h("p.empty", {}, err.message)));
  const stops = [
    subscribe("items", (changed) => changed === id && render()),
    subscribe("agents", () => refreshLive()),
    mountTabs(work, id),
  ];
  return () => stops.forEach((stop) => stop());
}
