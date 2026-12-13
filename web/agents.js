// The live overview: who is working on what, and whether anything looks stuck. Each
// agent has a meander, a Greek key line, and a thread that runs along it while it works.

import { assert, clock, cost, duration, h, nowSecs, svg, tokens } from "./dom.js";
import { state, subscribe } from "./state.js";

/** An agent silent for this long is pointed out; a long tool run can be legitimate. */
export const QUIET_SECS = 300;
const JUST_FINISHED_SECS = 900;
const JUST_FINISHED_MAX = 3;
const MEANDER_UNITS = 64;
const MEANDER_PATH = `M1 9${"v-8h8v4h-4v4h8".repeat(MEANDER_UNITS)}`;

const PHASE_WORDS = {
  idle: "idle",
  starting: "starting",
  thinking: "thinking",
  tool: "running a tool",
  shipping: "shipping",
  done: "done",
  failed: "failed",
  cancelled: "cancelled",
};

export function meander() {
  return svg(
    "svg",
    { class: "meander", height: "10", "aria-hidden": "true", focusable: "false" },
    svg("path", { class: "meander-base", d: MEANDER_PATH }),
    svg("path", { class: "meander-thread", d: MEANDER_PATH }),
  );
}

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
    activity: item.error || item.pr_url || "",
    quiet_secs: 0,
  }));
}

function plural(count, one, many) {
  return count === 1 ? `1 ${one}` : `${count} ${many}`;
}

export function workingCount() {
  return state.agents.filter((agent) => agent.phase !== "idle").length + state.bus.activeHelpers.size;
}

/** The glance, as a sentence: who works, and what needs a look. */
export function headline() {
  const quiet = state.agents.filter(isQuiet);
  const items = [...state.items.values()];
  const blocked = items.filter((item) => item.state === "blocked").length;
  const waiting = items.filter((item) => item.state === "queued").length;
  const count = workingCount();
  const first = count === 0 ? "Nobody is working." : `${plural(count, "agent is", "agents are")} working.`;
  const worries = [];
  if (quiet.length > 0) {
    const who = quiet.map((agent) => (agent.item_id ? `#${agent.item_id}` : "The orchestrator"));
    worries.push(`${who.join(", ")} quiet for ${duration(quiet[0].quiet_secs)}.`);
  }
  if (blocked > 0) worries.push(`${plural(blocked, "item is", "items are")} blocked.`);
  const queue = waiting > 0 ? ` ${plural(waiting, "item waits", "items wait")}.` : "";
  const calmLine = count > 0 || waiting > 0 ? " Nothing looks stuck." : "";
  return { first: first + queue, second: worries.join(" ") || calmLine.trim(), alarm: worries.length > 0 };
}

function fact(label, value) {
  return h("div.fact", {}, h("dt", {}, label), h("dd", { dataset: { fact: label } }, value));
}

function thread() {
  return h("details.agent-thread", { hidden: true }, h("summary"), h("ol"));
}

function createTile(agent) {
  const name = agent.item_id
    ? h("a.agent-name", { href: `#/item/${agent.item_id}` })
    : h("span.agent-name", {});
  return h(
    "article.agent",
    { dataset: { agent: agent.id, kind: agent.kind } },
    meander(),
    h("header.agent-head", {}, name, h("span.agent-phase", {})),
    h("p.agent-choices", {}),
    h("p.agent-activity", {}),
    h(
      "dl.agent-facts",
      {},
      fact("repo", ""),
      fact("time", ""),
      fact("tokens", ""),
      fact("cost", ""),
    ),
    thread(),
    h("ul.agent-helpers"),
  );
}

function setText(root, selector, text) {
  const el = root.querySelector(selector);
  assert(el !== null, `an agent tile has ${selector}`);
  if (el.textContent !== text) el.textContent = text;
}

function choices({ engine, model, effort }) {
  return [engine, model, effort].filter(Boolean).join(" · ");
}

function updateTile(tile, agent) {
  assert(tile.dataset.agent === agent.id, `tile ${tile.dataset.agent} is not ${agent.id}'s`);
  assert(Number.isFinite(agent.elapsed_secs) && Number.isFinite(agent.quiet_secs), "an agent has its times");
  const quiet = isQuiet(agent);
  tile.dataset.phase = agent.phase;
  tile.dataset.quiet = quiet ? "yes" : "no";
  const label = agent.item_id ? `#${agent.item_id} ${agent.title}` : agent.title;
  setText(tile, ".agent-name", label);
  const run = state.bus.runs.get(agent.id);
  const phase = run?.status === "pending" ? "pending" : PHASE_WORDS[agent.phase] ?? agent.phase;
  setText(tile, ".agent-phase", quiet ? `quiet for ${duration(agent.quiet_secs)}` : phase);
  const idleLine = agent.kind === "orchestrator" ? "Waiting for you or for news from the queue." : "";
  setText(tile, ".agent-activity", agent.activity || (agent.phase === "idle" ? idleLine : ""));
  const usingConfig = agent.kind === "orchestrator" && agent.phase === "idle";
  setText(tile, ".agent-choices", choices(usingConfig ? agent : run ?? agent));
  setText(tile, '[data-fact="repo"]', agent.repo || "");
  setText(tile, '[data-fact="time"]', agent.phase === "idle" ? "" : duration(agent.elapsed_secs));
  setText(tile, '[data-fact="tokens"]', tokens(agent.tokens));
  setText(tile, '[data-fact="cost"]', cost(agent.cost_usd));
}

function threadMessage(id, { from, to, text, ts }) {
  assert(id === from || id === to, "the thread includes only this agent's messages");
  const at = new Date(ts * 1000);
  assert(Number.isFinite(at.valueOf()), "the message timestamp is a valid date");
  const direction = from === id ? `Sent to ${to}` : `Received from ${from}`;
  return h("li", {},
    h("div.thread-meta", {}, direction, h("time", { datetime: at.toISOString() }, clock(ts))),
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
  return h("li.agent-helper", { dataset: { agent: run.id } },
    h("div.helper-chip", {}, h("strong", {}, run.id), h("span.helper-choices"), h("span.helper-status")),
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

function syncCards(list, entries, create, update) {
  assert(entries.every((entry) => typeof entry.id === "string"), "every agent has an id");
  const tiles = new Map([...list.children].map((tile) => [tile.dataset.agent, tile]));
  const wanted = new Set(entries.map((entry) => entry.id));
  for (const [id, tile] of tiles) {
    if (!wanted.has(id)) tile.remove();
  }
  entries.forEach((entry, index) => {
    const tile = tiles.get(entry.id) ?? create(entry);
    update(tile, entry);
    if (list.children[index] !== tile) list.insertBefore(tile, list.children[index] ?? null);
  });
  assert(list.children.length === wanted.size, "one tile per agent: agent ids are unique");
}

function syncHelpers(list, root, children) {
  const pending = [[list, root]];
  const seen = new Set([root]);
  while (pending.length > 0) {
    const [host, parent] = pending.pop();
    const runs = children.get(parent);
    if (!runs && !host.firstElementChild) continue;
    syncCards(host, runs ? [...runs.values()] : [], createHelper, (helper, run) => {
      assert(!seen.has(run.id) && run.parent === parent, "the helper belongs to this branch");
      seen.add(run.id);
      updateHelper(helper, run);
      pending.push([helper.lastElementChild, run.id]);
    });
  }
}

function syncTiles(list) {
  syncCards(list, [...state.agents, ...justFinished()], createTile, (tile, agent) => {
    updateTile(tile, agent);
    updateThread(tile.querySelector(":scope > .agent-thread"), agent.id);
    syncHelpers(tile.lastElementChild, agent.id, state.bus.children);
  });
}

function renderWaiting(host) {
  const waiting = [...state.items.values()].filter((item) =>
    ["queued", "blocked"].includes(item.state),
  );
  host.replaceChildren();
  if (waiting.length === 0) return;
  host.append(h("h2.square-sub", {}, "Waiting"));
  const rows = waiting.slice(0, 6).map((item) =>
    h(
      "li",
      { dataset: { state: item.state } },
      h("a", { href: `#/item/${item.id}` }, `#${item.id} ${item.title}`),
      h("span.waiting-why", {}, item.waiting || "next in line"),
    ),
  );
  host.append(h("ul.waiting", {}, rows));
  if (waiting.length > rows.length) {
    host.append(h("a.more", { href: "#/queue" }, `and ${waiting.length - rows.length} more in the queue`));
  }
}

/** Mounts the overview into `host`; returns a function that unmounts it. */
export function mountAgents(host) {
  const first = h("p.glance-first", {});
  const second = h("p.glance-second", {});
  const list = h("div.agents", {});
  const waiting = h("div.waiting-block", {});
  host.replaceChildren(h("div.glance", {}, first, second), list, waiting);
  const render = () => {
    const glance = headline();
    first.textContent = glance.first;
    second.textContent = glance.second;
    second.dataset.alarm = glance.alarm ? "yes" : "no";
    syncTiles(list);
    renderWaiting(waiting);
  };
  render();
  const stops = [subscribe("agents", render), subscribe("items", render), subscribe("bus", render)];
  return () => stops.forEach((stop) => stop());
}

/** The phone's strip above the chat: one chip per agent, a tap opens the overview. */
export function mountStrip(host) {
  const render = () => {
    const chips = state.agents.map((agent) => {
      const label = agent.item_id ? `#${agent.item_id}` : "Orchestrator";
      const quiet = isQuiet(agent);
      const word = quiet ? "quiet" : (PHASE_WORDS[agent.phase] ?? agent.phase);
      return h(
        "a.chip",
        { href: "#/agents", dataset: { phase: agent.phase, quiet: quiet ? "yes" : "no", agent: agent.id } },
        meander(),
        h("span.chip-name", {}, label),
        h("span.chip-phase", {}, word),
      );
    });
    // Rebuild only when the picture changed: a rebuilt chip restarts its thread.
    const picture = chips.map((chip) => `${chip.dataset.agent}:${chip.textContent}`).join("|");
    if (host.dataset.picture === picture) return;
    host.dataset.picture = picture;
    host.replaceChildren(...chips);
  };
  render();
  return subscribe("agents", render);
}

export function mountAgentsPage(root) {
  const host = h("div.square-page", {});
  root.replaceChildren(h("div.page.page-narrow", {}, h("h1.page-title", {}, "Agents"), host));
  return mountAgents(host);
}
