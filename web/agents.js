import { assert, clock, cost, duration, h, icon, nowSecs, pageTitle, signal, tokens } from "./dom.js";
import { state, subscribe } from "./state.js";

/** An agent silent for this long is pointed out; a long tool run can be legitimate. */
export const QUIET_SECS = 300;
const JUST_FINISHED_SECS = 900;
const JUST_FINISHED_MAX = 3;
const WAITING_PREVIEW_MAX = 6;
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

function subtitle(waiting) {
  const blocked = waiting.filter((item) => item.state === "blocked").length;
  const parts = [`${workingCount()} working`, `${waiting.length - blocked} waiting`, `${blocked} blocked`];
  for (const agent of state.agents.filter(isQuiet)) {
    parts.push(`${agent.item_id ? "#" + agent.item_id : agent.title} quiet for ${duration(agent.quiet_secs)}`);
  }
  return parts.join(" · ");
}

function thread() {
  return h("details.thread.agent-thread", { hidden: true }, h("summary"), h("ol"));
}

function createTile(agent) {
  const name = agent.item_id
    ? h("a.ref", { href: `#/item/${agent.item_id}` }, h("span", {}, `#${agent.item_id}`), " ", h("b.agent-name"))
    : h("b.agent-name");
  return h("article.agent", { dataset: { agent: agent.id } },
    h("div.agent-main", {},
      h("h3", {}, name),
      h("span.phase", {}, h("span.agent-phase")),
      h("span.agent-model.agent-choices"), h("p.agent-activity"), h("div.usage")),
    thread(), h("ul.agent-helpers"));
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

function updateSignal(host, agent, alert) {
  const phase = !alert && ["starting", "thinking", "tool", "shipping"].includes(agent.phase) ? agent.phase : "";
  if (host.dataset.signal === phase) return;
  host.querySelector(".signal")?.remove();
  if (phase) host.prepend(signal(phase));
  host.dataset.signal = phase;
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
  tile.dataset.quiet = isQuiet(agent) ? "yes" : "no";
  setText(tile, ".agent-name", agent.title);
  const run = state.bus.runs.get(agent.id);
  const phase = agent.phase !== "idle" && run?.status === "pending" ? "pending" : PHASE_WORDS[agent.phase] ?? agent.phase;
  setText(tile, ".agent-phase", alert || phase);
  updateSignal(tile.querySelector(".phase"), agent, alert);
  const idleLine = agent.phase === "idle" ? "Waiting for you or news from the queue." : "";
  setText(tile, ".agent-activity", agent.activity || idleLine);
  setText(tile, ".agent-choices", choices(reportedChoices(agent)));
  updateUsage(tile.querySelector(".usage"), [agent.repo, agent.phase !== "idle" && duration(agent.elapsed_secs),
    `${tokens(agent.tokens)} tokens`, cost(agent.cost_usd)]);
  updateThread(tile.querySelector(":scope > .agent-thread"), agent.id);
  syncHelpers(tile.lastElementChild, agent.id, state.bus.children);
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

function updateThread(details, id) {
  const list = details.lastElementChild;
  const messages = state.bus.threads.get(id);
  assert(list.tagName === "OL", "a message thread has an ordered list");
  if (threadSources.get(details) !== messages) {
    list.replaceChildren();
    threadSources.set(details, messages);
  }
  const count = messages?.length ?? 0;
  assert(list.children.length <= count, "the message list cannot outgrow its source");
  details.hidden = count === 0;
  setText(details, "summary", `Messages (${count})`);
  for (let index = list.children.length; index < count; index += 1) {
    list.append(threadMessage(id, messages[index]));
  }
}

function createHelper(run) {
  return h("li.helper.agent-helper", { dataset: { agent: run.id } },
    h("div.helper-chip", {}, h("div.between", {}, h("strong", {}, run.id), h("span.helper-status")), h("small.helper-choices")),
    thread(),
    h("ul.agent-helpers"),
  );
}

function updateHelper(helper, run) {
  const chip = helper.firstElementChild;
  assert(helper.dataset.agent === run.id && run.parent !== null, "the helper represents a child run");
  chip.dataset.status = run.status;
  setText(chip, ".helper-choices", choices(run));
  setText(chip, ".helper-status", run.status.replace("_", " "));
  updateThread(helper.querySelector(":scope > .agent-thread"), run.id);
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

function syncHelpers(list, root, children) {
  const pending = [[list, root]];
  const seen = new Set([root]);
  while (pending.length > 0) {
    const [host, parent] = pending.pop();
    const runs = children.get(parent);
    if (!runs && !host.firstElementChild) continue;
    const rows = keyedRows(host, runs ? [...runs.values()] : [], createHelper, (helper, run) => {
      assert(!seen.has(run.id) && run.parent === parent, "the helper belongs to this branch");
      seen.add(run.id);
      updateHelper(helper, run);
      pending.push([helper.lastElementChild, run.id]);
    });
    placeRows(host, rows);
  }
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
  if (waiting.length > rows.length) {
    const more = host.querySelector(".more") ?? h("a.pending.more", { href: "#/queue" });
    more.textContent = `and ${waiting.length - rows.length} more in the queue`;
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
  const list = h("section", { "aria-label": "Agent activity" });
  const recentTitle = h("h2", {}, "Recently finished");
  const pending = h("div");
  let waiting = waitingItems();
  const title = pageTitle("Agents", null, subtitle(waiting));
  root.replaceChildren(h("div.page.agents", {}, title, h("div.agent-columns", {}, list,
    h("aside", {}, h("h2", {}, "Waiting"), pending))));
  function render() {
    setText(title, "p", subtitle(waiting));
    const recent = justFinished();
    const rows = keyedRows(list, [...state.agents, ...recent], createTile, updateTile);
    if (recent.length) rows.splice(state.agents.length, 0, recentTitle);
    placeRows(list, rows);
  }
  return watchWork(render, () => {
    waiting = waitingItems();
    renderWaiting(pending, waiting);
    render();
  });
}

function createLiveWorker(agent) {
  return h("a.live-worker", { href: `#/item/${agent.item_id}`, dataset: { agent: agent.id } },
    h("div.between", {}, h("span.mono")), h("h3"), h("p"), h("div.usage"));
}

function activeDescendants(id) {
  const parents = [id];
  const seen = new Set(parents);
  let count = 0;
  while (parents.length) {
    const parent = parents.pop();
    for (const run of state.bus.children.get(parent)?.values() ?? []) {
      assert(run.parent === parent, "the helper belongs to this parent");
      assert(!seen.has(run.id), "a helper tree cannot contain a cycle");
      seen.add(run.id);
      parents.push(run.id);
      if (run.status === "running") count++;
    }
  }
  return count;
}

function updateLiveWorker(row, agent) {
  assert(row.dataset.agent === agent.id && agent.kind === "worker", "a live row belongs to a worker");
  assert(Number.isSafeInteger(agent.item_id) && agent.item_id > 0, "a live worker links to its item");
  const alert = warning(agent);
  const helpers = activeDescendants(agent.id);
  setText(row, ".mono", [agent.repo, `#${agent.item_id}`].filter(Boolean).join(" / "));
  updateSignal(row.querySelector(".between"), agent, alert);
  setText(row, "h3", agent.title);
  setText(row, "p", [alert, agent.activity].filter(Boolean).join(" · "));
  row.dataset.warning = alert ? "yes" : "no";
  updateUsage(row.querySelector(".usage"), [reportedChoices(agent).model, duration(agent.elapsed_secs),
    agent.cost_usd != null && cost(agent.cost_usd), helpers && `${helpers} ${helpers === 1 ? "helper" : "helpers"}`]);
}

export function mountLive(host) {
  const workerList = h("div");
  const empty = h("p.empty.muted", {}, "No workers running");
  const waiting = h("div");
  const count = h("span.count");
  const orchestratorWarning = h("a.orchestrator-warning", { href: "#/agents", hidden: true });
  const total = h("span");
  const overview = h("a", { href: "#/agents" }, total, icon("next", 13));
  const strip = h("div.strip", {}, overview);
  host.replaceChildren(h("a.between.work-heading", { href: "#/agents" }, "Live work", icon("link", 17)), strip,
    h("div.live-list", {}, orchestratorWarning, workerList, empty, h("a.between.waiting-heading", { href: "#/queue" }, "Waiting", count), waiting));
  function render() {
    const workers = state.agents.filter((agent) => agent.kind === "worker");
    placeRows(workerList, keyedRows(workerList, workers, createLiveWorker, updateLiveWorker));
    empty.hidden = workers.length > 0;
    const quiet = state.agents.find((agent) => agent.kind === "orchestrator" && isQuiet(agent));
    const alert = quiet ? `${quiet.title} quiet for ${duration(quiet.quiet_secs)}` : "";
    orchestratorWarning.hidden = !alert;
    orchestratorWarning.textContent = alert;
    total.textContent = [`${workers.length} running`, alert].filter(Boolean).join(" · ");
    const links = keyedRows(strip, workers,
      (agent) => h("a.ref", { href: `#/item/${agent.item_id}`, dataset: { agent: agent.id } }),
      (link, agent) => {
        const label = [`#${agent.item_id}`, warning(agent)].filter(Boolean).join(" · ");
        if (link.textContent !== label) link.textContent = label;
      });
    placeRows(strip, [overview, ...links]);
  }
  return watchWork(render, () => {
    const items = waitingItems();
    count.textContent = items.length;
    renderWaiting(waiting, items);
    render();
  });
}
