import { assert, clock, cost, duration, h, icon, nowSecs, pageTitle, signal, tokens } from "./dom.js";
import { state, subscribe } from "./state.js";

/** An agent silent for this long is pointed out; a long tool run can be legitimate. */
export const QUIET_SECS = 300;
const JUST_FINISHED_SECS = 900;
const JUST_FINISHED_MAX = 3;
// agents.css shows 5 of these, 14 on a wide view, and all once the list has two lanes.
const WAITING_PREVIEW = 5;
const WAITING_PREVIEW_MAX = 28;
const LIVE_HELPERS_MAX = 3;
const SETTLED_HELPERS = ["ok", "cancelled"];
const PHASE_WORDS = {
  idle: "idle",
  starting: "starting",
  thinking: "thinking",
  tool: "running a tool",
  shipping: "shipping",
  done: "succeeded",
  failed: "failed",
  cancelled: "cancelled",
};

function isQuiet(agent) {
  return agent.phase !== "idle" && agent.phase !== "shipping" && agent.quiet_secs >= QUIET_SECS;
}

/** Items that settled a moment ago stay in view as done or failed agents. */
function justFinished() {
  const since = nowSecs() - JUST_FINISHED_SECS;
  // A worker may still be listed for a moment after its item settled: show it once.
  const listed = new Set(state.agents.map((agent) => agent.item_id));
  const settled = [...state.items.values()].filter(
    (item) =>
      ["succeeded", "failed", "cancelled"].includes(item.state) &&
      item.finished_at >= since &&
      !listed.has(item.id),
  );
  settled.sort((a, b) => b.finished_at - a.finished_at);
  return settled.slice(0, JUST_FINISHED_MAX).map((item) => ({
    id: `item-${item.id}`,
    kind: "worker",
    item_id: item.id,
    title: item.title,
    repo: item.repo,
    engine: item.engine,
    model: item.model,
    effort: item.effort,
    phase: item.state === "succeeded" ? "done" : item.state,
    elapsed_secs: item.started_at ? item.finished_at - item.started_at : 0,
    finished_at: item.finished_at,
    tokens: item.tokens,
    cost_usd: item.cost_usd,
    activity: item.error || item.pr_url || item.commit_sha || "",
    quiet_secs: 0,
  }));
}

export function workingCount() {
  return state.agents.filter((agent) => agent.phase !== "idle").length + state.bus.activeHelpers.size;
}

function warning(agent) {
  if (isQuiet(agent)) return `Quiet for ${duration(agent.quiet_secs)}`;
  const item = state.items.get(agent.item_id);
  return item?.state === "running" && item.cancel_requested ? "Stopping" : "";
}

function waitingItems() {
  return [...state.items.values()].filter((item) => item.state === "queued" || item.state === "blocked");
}

const counted = (count, noun) => `${count} ${noun}${count === 1 ? "" : "s"}`;

function subtitle() {
  const agents = state.agents.filter((agent) => agent.phase !== "idle").length;
  const helpers = state.bus.activeHelpers.size;
  if (agents + helpers === 0) return "No agents at work.";
  return [`${counted(agents, "agent")} at work`, helpers && counted(helpers, "subagent")].filter(Boolean).join(", ");
}

/** The time in its largest unit only: a row at rest should not tick every second. */
function roughly(secs) {
  return secs < 3600 ? duration(secs).split(" ")[0] : duration(secs);
}

function thread() {
  return h("section.agent-thread", { hidden: true }, h("h4"), h("ol"));
}

/** Cards the operator opened, so the page comes back at the height it was left. */
const openCards = new Set();

/** One line per agent and its subagents; everything else waits inside the disclosures. */
function createTile(agent) {
  const remember = () => (card.open ? openCards.add(agent.id) : openCards.delete(agent.id));
  const card = h("details.agent-card", { open: openCards.has(agent.id), ontoggle: remember },
    h("summary.agent-row", {},
      h("span.agent-mark"),
      h("h3", {}, agent.item_id && h("span.agent-id", {}, `#${agent.item_id} `), h("span.agent-name")),
      h("span.agent-time"), icon("next", 14)),
    h("div.agent-detail", {},
      h("p.agent-activity"),
      h("p.agent-facts", {}, h("span.agent-phase"), h("span.agent-choices")),
      h("div.usage"),
      agent.item_id && h("a.ref", { href: `#/item/${agent.item_id}` }, `Open item #${agent.item_id}`),
      thread()));
  const finished = h("button.agent-finished", { type: "button", hidden: true, onclick: () => {
    card.open = true;
    card.firstElementChild.focus({ preventScroll: true });
  } });
  return h("article.agent", { dataset: { agent: agent.id, kind: agent.kind } },
    card, h("p.agent-alert", { hidden: true }), h("ul.agent-helpers"), finished);
}

function setText(root, selector, text) {
  const el = root.querySelector(selector);
  assert(el !== null, `an agent tile has ${selector}`);
  if (el.textContent !== text) el.textContent = text;
}

export function choices({ engine, model, effort }) {
  const parts = [engine, model, effort];
  assert(parts.every((value) => value == null || typeof value === "string"), "agent choices are text");
  return parts.filter(Boolean).join(" · ");
}

export function reportedChoices(agent) {
  const run = agent.phase === "idle" ? null : state.bus.runs.get(agent.id);
  return {
    engine: run?.engine ?? agent.engine,
    model: run?.model ?? agent.model,
    effort: run?.effort ?? agent.effort,
  };
}

const OUTCOME_ICONS = { done: "succeeded", failed: "failed", cancelled: "cancelled" };

/** Motion means progress: a quiet, stopping or idle agent gets a still mark. */
function updateMark(host, agent, alert) {
  const moving = !alert && ["starting", "thinking", "tool", "shipping"].includes(agent.phase);
  const mark = moving ? agent.phase : OUTCOME_ICONS[agent.phase] ?? (alert ? "quiet" : "idle");
  if (host.dataset.mark === mark) return;
  host.dataset.mark = mark;
  const outcome = OUTCOME_ICONS[agent.phase];
  host.replaceChildren(moving ? signal(mark) : outcome ? icon(outcome, 18) : h("i.dot"));
}

function updateAlert(row, alert) {
  const line = row.querySelector(".agent-alert");
  assert(line !== null, "an agent row has a place for its warning");
  if (line.textContent !== alert) line.textContent = alert;
  line.hidden = !alert;
}

function updateUsage(host, values) {
  assert(host.classList.contains("usage"), "usage figures have their own container");
  const parts = values.filter(Boolean);
  assert(parts.every((part) => typeof part === "string"), "each displayed figure is formatted");
  parts.forEach((value, index) => {
    const part = host.children[index];
    if (!part) host.append(h("span", {}, value));
    else if (part.textContent !== value) part.textContent = value;
  });
  while (host.children.length > parts.length) host.lastElementChild.remove();
}

function updateTile(tile, agent) {
  assert(tile.dataset.agent === agent.id, "the tile belongs to this agent");
  assert(Number.isFinite(agent.elapsed_secs) && Number.isFinite(agent.quiet_secs), "an agent has its times");
  tile.dataset.phase = agent.phase;
  const alert = warning(agent);
  setText(tile, ".agent-name", agent.title);
  updateMark(tile.querySelector(".agent-mark"), agent, alert);
  updateAlert(tile, alert);
  const word = PHASE_WORDS[agent.phase] ?? agent.phase;
  const finished = agent.finished_at !== undefined;
  setText(tile, ".agent-time", finished ? `${roughly(nowSecs() - agent.finished_at)} ago` :
    agent.phase === "idle" ? word : roughly(agent.elapsed_secs));
  const run = state.bus.runs.get(agent.id);
  setText(tile, ".agent-phase", alert || (agent.phase !== "idle" && run?.status === "pending" ? "pending" : word));
  const idleLine = agent.phase === "idle" ? "Waiting for you or news from the queue." : "";
  setText(tile, ".agent-activity", agent.activity || idleLine);
  setText(tile, ".agent-choices", choices(reportedChoices(agent)));
  updateUsage(tile.querySelector(".usage"), [agent.repo, agent.phase !== "idle" && duration(agent.elapsed_secs),
    `${tokens(agent.tokens)} tokens`, cost(agent.cost_usd)]);
  updateThread(tile.querySelector(".agent-detail > .agent-thread"), agent.id);
  const settled = syncHelpers(tile.querySelector(":scope > .agent-helpers"), agent.id, state.bus.children);
  const more = tile.querySelector(":scope > .agent-finished");
  const label = `${counted(settled, "subagent")} finished`;
  if (more.textContent !== label) more.textContent = label;
  more.hidden = settled === 0;
}

function threadMessage(id, { from, to, text, ts }) {
  assert(id === from || id === to, "the thread includes only this agent's messages");
  const at = new Date(ts * 1000);
  assert(Number.isFinite(at.valueOf()), "the message timestamp is a valid date");
  const direction = from === id ? `Sent to ${to}` : `Received from ${from}`;
  return h("li", {},
    h("small.thread-meta", {}, direction, " · ", h("time", { datetime: at.toISOString() }, clock(ts))),
    h("p.thread-text", {}, text),
  );
}

const threadSources = new WeakMap();

function updateThread(section, id) {
  const list = section.lastElementChild;
  const messages = state.bus.threads.get(id);
  assert(list.tagName === "OL", "a message thread has an ordered list");
  if (threadSources.get(section) !== messages) {
    list.replaceChildren();
    threadSources.set(section, messages);
  }
  const count = messages?.length ?? 0;
  assert(list.children.length <= count, "the message list cannot outgrow its source");
  section.hidden = count === 0;
  setText(section, "h4", counted(count, "message"));
  for (let index = list.children.length; index < count; index += 1) {
    list.append(threadMessage(id, messages[index]));
  }
}

function createHelper(run) {
  return h("li.agent-helper", { dataset: { agent: run.id } },
    h("details.helper-chip", {},
      h("summary", {}, h("i.dot"), h("strong", {}, run.id), h("span.helper-status")),
      h("div.helper-detail", {}, h("small.helper-choices"), thread())),
    h("ul.agent-helpers"),
  );
}

function updateHelper(helper, run) {
  assert(helper.dataset.agent === run.id && run.parent !== null, "the helper represents a child run");
  helper.dataset.status = run.status;
  setText(helper, ".helper-choices", choices(run));
  setText(helper, ".helper-status", run.status === "ok" ? "finished" : run.status.replace("_", " "));
  updateThread(helper.querySelector(".helper-detail > .agent-thread"), run.id);
}

function keyedRows(list, entries, create, update) {
  const previous = new Map([...list.children].map((row) => [row.dataset.agent, row]));
  const rows = entries.map((entry) => {
    assert(typeof entry.id === "string" && entry.id, "every agent has an id");
    const row = previous.get(entry.id) ?? create(entry);
    update(row, entry);
    return row;
  });
  assert(new Set(entries.map((entry) => entry.id)).size === entries.length, "agent ids are unique");
  return rows;
}

function placeRows(list, rows) {
  const wanted = new Set(rows);
  assert(wanted.size === rows.length, "a row appears only once in its list");
  assert(rows.every((row) => !row.parentNode || row.parentNode === list), "a list owns its rows");
  for (const child of [...list.children]) {
    if (!wanted.has(child)) child.remove();
  }
  rows.forEach((row, index) => {
    const before = list.children[index] ?? null;
    if (before === row) return;
    if (row.isConnected && list.isConnected && list.moveBefore) list.moveBefore(row, before);
    else {
      const focus = row.contains(document.activeElement) && document.activeElement;
      list.insertBefore(row, before);
      if (focus) focus.focus({ preventScroll: true });
    }
  });
}

/** Mirrors the run tree below `root` and returns how many finished branches stay folded away. */
function syncHelpers(list, root, children) {
  const pending = [[list, root]];
  const seen = new Set([root]);
  const synced = [];
  while (pending.length > 0) {
    const [host, parent] = pending.pop();
    const runs = children.get(parent);
    if (!runs && !host.firstElementChild) continue;
    const rows = keyedRows(host, runs ? [...runs.values()] : [], createHelper, (helper, run) => {
      assert(!seen.has(run.id) && run.parent === parent, "the helper belongs to this branch");
      seen.add(run.id);
      updateHelper(helper, run);
      synced.push(helper);
      pending.push([helper.lastElementChild, run.id]);
    });
    placeRows(host, rows);
  }
  let settled = 0;
  // Children come after their parent, so from the end each branch is judged before its root.
  for (const helper of synced.reverse()) {
    const below = [...helper.lastElementChild.children];
    const folded = SETTLED_HELPERS.includes(helper.dataset.status) && below.every((child) => child.dataset.settled === "yes");
    helper.dataset.settled = folded ? "yes" : "no";
    if (folded) settled += 1;
  }
  return settled;
}

function renderWaiting(host, waiting) {
  const previous = new Map([...host.children].map((row) => [row.dataset.item, row]));
  const rows = waiting.slice(0, WAITING_PREVIEW_MAX).map((item) => {
    assert(Number.isSafeInteger(item.id) && item.id > 0, "a waiting item has an id");
    assert(item.state === "queued" || item.state === "blocked", "the item is waiting");
    const row = previous.get(String(item.id)) ?? h("a.pending", { href: `#/item/${item.id}`, dataset: { item: item.id } },
      h("span.mono", {}, `#${item.id}`), h("span", {}, h("span.pending-title"), h("small")));
    setText(row, ".pending-title", item.title);
    setText(row, "small", item.waiting || (item.state === "blocked" ? "Blocked" : "Next in line"));
    return row;
  });
  if (waiting.length > WAITING_PREVIEW) {
    const more = host.querySelector(".more") ?? h("a.pending.more", { href: "#/queue" });
    more.textContent = `See all ${waiting.length}`;
    rows.push(more);
  }
  if (!rows.length) rows.push(host.querySelector("p") ?? h("p.muted", {}, "Nothing waiting"));
  placeRows(host, rows);
}

function watchWork(render, onItems) {
  onItems();
  const stops = [subscribe("agents", render), subscribe("bus", render), subscribe("items", onItems)];
  return () => stops.forEach((stop) => stop());
}

export function mountAgentsPage(root) {
  const list = h("section.lanes", { "aria-label": "Agent activity" });
  const recentTitle = h("h2", {}, "Recently finished");
  const waiting = h("span");
  const queue = h("a.queue-link", { href: "#/queue" }, waiting, icon("next", 14));
  const title = pageTitle("Agents", null, subtitle());
  root.replaceChildren(h("div.page.agents", {}, title, list, queue));
  function render() {
    setText(title, "p", subtitle());
    const recent = justFinished();
    const rows = keyedRows(list, [...state.agents, ...recent], createTile, updateTile);
    if (recent.length) rows.splice(state.agents.length, 0, recentTitle);
    placeRows(list, rows);
  }
  return watchWork(render, () => {
    const count = waitingItems().length;
    waiting.textContent = `${counted(count, "item")} waiting in the queue`;
    queue.hidden = count === 0;
    render();
  });
}

function createLiveWorker(agent) {
  return h("a.live-worker", { href: `#/item/${agent.item_id}`, dataset: { agent: agent.id } },
    h("span.agent-mark"),
    h("h3", {}, h("span.agent-id", {}, `#${agent.item_id} `), h("span.agent-name")),
    h("span.agent-time"), h("p.agent-alert", { hidden: true }), h("span.live-helpers"));
}

/** The running subagents below an agent, each parent before its children. */
function activeDescendants(id) {
  const parents = [id];
  const seen = new Set(parents);
  const active = [];
  while (parents.length) {
    const parent = parents.pop();
    for (const run of state.bus.children.get(parent)?.values() ?? []) {
      assert(run.parent === parent, "the helper belongs to this parent");
      assert(!seen.has(run.id), "a helper tree cannot contain a cycle");
      seen.add(run.id);
      parents.push(run.id);
      if (run.status === "running") active.push(run.id);
    }
  }
  return active;
}

function updateLiveHelpers(host, names) {
  const shown = names.length > LIVE_HELPERS_MAX + 1 ? names.slice(0, LIVE_HELPERS_MAX) : names;
  const labels = shown.length < names.length ? [...shown, `${names.length - shown.length} more`] : shown;
  if (host.children.length === labels.length && labels.every((label, index) => host.children[index].textContent === label)) return;
  host.replaceChildren(...labels.map((label, index) => h(index < shown.length ? "span.live-helper" : "span", {}, label)));
}

function updateLiveWorker(row, agent) {
  assert(row.dataset.agent === agent.id && agent.kind === "worker", "a live row belongs to a worker");
  assert(Number.isSafeInteger(agent.item_id) && agent.item_id > 0, "a live worker links to its item");
  const alert = warning(agent);
  updateMark(row.querySelector(".agent-mark"), agent, alert);
  setText(row, ".agent-name", agent.title);
  setText(row, ".agent-time", roughly(agent.elapsed_secs));
  updateAlert(row, alert);
  updateLiveHelpers(row.querySelector(".live-helpers"), activeDescendants(agent.id));
}

let livePlace = 0;

export function mountLive(host) {
  const workerList = h("div.lanes");
  const empty = h("p.empty.muted", {}, "No workers running");
  const waiting = h("div.waiting-list");
  const count = h("span.count");
  const orchestratorWarning = h("a.orchestrator-warning", { href: "#/agents", hidden: true });
  const total = h("span");
  const overview = h("a", { href: "#/agents" }, total, icon("next", 13));
  const strip = h("div.strip", {}, overview);
  host.replaceChildren(h("a.between.work-heading", { href: "#/agents" }, "Live work", icon("next", 15)), strip,
    h("div.live-list", {}, h("div", {}, orchestratorWarning, workerList, empty),
      h("div.waiting", {}, h("a.between.waiting-heading", { href: "#/queue" }, "Waiting", count), waiting)));
  function render() {
    const workers = state.agents.filter((agent) => agent.kind === "worker");
    placeRows(workerList, keyedRows(workerList, workers, createLiveWorker, updateLiveWorker));
    empty.hidden = workers.length > 0;
    const quiet = state.agents.find((agent) => agent.kind === "orchestrator" && isQuiet(agent));
    const alert = quiet ? `${quiet.title} quiet for ${duration(quiet.quiet_secs)}` : "";
    orchestratorWarning.hidden = !alert;
    orchestratorWarning.textContent = alert;
    const helpers = workers.reduce((sum, agent) => sum + activeDescendants(agent.id).length, 0);
    total.textContent = [`${workers.length} running`, helpers && counted(helpers, "subagent"), alert].filter(Boolean).join(", ");
    const links = keyedRows(strip, workers,
      (agent) => h("a.ref", { href: `#/item/${agent.item_id}`, dataset: { agent: agent.id } }),
      (link, agent) => {
        const label = `#${agent.item_id}${isQuiet(agent) ? " quiet" : warning(agent) && " stopping"}`;
        if (link.textContent !== label) link.textContent = label;
      });
    placeRows(strip, [overview, ...links]);
  }
  const stop = watchWork(render, () => {
    const items = waitingItems();
    count.textContent = items.length;
    renderWaiting(waiting, items);
    render();
  });
  host.scrollTop = livePlace;
  return () => {
    livePlace = host.scrollTop;
    stop();
  };
}
