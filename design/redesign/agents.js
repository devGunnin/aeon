"use strict";
const thread = [
  ["10:34", "Check the WebAuthn mocks on Node 22 before running the sign-in tests."],
  ["10:36", "Registration passes on Node 22. I’m checking the fallback when a user dismisses the prompt."],
];

function threadMarkup(helper = false) {
  const peer = helper ? "item-3" : "review";
  const rows = thread.map(([time, text], index) => {
    const sent = helper ? index === 1 : index === 0;
    return `<li><small>${sent ? "Sent to" : "Received from"} ${peer} · ${time}</small><p>${text}</p></li>`;
  });
  return `<details class="thread"><summary>Messages (${rows.length})</summary><ol>${rows.join("")}</ol></details>`;
}

function helperTree() {
  const status = hasHelper() ? "Running" : findItem(3).state === "cancelled" ? "Cancelled" : "Done";
  return `${threadMarkup()}
    <div class="helper">
      <div class="between"><strong>review</strong><span>${status}</span></div>
      <small>Codex · GPT-6.2 Sol · Medium</small>
      ${threadMarkup(true)}
      <div class="helper">
        <div class="between"><strong>fixtures</strong><span>Done</span></div>
        <small>Claude Code · Haiku · Low</small>
      </div>
    </div>`;
}

function agentRow(item) {
  const live = active(item);
  const name = item.id ? itemLink(item.id, `<span>#${item.id}</span> ${item.title}`) : item.title;
  const phase = {tool: "Running a tool", thinking: "Thinking", shipping: "Shipping"};
  const state = live ? phase[item.phase] : item.state[0].toUpperCase() + item.state.slice(1);
  check(state && item.title, "Agents need a phase and name");
  const silent = quiet(item);
  const label = silent ? "Quiet for 5m" : item.stopping ? "Stopping" : state;
  const metrics = [item.repo, item.time, item.tokens && item.tokens + " tokens", item.cost ?? "No figure"];
  const action = item.id ? story(item) : item.activity;
  return `<article class="agent">
    <div class="agent-main">
      <h3>${name}</h3>
      <span class="phase">${live && !silent && !item.stopping ? signal(item.phase) : ""}${label}</span>
      <span class="agent-model">${worker(item)} · ${item.model} · High</span>
      <p>${action}</p>
      <div class="usage">${metrics.filter(Boolean).map(value => `<span>${value}</span>`).join("")}</div>
    </div>
    ${item.id === 3 ? helperTree() : ""}
  </article>`;
}

function waitingList() {
  return items.filter(waiting).map(item =>
    `<a class="pending" href="#/item/${item.id}"><span class="mono">#${item.id}</span>
      <span>${item.title}<small>${story(item)}</small></span></a>`).join("") || '<p class="muted">Nothing waiting</p>';
}

function renderAgents() {
  const orchestrator = {title: "Orchestrator", model: "Sonnet", state: chat.busy ? "running" : "idle",
    phase: "thinking", tokens: "26.7k", cost: "$0.52", activity: chat.busy ? "Reading the queue" : "Waiting for you or news from the queue."};
  const recent = items.filter(item => !active(item) && !waiting(item)).slice(0,3);
  const blocked = items.filter(item => item.state === "blocked").length;
  const queued = items.filter(item => item.state === "queued").length;
  const warning = items.some(quiet) ? " · #3 quiet for 5m" : "";
  const subtitle = `${working()} working · ${queued} waiting · ${blocked} blocked${warning}`;
  view.innerHTML = `<div class="page agents">${pageTitle("Agents","",subtitle)}
    <div class="agent-columns"><section>${[orchestrator,...items.filter(active)].map(agentRow).join("")}
      ${recent.length ? "<h2>Recently finished</h2>" + recent.map(agentRow).join("") : ""}
    </section><aside><h2>Waiting</h2>${waitingList()}</aside></div></div>`;
}

function liveWork() {
  const workers = items.filter(active);
  const list = workers.map(item => `<a href="#/item/${item.id}" class="live-worker">
    <div class="between"><span class="mono">${item.repo} / #${item.id}</span>
      ${item.stopping || quiet(item) ? "" : signal(item.phase)}</div>
    <h3>${item.title}</h3><p>${story(item)}</p>
    <div class="usage"><span>${item.model}</span><span>${item.time}</span>${item.cost ? `<span>${item.cost}</span>` : ""}
      ${item.id === 3 && hasHelper() ? "<span>1 helper</span>" : ""}</div>
  </a>`).join("");
  return `<a href="#/agents" class="between work-heading">Live work ${icon("link",17)}</a>
    <div class="strip"><a href="#/agents">${workers.length} running ${icon("next",13)}</a>
      ${workers.map(item => itemLink(item.id)).join("")}</div>
    <div class="live-list">${list || '<p class="empty muted">No workers running</p>'}
      <a href="#/queue" class="between waiting-heading">Waiting <span class="count">${items.filter(waiting).length}</span></a>
      ${waitingList()}</div>`;
}
