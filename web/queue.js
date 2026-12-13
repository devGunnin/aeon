import { QUIET_SECS } from "./agents.js";
import { assert, clock, cost, duration, h, icon, iconButton, nowSecs, pageTitle, signal, still } from "./dom.js";
import { state, subscribe } from "./state.js";

const SETTLED_SHOWN = 25;
const GROUPS = [
  ["Running", ["running", "shipping"]],
  ["Waiting", ["queued", "blocked"]],
  ["Done", ["succeeded"]],
  ["Failed", ["failed", "cancelled"]],
];
let layout = "board";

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

function moveJobs(host, update) {
  if (still() || !host.childElementCount) return update();
  const before = new Map(Array.from(host.querySelectorAll(".job"), (row) => [row.dataset.job, row.getBoundingClientRect()]));
  update();
  for (const row of host.querySelectorAll(".job")) {
    const from = before.get(row.dataset.job);
    if (!from) continue;
    const to = row.getBoundingClientRect();
    const x = from.left - to.left;
    const y = from.top - to.top;
    if (x || y) row.animate([{ transform: `translate(${x}px,${y}px)`, background: "var(--soft)" }, { transform: "none" }],
      { duration: 420, easing: "cubic-bezier(.2,.75,.2,1)" });
  }
}

export function mountQueue(root) {
  const jobs = h(`div.jobs.${layout}`);
  const subtitle = h("span");
  const controls = h("div.segmented", { role: "group", "aria-label": "Layout" });
  for (const [name, label] of [["list", "List"], ["board", "Board"]]) {
    controls.append(iconButton(name, label, { "aria-pressed": String(name === layout), onclick: () => {
      if (name === layout) return;
      moveJobs(jobs, () => jobs.classList.replace(layout, name));
      layout = name;
      for (const button of controls.children) button.setAttribute("aria-pressed", String(button.title === label));
    } }));
  }
  root.replaceChildren(h("div.page.queue", {}, pageTitle("Queue", controls, subtitle), jobs));
  const render = () => {
    const items = [...state.items.values()];
    assert(items.every((item) => GROUPS.some(([, states]) => states.includes(item.state))), "each item has a queue lane");
    const running = items.filter(active).length;
    const agents = new Map(state.agents.map((agent) => [agent.item_id, agent]));
    subtitle.replaceChildren(...(items.length ? [`${running} of ${state.maxAgents} workers active · Highest priority first`] :
      ["No items yet. ", h("a.ref", { href: "#/chat" }, "Ask the orchestrator"), " to start something."]));
    const focused = document.activeElement?.closest(".job")?.dataset.job;
    const top = root.scrollTop;
    moveJobs(jobs, () => jobs.replaceChildren(...GROUPS.map(([name, states]) => group(name, states, items, agents))));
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
  const stops = [subscribe("items", render), subscribe("agents", refresh)];
  return () => stops.forEach((stop) => stop());
}
