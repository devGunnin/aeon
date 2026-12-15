import { QUIET_SECS } from "./agents.js";
import { assert, clock, cost, duration, h, icon, nowSecs, pageTitle, signal, still } from "./dom.js";
import { state, subscribe } from "./state.js";

const SETTLED_SHOWN = 25;
const GROUPS = [
  ["Running", ["running", "shipping"]],
  ["Waiting", ["queued", "blocked"]],
  ["Done", ["succeeded"]],
  ["Failed", ["failed", "cancelled"]],
];
const LAYOUTS = [["list", "List"], ["board", "Board"], ["tree", "Tree"]];
const BOARD_MIN_PX = 860;
// The narrowest readable column of a tree read left to right, and the gap between columns.
const COLUMN_MIN_PX = 188;
const COLUMN_GAP_PX = 36;
/** The layout the operator picked; until then the width decides. */
let chosen = null;

export const active = (item) => item.state === "running" || item.state === "shipping";
const quiet = (item, agent) => item.state === "running" && agent?.quiet_secs >= QUIET_SECS;

export function story(item, agent) {
  if (item.state === "queued") return item.waiting || "Next in line";
  if (item.state === "blocked") return item.waiting || "Blocked";
  if (active(item)) {
    if (item.cancel_requested) return "Stopping…";
    const activity = agent?.activity || item.activity || item.state;
    return quiet(item, agent) ? `Quiet for ${duration(agent.quiet_secs)} · ${activity}` : activity;
  }
  if (item.state !== "succeeded") return item.error || item.state;
  if (item.merged_at) return "Merged";
  if (item.pr_url) return "Pull request open";
  if (item.commit_sha) return item.branch ? `Committed on ${item.branch}` : `Commit ${item.commit_sha.slice(0, 10)}`;
  return "No changes";
}

export function updateSignal(host, item, agent) {
  const phase = item.state === "shipping" ? "shipping" : agent?.phase;
  const visible = active(item) && !item.cancel_requested && !quiet(item, agent);
  const next = visible && ["starting", "tool", "thinking", "shipping"].includes(phase) ? phase : "";
  if (host.dataset.phase === next) return;
  host.dataset.phase = next;
  host.replaceChildren(...(next ? [signal(next)] : []));
}

function setText(host, value) {
  if (host.textContent !== value) host.textContent = value;
}

export function elapsedTime(item, agent) {
  if (item.state === "queued" || item.state === "blocked") return null;
  if (active(item) && agent?.elapsed_secs != null) return agent.elapsed_secs;
  const end = active(item) ? nowSecs() : item.finished_at;
  return item.started_at == null || end == null ? null : end - item.started_at;
}

function updateRow(row, item, agent) {
  const waiting = item.state === "queued" || item.state === "blocked";
  const time = row.querySelector(".job-time");
  if (waiting) {
    setText(time.firstElementChild, clock(item.created_at));
    setText(time.lastElementChild, "Queued");
  } else {
    const elapsed = elapsedTime(item, agent);
    setText(time.firstElementChild, elapsed == null ? "—" : duration(elapsed));
    setText(time.lastElementChild, elapsed == null ? "" : cost((agent ?? item).cost_usd));
  }
  setText(row.querySelector(".job-story"), story(item, agent));
  updateSignal(row.querySelector(".job-signal"), item, agent);
}

function job(item, agent) {
  assert(Number.isSafeInteger(item.id) && item.id > 0, "each job links to an item");
  assert(typeof item.title === "string", "each job has a title");
  const row = h(`a.job.${item.state}`, { href: `#/item/${item.id}`, dataset: { job: item.id } },
    h("span.state-symbol", { title: item.state, "aria-label": item.state, role: "img" }, icon(item.state, 19)),
    h("span.job-id.mono", {}, `#${item.id}`),
    h("span.job-title", {}, h("strong", {}, item.title), h("span.job-story")),
    h("span.job-repo", {}, item.repo),
    h("span.job-model", {}, item.model, h("small", {}, item.effort)),
    h("span.job-signal"), h("span.job-time.mono", {}, h("span"), h("small")),
    h("span.arrow", {}, icon("next", 14)));
  updateRow(row, item, agent);
  return row;
}

function group(title, states, items, agents) {
  const members = items.filter((item) => states.includes(item.state));
  const settled = title === "Done" || title === "Failed";
  if (settled) members.sort((a, b) => (b.finished_at ?? 0) - (a.finished_at ?? 0));
  else members.sort((a, b) => (b.priority ?? 0) - (a.priority ?? 0) || a.id - b.id);
  const shown = settled ? members.slice(0, SETTLED_SHOWN) : members;
  return h("section", {}, h("h2", {}, title, h("span.count", {}, String(members.length))),
    ...shown.map((item) => job(item, active(item) ? agents.get(item.id) : null)),
    !shown.length && h("p.empty.muted", {}, "No items"),
    members.length > shown.length && h("p.empty.muted", {}, `and ${members.length - shown.length} older`));
}

const waits = (item) => item.state === "queued" || item.state === "blocked";
const inQueueOrder = (a, b) => active(b) - active(a) || (b.priority ?? 0) - (a.priority ?? 0) || a.id - b.id;

function isAbove(node, below) {
  while (below && below !== node) below = below.parent;
  return below === node;
}

/**
 * Open items as trees: each hangs below the deepest item it still waits for, and it and any
 * others it waits for name each other. A failed dependency stays, as the reason for the rest.
 */
export function dependencyForest(items) {
  const byId = new Map(items.map((item) => [item.id, item]));
  const pending = (item) => (item.depends_on ?? []).map((id) => byId.get(id)).filter((each) => each && each.state !== "succeeded");
  const open = items.filter((item) => active(item) || waits(item));
  const nodes = new Map();
  // An item can only depend on older ones, so in id order every parent is placed first.
  for (const item of [...new Set([...open, ...open.flatMap(pending)])].sort((a, b) => a.id - b.id)) {
    const parents = active(item) || waits(item) ? pending(item).map((each) => nodes.get(each.id)) : [];
    assert(parents.every(Boolean), `#${item.id} comes after everything it waits for`);
    parents.sort((a, b) => b.level - a.level || (b.item.id === item.stack_on) - (a.item.id === item.stack_on) || inQueueOrder(a.item, b.item));
    const [parent = null, ...rest] = parents;
    const others = rest.filter((each) => !isAbove(each, parent));
    const node = { item, level: parent ? parent.level + 1 : 1, depth: 1, parent, others, children: [], alsoUnblocks: [] };
    nodes.set(item.id, node);
    for (const other of others) other.alsoUnblocks.push(node);
    parent?.children.push(node);
    for (let above = parent, depth = 2; above && above.depth < depth; above = above.parent, depth += 1) above.depth = depth;
  }
  const all = [...nodes.values()].sort((a, b) => inQueueOrder(a.item, b.item));
  for (const node of all) node.children.sort((a, b) => inQueueOrder(a.item, b.item));
  const roots = all.filter((node) => !node.parent);
  const tied = (node) => node.children.length > 0 || node.alsoUnblocks.length > 0;
  return { trees: roots.filter(tied), alone: roots.filter((node) => !tied(node)) };
}

/** Where an item's work goes when that is not its own branch off the base. */
export function target(item) {
  if (item.onto_pr) return `onto PR #${item.onto_pr.number}`;
  if (item.onto_commit) return `onto ${item.onto_commit.slice(0, 10)}`;
  return item.onto ? `onto ${item.onto}` : "";
}

const names = (nodes) => nodes.map((node) => `#${node.item.id}`).join(", ");

function treeNode({ item, parent, others, children, alsoUnblocks }) {
  const stopped = !active(item) && !waits(item);
  const notes = [
    item.stack_on && `on #${item.stack_on}’s branch`,
    others.length > 0 && `also after ${names(others)}`,
    alsoUnblocks.length > 0 && `${children.length ? "also unblocks" : "unblocks"} ${names(alsoUnblocks)}`,
    target(item),
    stopped ? item.error || item.state : !active(item) && !parent && story(item),
  ].filter(Boolean);
  return h(`a.node.${item.state}`, { href: `#/item/${item.id}`, dataset: { job: item.id, after: others.map((each) => each.item.id).join(" ") } },
    h("span.state-symbol", { title: item.state, "aria-label": item.state, role: "img" }, icon(item.state, 16)),
    h("strong", {}, h("span.node-id", {}, `#${item.id} `), item.title),
    h("small", {}, item.repo, ...notes.map((note) => h("span", {}, note))));
}

function branch(node) {
  return h("li", {}, treeNode(node), node.children.length > 0 && h("ul", {}, ...node.children.map(branch)));
}

function forest(items) {
  const { trees, alone } = dependencyForest(items);
  if (trees.length + alone.length === 0) return [h("p.empty.muted", {}, "Nothing is running or waiting.")];
  return [
    trees.length > 0 && h("div.trees", { dataset: { depth: Math.max(...trees.map((node) => node.depth)) } }, ...trees.map((node) => {
      const tree = h("ul.chain", {}, branch(node));
      tree.style.setProperty("--depth", node.depth);
      return tree;
    })),
    alone.length > 0 && h("section.alone", {}, h("h2", {}, trees.length ? "Not tied to other open items" : "No item waits for another"),
      h("ul.lanes", {}, ...alone.map(branch))),
  ].filter(Boolean);
}

/** The ids a node depends on, directly or not, and the ones that depend on it. */
function lineage(host, id) {
  const related = new Set([id]);
  const nodes = [...host.querySelectorAll(".node")];
  const parents = new Map(nodes.map((node) => {
    const above = node.parentElement.parentElement.closest("li")?.firstElementChild.dataset.job;
    return [node.dataset.job, [above, ...node.dataset.after.split(" ")].filter(Boolean)];
  }));
  const ids = [...parents.keys()].sort((a, b) => a - b);
  const below = new Set([id]);
  for (const each of ids) if (parents.get(each).some((parent) => below.has(parent))) below.add(each);
  for (const each of ids.reverse()) if (related.has(each)) parents.get(each).forEach((parent) => related.add(parent));
  return nodes.filter((node) => related.has(node.dataset.job) || below.has(node.dataset.job));
}

/** Pointing at a node leaves only what it waits for and what waits for it at full strength.
 *  Returns what redraws the nodes: the new ones are marked before they are ever painted. */
function traceLineage(host) {
  let traced = null;
  const mark = (id) => {
    traced = id && host.querySelector(`.trees .node[data-job="${id}"]`) ? id : null;
    for (const each of host.querySelectorAll(".node.related")) each.classList.remove("related");
    host.classList.toggle("tracing", traced !== null);
    if (traced) for (const each of lineage(host, traced)) each.classList.add("related");
  };
  const trace = (id) => id !== traced && mark(id);
  const at = (event) => trace(event.target.closest(".trees .node")?.dataset.job ?? null);
  host.addEventListener("pointerover", (event) => event.pointerType === "mouse" && at(event));
  host.addEventListener("pointerleave", () => trace(null));
  host.addEventListener("focusin", at);
  host.addEventListener("focusout", () => trace(null));
  return (redraw) => {
    const id = traced;
    redraw();
    mark(id);
  };
}

function moveJobs(host, update) {
  if (still() || !host.childElementCount) return update();
  const onScreen = (box) => box.bottom > 0 && box.top < window.innerHeight;
  const before = new Map(Array.from(host.querySelectorAll("[data-job]"), (row) => [row.dataset.job, row.getBoundingClientRect()]));
  update();
  const moves = [];
  for (const row of host.querySelectorAll("[data-job]")) {
    const from = before.get(row.dataset.job);
    if (!from) continue;
    const to = row.getBoundingClientRect();
    const x = from.left - to.left;
    const y = from.top - to.top;
    if ((x || y) && (onScreen(from) || onScreen(to))) moves.push([row, x, y]);
  }
  for (const [row, x, y] of moves) {
    row.animate([{ transform: `translate(${x}px,${y}px)` }, { transform: "none" }],
      { duration: 320, easing: "cubic-bezier(.2,.75,.2,1)" });
  }
}

function lanes(items, agents) {
  const [running, waiting, done, failed] = GROUPS.map(([name, states]) => group(name, states, items, agents));
  return [h("div.open-work", {}, running, waiting), h("div.settled-work", {}, done, failed)];
}

/** The layout buttons; `show` draws the one in force, which a narrow page can change. */
function layoutControls(pick) {
  const controls = h("div.segmented", { role: "group", "aria-label": "Layout" });
  for (const [name, label] of LAYOUTS) {
    controls.append(h("button", { type: "button", title: label, "aria-label": label, onclick: () => pick(name) },
      icon(name, 16), h("span", {}, label)));
  }
  return {
    element: controls,
    show(layout, narrow) {
      LAYOUTS.forEach(([name], index) => controls.children[index].setAttribute("aria-pressed", String(name === layout)));
      controls.children[1].hidden = narrow;
    },
  };
}

export function mountQueue(root) {
  let layout = null;
  const jobs = h("div.jobs");
  const subtitle = h("span");
  const controls = layoutControls((name) => {
    chosen = name;
    arrange();
  });
  const page = h("div.page.queue", {}, pageTitle("Queue", controls.element, subtitle), jobs);
  root.replaceChildren(page);
  const keepLineage = traceLineage(jobs);

  const draw = () => {
    const items = [...state.items.values()];
    assert(items.every((item) => GROUPS.some(([, states]) => states.includes(item.state))), "each item has a queue lane");
    const agents = new Map(state.agents.map((agent) => [agent.item_id, agent]));
    keepLineage(() => jobs.replaceChildren(...(layout === "tree" ? forest(items) : lanes(items, agents))));
  };
  /** Picks the layout and the trees' direction that fit the page. */
  function arrange() {
    const narrow = root.clientWidth < BOARD_MIN_PX;
    const next = chosen === "board" && narrow ? "list" : chosen ?? (narrow ? "list" : "board");
    controls.show(next, narrow);
    if (next !== layout) {
      const redraw = layout === null || next === "tree" || layout === "tree";
      const change = () => {
        jobs.className = `jobs ${next}`;
        layout = next;
        if (redraw) draw();
      };
      const switching = layout !== null && !still();
      if (!redraw) moveJobs(jobs, change);
      else {
        change();
        if (switching) jobs.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: "ease-out" });
      }
    }
    const trees = jobs.querySelector(".trees");
    if (!trees) return;
    const depth = Number(trees.dataset.depth);
    const fitting = Math.floor((jobs.clientWidth + COLUMN_GAP_PX) / (COLUMN_MIN_PX + COLUMN_GAP_PX));
    // One direction for the whole page, so trees side by side read as one drawing.
    const across = !narrow && depth <= fitting;
    trees.classList.toggle("across", across);
    trees.style.setProperty("--columns", across ? depth : trees.childElementCount);
  }
  const render = () => {
    const items = [...state.items.values()];
    const running = items.filter(active).length;
    subtitle.replaceChildren(...(items.length ? [`${running} of ${state.maxAgents} workers active · Highest priority first`] :
      ["No items yet. ", h("a.ref", { href: "#/chat" }, "Ask the orchestrator"), " to start something."]));
    const focused = document.activeElement?.closest("[data-job]")?.dataset.job;
    const top = root.scrollTop;
    moveJobs(jobs, () => {
      if (layout !== null) draw();
      arrange();
    });
    root.scrollTop = top;
    if (focused) jobs.querySelector(`[data-job="${focused}"]`)?.focus({ preventScroll: true });
  };
  const refresh = () => {
    const workers = new Map(state.agents.map((agent) => [agent.item_id, agent]));
    for (const row of jobs.querySelectorAll(".job.running, .job.shipping")) {
      const id = Number(row.dataset.job);
      const item = state.items.get(id);
      assert(item && active(item), "each live queue row represents an active item");
      updateRow(row, item, workers.get(id));
    }
  };
  render();
  const resized = new ResizeObserver(arrange);
  resized.observe(root);
  const stops = [subscribe("items", render), subscribe("agents", refresh), () => resized.disconnect()];
  return () => stops.forEach((stop) => stop());
}
