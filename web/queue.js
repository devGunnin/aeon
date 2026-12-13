// The queue board: what waits and why, what runs, what shipped, what failed.

import { assert, clock, cost, duration, h, nowSecs } from "./dom.js";
import { state, subscribe } from "./state.js";

const SETTLED_SHOWN = 25;
const COLUMNS = [
  { title: "Waiting", states: ["queued", "blocked"], empty: "Nothing waits." },
  { title: "Running", states: ["running", "shipping"], empty: "No agent is working." },
  { title: "Done", states: ["succeeded"], empty: "Nothing has shipped yet." },
  { title: "Failed", states: ["failed", "cancelled"], empty: "Nothing failed." },
];

/** The one line that says most about the item in its current state. */
function story(item) {
  if (item.state === "queued") return item.waiting || "next in line";
  if (item.state === "blocked") return item.waiting || "blocked";
  if (item.state === "running" || item.state === "shipping") {
    // Item events do not follow an agent's every step; the agents feed does.
    const agent = state.agents.find((each) => each.item_id === item.id);
    return agent?.activity || item.activity || item.state;
  }
  if (item.state === "succeeded") return outcome(item);
  return item.error || item.state;
}

function outcome(item) {
  if (item.merged_at) return "merged";
  if (item.pr_url) return "pull request open";
  if (item.commit_sha) return item.branch ? `committed on ${item.branch}` : `commit ${item.commit_sha.slice(0, 10)}`;
  return "no changes";
}

function runtime(item) {
  if (item.started_at == null || item.state === "queued" || item.state === "blocked") return null;
  const active = item.state === "running" || item.state === "shipping";
  const end = active ? nowSecs() : item.finished_at;
  return end == null ? null : duration(end - item.started_at);
}

function card(item) {
  const meta = [item.repo, [item.model, item.effort].filter(Boolean).join(" ")];
  const elapsed = runtime(item);
  if (elapsed !== null) meta.push(elapsed, cost(item.cost_usd));
  else meta.push(`queued ${clock(item.created_at)}`);
  return h(
    "a.card",
    { href: `#/item/${item.id}`, dataset: { state: item.state } },
    h("span.card-title", {}, h("span.card-id", {}, `#${item.id}`), ` ${item.title}`),
    h("span.card-story", {}, story(item)),
    h("span.card-meta", {}, meta.map((text) => h("span", {}, text))),
  );
}

function column(spec, items) {
  const mine = items.filter((item) => spec.states.includes(item.state));
  const settled = spec.title === "Done" || spec.title === "Failed";
  if (settled) mine.sort((a, b) => (b.finished_at ?? 0) - (a.finished_at ?? 0));
  const shown = settled ? mine.slice(0, SETTLED_SHOWN) : mine;
  const body = shown.length > 0 ? shown.map(card) : [h("p.column-empty", {}, spec.empty)];
  if (mine.length > shown.length) {
    body.push(h("p.column-empty", {}, `and ${mine.length - shown.length} older`));
  }
  return h(
    "section.column",
    { dataset: { column: spec.title.toLowerCase() } },
    h("h2.column-title", {}, spec.title, h("span.column-count", {}, String(mine.length))),
    ...body,
  );
}

export function mountQueue(root) {
  const board = h("div.board", {});
  const lede = h("p.page-lede", {});
  root.replaceChildren(h("div.page", {}, h("h1.page-title", {}, "Queue"), lede, board));
  const render = () => {
    const items = [...state.items.values()];
    assert(items.every((item) => typeof item.state === "string"), "every item has a state");
    lede.textContent =
      items.length === 0
        ? "The queue is empty. Ask the orchestrator for something in the chat and it shows up here."
        : `Up to ${state.maxAgents} agents work at once; the rest wait their turn, highest priority first.`;
    board.replaceChildren(...COLUMNS.map((spec) => column(spec, items)));
  };
  let activities = "";
  const renderIfActivityChanged = () => {
    const now = state.agents.map((agent) => `${agent.id}:${agent.activity}`).join("|");
    if (now === activities) return;
    activities = now;
    render();
  };
  render();
  const stops = [subscribe("items", render), subscribe("agents", renderIfActivityChanged)];
  return () => stops.forEach((stop) => stop());
}
