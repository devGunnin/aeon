"use strict";
const paths = {
  chat: "M20.5 11.5a8.5 8.5 0 0 1-8.7 8.4c-1.5 0-2.9-.3-4.1-.9L3 20.4l1.4-4.5A8.6 8.6 0 1 1 20.5 11.5Z",
  agents: "M5 10a3.5 3.5 0 1 0 7 0 3.5 3.5 0 0 0-7 0ZM2 20a6.5 5 0 0 1 13 0M15 6a3.5 3.5 0 0 1 0 7M17 15a6 5 0 0 1 5 5",
  queue: "M3 5h18v4H3zM3 13h18M3 17h13M3 21h8",
  memory: "m12 3 10 5-10 5L2 8zM2 12l10 5 10-5M2 16l10 5 10-5",
  directives: "M5 20V4m0 1c5-4 9 3 15-1v10c-6 4-10-3-15 1",
  profile: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm6-2a3 3 0 1 0 6 0 3 3 0 1 0-6 0ZM6 18.5a7 6 0 0 1 12 0",
  calm: "M2 10q2.5-4 5 0t5 0 5 0 5 0M2 15q2.5-4 5 0t5 0 5 0 5 0",
  dark: "M21 13A9 9 0 1 1 11 3 8 8 0 0 0 21 13Z",
  light: "M7.5 12a4.5 4.5 0 1 0 9 0 4.5 4.5 0 1 0-9 0M12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M4 20l1.5-1.5m13-13L20 4",
  auto: "M3 4h18v13H3zM8 21h8m-4-4v4",
  next: "m9 5 7 7-7 7", back: "m14 6-6 6 6 6", down: "m6 9 6 6 6-6",
  plus: "M12 5v14M5 12h14", up: "M12 20V4m-7 7 7-7 7 7",
  search: "M3 10a7 7 0 1 0 14 0 7 7 0 0 0-14 0Zm12 5 6 6",
  list: "M4 5h.5M4 12h.5M4 19h.5M9 5h11M9 12h11M9 19h11",
  board: "M3 5h4v14H3zM10 5h4v9h-4zM17 5h4v11h-4z",
  play: "M6 4v16l13-8Z", replay: "M4 4v5h5M4 9a8.5 8.5 0 1 1 0 6",
  blocked: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0ZM6 18 18 6",
  failed: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm6-3 6 6m0-6-6 6",
  cancelled: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm5 0h8",
  succeeded: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0Zm5 0 3 3 5-6",
  queued: "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0ZM12 7v5l3 2",
  running: "M12 3a9 9 0 1 1-9 9M3.6 9l.1-.3M5.4 5.9l.2-.2M8.4 3.8l.3-.1M12 8v8a4 4 0 0 0 0-8Z",
  shipping: "M12 16V3m-5 5 5-5 5 5M4 14v6h16v-6",
  link: "M6 18 18 6M7 6h11v11", slash: "M9 19 15 5",
  terminal: "m4 6 6 6-6 6m8 0h8", branch: "M6 3v12m12-6c0 6-6 3-10 7m-5 2a3 3 0 1 0 6 0 3 3 0 1 0-6 0ZM15 6a3 3 0 1 0 6 0 3 3 0 1 0-6 0Z",
};

function check(valid, reason) {
  if (!valid) throw Error(reason);
}

function icon(name, size = 18) {
  check(Object.hasOwn(paths, name), "Missing icon " + name);
  return `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none"
    stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[name]}"/></svg>`;
}

function escapeText(value) {
  check(typeof value === "string", "Expected display text");
  return value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

const view = document.querySelector("#view");
let noticeTimer;
function notify(text) {
  const notice = document.querySelector("#notice");
  notice.textContent = text;
  notice.hidden = false;
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => notice.hidden = true, 2800);
}

function iconButton(name, label, attrs = "") {
  return `<button class="icon-button" title="${label}" aria-label="${label}" ${attrs}>${icon(name)}</button>`;
}

function itemLink(id, label = "#" + id) {
  check(Number.isSafeInteger(id) && id > 0, "Invalid item link");
  return `<a class="ref" href="#/item/${id}">${label}</a>`;
}

function signal(phase) {
  check(["tool", "thinking", "shipping"].includes(phase), "Only working agents have a signal");
  const bars = phase === "thinking" ? [2,4,6,9,12,10,6,3,3,5,9,14,17,14,9,5,3,2] :
    [2,6,11,5,14,20,10,4,9,14,6,12,18,8,4,9,5,2];
  return `<span class="signal ${phase}" aria-hidden="true">${bars.map((h,i) =>
    `<i style="height:${h}px;animation-delay:${i * -90}ms"></i>`).join("")}</span>`;
}

function pageTitle(title, tools = "", subtitle = "") {
  return `<header class="page-title"><div><h1>${title}</h1>${subtitle && `<p>${subtitle}</p>`}</div>${tools}</header>`;
}
