"use strict";
const groups = [
  ["Running", active],
  ["Waiting", waiting],
  ["Done", item => item.state === "succeeded"],
  ["Failed", item => ["failed", "cancelled"].includes(item.state)],
];
let board = true;
let itemTab = "Log";

function queueRow(item) {
  check(item.id > 0 && item.title, "Queue row needs an identity");
  const live = active(item) && !item.stopping && !quiet(item);
  const cost = item.cost ?? "No figure";
  return `<a class="job ${item.state}" data-job="${item.id}" href="#/item/${item.id}">
    <span class="state-symbol" title="${item.state}">${icon(item.state, 19)}</span>
    <span class="job-id mono">#${item.id}</span>
    <span class="job-title"><strong>${item.title}</strong><span>${story(item)}</span></span>
    <span class="job-repo">${item.repo}</span>
    <span class="job-model">${item.model}<small>High</small></span>
    <span class="job-signal">${live ? signal(item.phase) : ""}</span>
    <span class="job-time mono">${waiting(item) ? item.created : item.time ?? "—"}
      <small>${waiting(item) ? "Queued" : item.time ? cost : ""}</small></span>
    <span class="arrow">${icon("next",14)}</span>
  </a>`;
}

function queueGroup([title, matches]) {
  const members = items.filter(matches);
  return `<section><h2>${title} <span class="count">${members.length}</span></h2>
    ${members.map(queueRow).join("") || '<p class="muted empty">No items</p>'}</section>`;
}

function renderQueue() {
  const demo = findItem(3);
  const play = demo?.state === "running" && !demo.stopping;
  const subtitle = items.length ? `${items.filter(active).length} of ${capacity} workers active · Highest priority first`
    : 'No items yet. <a class="ref" href="#/chat">Ask the orchestrator</a> to start something.';
  const tools = `<div class="inline">
    ${play ? `<button class="button quiet" id="play" title="Simulate delivery of #3">${icon("play",14)} Play update</button>` : ""}
    <div class="segmented" role="group" aria-label="Layout">
      ${iconButton("list","List",`aria-pressed="${!board}"`)}
      ${iconButton("board","Board",`aria-pressed="${board}"`)}
    </div></div>`;
  check(groups.flatMap(([, match]) => items.filter(match)).length === items.length, "Every item has a group");
  view.innerHTML = `<div class="page queue">${pageTitle("Queue",tools,subtitle)}
    <div class="jobs ${board ? "board" : "list"}">${groups.map(queueGroup).join("")}</div></div>`;
  view.querySelector("#play")?.addEventListener("click", playUpdate);
  for (const button of view.querySelectorAll(".segmented button")) {
    button.onclick = () => {
      const next = button.title === "Board";
      if (next === board) return;
      board = next;
      moveJobs();
      view.querySelector('[aria-pressed="true"]').focus({preventScroll: true});
    };
  }
}

function moveJobs() {
  const before = new Map();
  const top = view.scrollTop;
  for (const row of view.querySelectorAll("[data-job]")) before.set(row.dataset.job, row.getBoundingClientRect());
  renderQueue();
  view.scrollTop = top;
  view.firstElementChild.style.animation = "none";
  if (still()) return;
  for (const row of view.querySelectorAll("[data-job]")) {
    const from = before.get(row.dataset.job);
    const to = row.getBoundingClientRect();
    check(from && to.width > 0, "Queue layout lost an item");
    const x = from.left - to.left;
    const y = from.top - to.top;
    if (!x && !y) continue;
    row.animate([{transform: `translate(${x}px,${y}px)`, background: "var(--soft)"}, {transform: "none"}],
      {duration: 420, easing: "cubic-bezier(.2,.75,.2,1)"});
  }
}

function facts(item) {
  const rows = [
    ["Repository", item.repo], ["Agent", worker(item) + " · " + item.model + " · High"],
    ["Run", item.log && (item.attempt ?? 1)], ["Time", item.time], ["Tokens", item.tokens],
    ["Cost", item.time && (item.cost ?? "No figure")], ["Branch", item.log && branch(item)],
    ["Commit", item.commit], ["Pull request", item.pr && `<button class="ref" id="sample-pr">${item.pr} ↗</button>`],
    ["Waiting", waiting(item) && story(item)], ["Now", active(item) && story(item)],
  ];
  return `<dl>${rows.filter(([,value]) => value).map(([label,value]) =>
    `<div><dt>${label}</dt><dd>${value}</dd></div>`).join("")}</dl>`;
}

function logPane(item) {
  if (!item.log) return '<p class="empty muted">The log will appear when the agent starts.</p>';
  check(item.log.length > 0 && item.time, "A run has a log and elapsed time");
  return `<div class="run-log" role="log" aria-label="Agent log">${item.log.map((line,i) => {
    const tool = /^(Read|Edit|Bash):/.test(line);
    return `<div><time>10:${32 + i}</time>${tool ? icon("terminal",16) : "<i></i>"}
      <span class="${tool ? "mono" : ""}">${escapeText(line)}</span></div>`;
  }).join("")}</div>`;
}

function changeLines(lines) {
  check(Array.isArray(lines) && lines.length, "Diff needs rows");
  return lines.map(line => {
    const kind = line.startsWith("+") ? "add" : line.startsWith("-") ? "remove" : "context";
    return `<div class="${kind}">${escapeText(line)}</div>`;
  }).join("");
}

function diffPane(item) {
  if (!item.diff) return `<p class="muted empty">${item.log ? "No changes in this worktree." : "This item hasn’t started yet."}</p>`;
  check(item.file && item.log, "A changed file belongs to a run");
  return `<section class="diff"><header>${icon("branch",16)}${item.file}</header>
    <div class="changes">${changeLines(item.diff)}</div>
    <p class="muted mono">43cdba0782 → ${item.commit ?? "worktree"}</p></section>`;
}

function itemActions(item) {
  return `<div class="inline">
    ${item.stopping ? "Stopping…" : ""}
    ${canCancel(item) ? '<button class="button" data-action="cancel">Cancel item</button>' : ""}
    ${canRetry(item) ? '<button class="button primary" data-action="retry">Retry item</button>' : ""}
  </div>`;
}

function renderItem(id) {
  const item = findItem(id);
  const back = `<a class="back inline" href="#/queue">${icon("back",14)} Queue</a>`;
  if (!item) {
    view.innerHTML = `<div class="page">${back}<h1>Item not found</h1></div>`;
    return;
  }
  const open = view.querySelector(".brief")?.open ?? waiting(item);
  const state = `<span class="item-state inline ${item.state}">${icon(item.state)}${item.state}</span>`;
  const tabs = ["Log","Diff"].map(name =>
    `<button aria-pressed="${name === itemTab}" data-tab="${name}">${name}</button>`).join("");
  view.innerHTML = `<div class="page detail">
    ${back}
    ${pageTitle(`<span class="muted">#${id}</span> ${item.title}`,itemActions(item))}
    <div class="split">
      <section class="item-info">
        <div class="between">${state}${active(item) && !item.stopping && !quiet(item) ? signal(item.phase) : ""}</div>
        ${facts(item)}
        <details class="brief" ${open ? "open" : ""}><summary>Brief</summary><p>${item.brief}</p></details>
      </section>
      <section class="run">
        ${item.error ? `<h3>Why it failed</h3><p>${item.error}</p>` : ""}
        ${item.result ? `<h3>Agent report</h3><p>${item.result}</p>` : ""}
        <div class="tabs" role="group" aria-label="Run activity">${tabs}</div>
        ${itemTab === "Log" ? logPane(item) : diffPane(item)}
      </section>
    </div></div>`;
  view.querySelector("#sample-pr")?.addEventListener("click", () => notify("Sample pull request · " + branch(item)));
  for (const button of view.querySelectorAll("[data-action]")) {
    button.onclick = () => notify(applyAction(item,button.dataset.action));
  }
  for (const button of view.querySelectorAll("[data-tab]")) {
    button.onclick = () => {
      itemTab = button.dataset.tab;
      renderItem(id);
      view.querySelector(".detail").style.animation = "none";
      view.querySelector('.tabs [aria-pressed="true"]').focus({preventScroll: true});
    };
  }
}
