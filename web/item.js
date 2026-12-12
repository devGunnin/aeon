// One item: its facts, what it was asked, how it ended, its live log and its diff.

import { get, post } from "./api.js";
import { meander } from "./agents.js";
import { assert, clock, cost, duration, h, present, toast, tokens } from "./dom.js";
import { inline, markdown } from "./markdown.js";
import { putItem, state, subscribe } from "./state.js";

const LOG_PAGE = 500;
const NEAR_BOTTOM_PX = 60;

function fact(label, value) {
  if (value === null || value === undefined || value === "") return null;
  return h("div.item-fact", {}, h("dt", {}, label), h("dd", {}, value));
}

function facts(item, agent) {
  const live = agent ?? item;
  const end = item.finished_at ?? Math.floor(Date.now() / 1000);
  const time = item.started_at ? duration(agent ? agent.elapsed_secs : end - item.started_at) : null;
  const pr = item.pr_url && h("a", { href: item.pr_url, target: "_blank", rel: "noopener noreferrer" }, item.pr_url);
  return h(
    "dl.item-facts",
    {},
    fact("Repository", item.repo),
    fact("Agent", [item.engine, item.model, item.effort].filter(Boolean).join(" ")),
    fact("Run", item.attempt > 0 ? String(item.attempt) : null),
    fact("Time", time),
    fact("Tokens", item.started_at ? tokens(live.tokens) : null),
    fact("Cost", item.started_at ? cost(live.cost_usd) : null),
    fact("Branch", item.branch),
    fact("Commit", item.commit_sha?.slice(0, 12)),
    fact("Pull request", pr),
    fact("Merged", item.merged_at ? clock(item.merged_at) : null),
    fact("Waiting", item.waiting),
    fact("Now", agent?.activity),
  );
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
  const agent = state.agents.find((each) => each.item_id === item.id);
  head.dataset.phase = phaseOf(item, agent);
  assert(typeof item.title === "string" && typeof item.state === "string", "an item has a title and a state");
  const briefText = h("div.prose", {}, markdown(item.brief ?? ""));
  const brief = h("details.item-brief", {}, h("summary", {}, "The brief"), briefText);
  const parts = [
    h("a.back", { href: "#/queue" }, "Queue"),
    h("h1.page-title", {}, h("span.item-id", {}, `#${item.id}`), ` ${item.title}`),
    h("p.item-state", {}, h("span.state", { dataset: { state: item.state } }, item.state)),
    meander(),
    facts(item, agent),
    actions(item),
    item.error && section("item-error", "Why it failed", h("p", {}, item.error)),
    item.result && section("item-result", "The agent's report", h("div.prose", {}, markdown(item.result))),
    item.brief && brief,
  ];
  head.replaceChildren(...present(parts));
}

function logLine(entry) {
  return h(
    "div.log-line",
    { dataset: { kind: entry.kind } },
    h("time", {}, clock(entry.at)),
    h("span.log-text", {}, entry.kind === "text" ? inline(entry.text) : entry.text),
  );
}

/** Loads the item's log and keeps appending what the live stream brings. */
function mountLog(host, id) {
  let last = 0;
  const append = (entries) => {
    const fresh = entries.filter((entry) => entry.id > last);
    if (fresh.length === 0) return;
    const follow = host.scrollHeight - host.scrollTop - host.clientHeight < NEAR_BOTTOM_PX;
    if (last === 0) host.replaceChildren();
    last = fresh[fresh.length - 1].id;
    host.append(...fresh.map(logLine));
    if (follow) host.scrollTop = host.scrollHeight;
  };
  const load = async () => {
    const query = last === 0 ? `limit=${LOG_PAGE}` : `after=${last}&limit=${LOG_PAGE}`;
    try {
      append((await get(`/api/items/${id}/log?${query}`)).log);
    } catch (err) {
      toast(`Could not load the log: ${err.message}`, "error");
    }
  };
  host.replaceChildren(h("p.empty", {}, "Nothing yet. The log fills in as the agent works."));
  load();
  const stops = [
    subscribe("log", (entry) => entry.item_id === id && append([entry])),
    // After a dropped connection the stream may have skipped rows: read them.
    subscribe("online", (online) => online && load()),
  ];
  return () => stops.forEach((stop) => stop());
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
      const why = result.from ? "Nothing has changed since the item started." : "The item has not started yet.";
      host.replaceChildren(h("p.empty", {}, why));
      return;
    }
    assert(typeof result.from === "string" && typeof result.to === "string", "a diff names its two ends");
    const end = result.to === "worktree" ? "the worktree as it is now" : result.to.slice(0, 40);
    const range = `${result.from.slice(0, 10)} to ${end}`;
    host.replaceChildren(
      h("p.diff-range", {}, range, result.truncated ? " (cut: too long to show in full)" : ""),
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
  const render = () => {
    const item = state.items.get(id);
    if (item) renderHead(head, item);
  };
  head.append(h("p.empty", {}, `Loading item #${id}.`));
  get(`/api/items/${id}`)
    .then(({ item }) => putItem(item))
    .catch((err) => head.replaceChildren(h("a.back", { href: "#/queue" }, "Queue"), h("p.empty", {}, err.message)));
  const stops = [
    subscribe("items", (changed) => changed === id && render()),
    subscribe("agents", render),
    mountTabs(work, id),
  ];
  return () => stops.forEach((stop) => stop());
}
