"use strict";
const chat = {
  draft: "", busy: false, partial: "",
  messages: [
    ["you","Add passkey sign-in to web and make the API rate limits configurable. Can you clear the small backlog while you’re at it?","10:31"],
    ["agent","I’ve queued **eight items** across web and api. Three workers can run at once.\n\nI’ll start the session expiry banner #5 after passkey sign-in #3, and hold the release notes #8 until the icon migration #2 lands.","10:32"],
    ["event","#1 Audit log export · Committed","10:34"],
    ["error","#2 Migrate icons to an SVG sprite · Build failed","10:36"],
    ["you","What’s blocking the release?","10:37"],
    ["agent","**14 components** in the old admin pages still import the icon font. That broke the build on #2, so the release notes #8 are on hold.\n\nI can pick up the migration in the same worktree and cover those pages, too.","10:38"],
  ],
};
const commands = [
  ["calm", "[on|off]", "Only outcomes, blockers and decisions in chat"],
  ["status", "", "Summarize the queue"],
  ["agents", "", "See what agents are doing"],
  ["queue", "", "Open the queue"],
  ["cancel", "ID", "Stop an item"],
  ["retry", "ID", "Requeue an item"],
  ["directive", "TEXT", "Add a standing instruction"],
  ["directives", "", "Read standing instructions"],
  ["memory", "", "Open long-term memory"],
  ["forget", "ID", "Forget a memory"],
  ["theme", "[light|dark|auto]", "Change appearance"],
  ["help", "", "List all commands"],
];

function messageMarkup([role,text,time]) {
  check(["agent","you","event","error","system"].includes(role), "Unknown speaker");
  const plain = escapeText(text);
  if (role === "you") return `<article class="you"><p>${plain}</p><time>${time}</time></article>`;
  if (role === "system") return `<article class="system">${plain}</article>`;
  const rich = plain.replace(/#(\d+)/g, (match,id) => findItem(+id) ? itemLink(+id) : match)
    .replace(/\*\*(.+?)\*\*/g,"<strong>$1</strong>");
  if (role === "agent") {
    return `<article class="reply"><header><img width="20" height="20" src="mark.svg" alt="">Orchestrator <time>${time}</time></header><p>${rich}</p></article>`;
  }
  return `<article class="event ${role}">${icon(role === "error" ? "failed" : "succeeded",16)}
    <span>${rich}</span><time>${time}</time></article>`;
}

function updateLog(force = false) {
  const log = view.querySelector(".dialogue");
  if (!log) return;
  const follow = force || log.scrollHeight - log.scrollTop - log.clientHeight < 80;
  const jump = view.querySelector(".jump");
  if (!chat.messages.length) {
    log.innerHTML = '<p class="empty muted">Tell the orchestrator what you want built. Type / for commands.</p>';
    return;
  }
  log.querySelector(".empty")?.remove();
  log.querySelector(".draft")?.remove();
  check(jump && log.children.length <= chat.messages.length, "The conversation is append-only");
  for (const turn of chat.messages.slice(log.children.length)) log.insertAdjacentHTML("beforeend",messageMarkup(turn));
  if (chat.busy) {
    log.insertAdjacentHTML("beforeend",`<article class="reply draft">
      <header><img width="20" height="20" src="mark.svg" alt="">Orchestrator</header><div class="tool-call">${icon("terminal",16)} agora list</div>
      <p>${escapeText(chat.partial)}</p></article>`);
  }
  if (follow) log.scrollTop = log.scrollHeight;
  jump.hidden = follow;
}

function commandReply(name, arg) {
  if (["queue","agents","memory","directives"].includes(name)) {
    location.hash = "#/" + name;
    return;
  }
  if (name === "theme") {
    const choice = arg || (page.dataset.theme === "dark" ? "light" : "dark");
    if (!themes.includes(choice)) return "Choose light, dark or auto.";
    chooseTheme(choice);
    return "Appearance set to " + choice + ".";
  }
  if (name === "calm") {
    if (arg && !["on","off"].includes(arg)) return "Use /calm on or /calm off.";
    setCalm(arg ? arg === "on" : page.dataset.calm !== "on");
    return "Calm mode is " + page.dataset.calm + ".";
  }
  if (name === "help") return commands.map(([cmd,args,hint]) => `/${cmd} ${args}    ${hint}`).join("\n");
  if (name === "status") return statusReport();
  if (name === "directive") return addDirective(arg);
  if (!["retry","cancel","forget"].includes(name)) return "Unknown command. Type /help to list commands.";
  const id = Number(arg.replace(/^#/,""));
  if (!/^#?\d+$/.test(arg) || !Number.isSafeInteger(id) || id <= 0) return "Enter a positive ID, like 3.";
  if (name === "forget") return forget(id);
  const item = findItem(id);
  return item ? applyAction(item,name) : "Item not found.";
}

function statusReport() {
  const summary = groups.map(([name,match]) => `${items.filter(match).length} ${name.toLowerCase()}`).join(" · ");
  const blocked = items.filter(item => item.state === "blocked");
  const why = blocked.map(item => `#${item.id} ${item.title} is blocked because #${item.after} ${findItem(item.after).state}.`);
  return [summary, ...why].join("\n");
}

function streamReply(answer) {
  check(!chat.busy && answer.length > 0, "One reply at a time");
  chat.busy = true;
  refreshWork();
  const parts = answer.match(/\S+\s*/g);
  let index = 0;
  const tick = () => {
    const draft = view.querySelector(".draft p");
    if (!still() && index < parts.length) {
      const chunk = parts.slice(index,index+2).join("");
      index += 2;
      chat.partial += chunk;
      if (draft) {
        const log = view.querySelector(".dialogue");
        const follow = log.scrollHeight - log.scrollTop - log.clientHeight < 80;
        const phrase = document.createElement("span");
        phrase.textContent = chunk;
        draft.append(phrase);
        if (follow) log.scrollTop = log.scrollHeight;
      }
      setTimeout(tick,110);
      return;
    }
    check(chat.busy, "Turn ended twice");
    chat.busy = false;
    chat.partial = "";
    chat.messages.push(["agent",answer,"10:39"]);
    refreshWork();
    const submit = view.querySelector(".composer button[type=submit]");
    if (submit) submit.disabled = !chat.draft.trim();
  };
  setTimeout(tick, still() ? 0 : 680);
}

function sendMessage(text) {
  check(text.trim() && !chat.busy, "Expected a new turn");
  if (text.startsWith("/")) {
    const name = text.split(/\s/)[0].slice(1).toLowerCase();
    const reply = commandReply(name, text.slice(name.length+1).trim());
    if (reply) chat.messages.push(["system",reply,"10:39"]);
    updateLog(true);
    return;
  }
  chat.messages.push(["you",text,"10:39"]);
  updateLog(true);
  const accepts = /^(yes|go ahead|retry #?2)[.!]?$/i.test(text);
  const migration = findItem(2);
  if (accepts && migration && canRetry(migration)) {
    applyAction(migration,"retry");
    streamReply("I’ve requeued #2 in the same worktree. The release notes #8 will wait for that build to pass.");
    return;
  }
  const running = items.filter(active).map(item => `#${item.id} ${item.title}`).join(", ");
  const report = running && page.dataset.calm !== "on" ? `I checked the queue. In progress now — ${running}.\n\n` : "";
  streamReply(report + statusReport());
}

function completion(field, menu) {
  let matches = [];
  let selected = 0;
  function pick(index) {
    check(index >= 0 && index < matches.length, "No such suggestion");
    const [name,args] = matches[index];
    field.value = "/" + name + (args ? " " : "");
    field.focus();
    field.dispatchEvent(new Event("input"));
  }
  function paint() {
    check(!matches.length || matches[selected], "Selected command disappeared");
    menu.hidden = !matches.length;
    menu.innerHTML = matches.map(([name,args,hint],i) =>
      `<button type="button" id="suggest-${i}" role="option" aria-selected="${i === selected}" tabindex="-1">
        <span>/${name} <small>${args}</small></span><span>${hint}</span></button>`).join("");
    if (menu.hidden) return field.removeAttribute("aria-activedescendant");
    const option = menu.children[selected];
    field.setAttribute("aria-activedescendant",option.id);
    option.scrollIntoView({block:"nearest"});
    Array.from(menu.children).forEach((button,i) => {
      button.onmousedown = event => event.preventDefault();
      button.onclick = () => pick(i);
    });
  }
  function offer() {
    const text = field.value.toLowerCase();
    matches = commands.filter(([name]) => text.startsWith("/") && ("/"+name).startsWith(text) && "/"+name !== text);
    selected = 0;
    paint();
  }
  function close() {
    matches = [];
    paint();
  }
  field.onblur = close;
  field.onfocus = offer;
  field.onkeydown = event => {
    if (event.isComposing) return;
    if (!matches.length) {
      if (event.key !== "Enter" || event.shiftKey || matchMedia("(pointer: coarse)").matches) return;
      event.preventDefault();
      field.form.requestSubmit();
      return;
    }
    const key = event.key;
    if (!["ArrowDown","ArrowUp","Enter","Tab","Escape"].includes(key)) return;
    event.preventDefault();
    if (key === "Escape") return close();
    if (key === "Tab" || key === "Enter") return pick(selected);
    selected = (selected + (key === "ArrowDown" ? 1 : -1) + matches.length) % matches.length;
    paint();
  };
  return offer;
}

function wireComposer(form) {
  const field = form.elements.message;
  check(field instanceof HTMLTextAreaElement, "Composer needs a message field");
  const send = form.querySelector("[type=submit]");
  const offer = completion(field,form.querySelector(".commands"));
  const shortcut = form.querySelector(".shortcut");
  check(send && shortcut, "Missing composer controls");
  field.value = chat.draft;
  function grow() {
    chat.draft = field.value;
    field.style.height = "auto";
    field.style.height = Math.min(180,field.scrollHeight) + "px";
    shortcut.disabled = !!field.value && field.value !== "/";
    send.disabled = chat.busy || !chat.draft.trim();
    offer();
  }
  field.oninput = grow;
  form.onsubmit = event => {
    event.preventDefault();
    if (chat.busy || !field.value.trim()) return;
    const text = field.value.trim();
    field.value = "";
    grow();
    sendMessage(text);
    field.focus();
  };
  shortcut.onclick = () => {
    if (!field.value || field.value === "/") field.value = field.value ? "" : "/";
    field.focus();
    grow();
  };
  grow();
}

function renderChat() {
  view.innerHTML = `<div class="conversation">
    <section class="chat">
      <header class="chat-head"><h1>Chat</h1><span>Claude Code · Sonnet · High</span></header>
      <div class="dialogue" role="log" aria-label="Conversation"></div>
      <form class="composer">
        <button type="button" class="button jump" hidden>New messages ↓</button>
        <div class="commands" role="listbox" id="commands" aria-label="Commands" hidden></div>
        <textarea name="message" rows="1" placeholder="Message the orchestrator…" aria-label="Message the orchestrator"
          aria-autocomplete="list" aria-controls="commands"></textarea>
        <div class="between">
          <button type="button" class="shortcut"><kbd>/</kbd> Commands</button>
          <button type="submit" class="send" aria-label="Send message">${icon("up",19)}</button>
        </div>
      </form>
    </section>
    <aside class="live" aria-label="Agents at work">${liveWork()}</aside>
  </div>`;
  const log = view.querySelector(".dialogue");
  const jump = view.querySelector(".jump");
  jump.onclick = () => log.scrollTop = log.scrollHeight;
  log.onscroll = () => {
    if (log.scrollHeight - log.scrollTop - log.clientHeight < 80) jump.hidden = true;
  };
  wireComposer(view.querySelector(".composer"));
  updateLog(true);
}
