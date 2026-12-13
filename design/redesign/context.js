"use strict";
let memories = [
  {id:3, time:"10:36", text:"The legacy admin pages still import the icon font. Include them in the SVG sprite migration."},
  {id:2, time:"Dec 2, 14:08", text:"API rate limits are per API key. Several customers share an IP address."},
  {id:1, time:"Nov 28, 09:42", text:"The web test suite needs Node 22. The WebAuthn mocks fail on older versions."},
];
let directives = [
  {id:2, time:"Dec 9, 11:24", text:"Open pull requests as drafts until the tests pass."},
  {id:1, time:"Dec 4, 16:10", text:"Never merge on a Friday. Ask me first when a change touches billing."},
];
let nextDirective = 3;
const profiles = {
  Global: {saved: "# Working together\n\nKeep updates short. Tell me what shipped, what is blocked and where you need a decision.\n\n# Delivery\n\nLink the pull request and list the tests you ran."},
  web: {saved: "# Web\n\nKeep the password form as a fallback for passkeys."},
  api: {saved: "# API\n\nRun cargo test before pushing. Keep existing configuration defaults."},
};
const suggestion = {base: profiles.web.saved, addition: "Run the WebAuthn suite on Node 22.", pending: true};
let scope = "Global";
let approval = "ask";

function addDirective(text) {
  const value = text.trim();
  if (!value) return "Write an instruction after /directive.";
  const id = nextDirective++;
  check(!directives.some(entry => entry.id === id), "Duplicate directive ID");
  directives.unshift({id,text:value,time:"10:39"});
  return "Added directive #" + id + ".";
}

function forget(id) {
  const index = memories.findIndex(note => note.id === id);
  if (index < 0) return "Memory not found.";
  memories.splice(index,1);
  return "Forgot memory #" + id + ".";
}

function showNotes(entries, label, empty, remove) {
  const list = view.querySelector(".notes");
  check(list && Array.isArray(entries), "Missing note list");
  list.innerHTML = entries.map(note => `<li>
    <div><p>${escapeText(note.text)}</p><small>#${note.id} · Saved ${note.time}</small></div>
    <button class="quiet button">${label}</button></li>`).join("") || `<li class="muted">${empty}</li>`;
  view.querySelectorAll(".notes button").forEach((button,i) => button.onclick = () => remove(entries[i].id));
}

function renderMemory() {
  view.innerHTML = `<div class="page context">
    ${pageTitle("Memory","","The orchestrator reads these notes at the start of every turn.")}
    <label class="search field">${icon("search")}<input type="search" placeholder="Search memory" aria-label="Search memory"></label>
    <ul class="notes"></ul></div>`;
  const search = view.querySelector("input");
  function filter() {
    const query = search.value.trim().toLowerCase();
    const words = query.split(/\s+/);
    const entries = memories.filter(note => words.every(word => note.text.toLowerCase().includes(word)) ||
      String(note.id) === query.replace(/^#/,""));
    showNotes(entries,"Forget",query ? "No matching memories." : "Nothing remembered yet.",id => {
      notify(forget(id));
      filter();
    });
  }
  search.oninput = filter;
  filter();
}

function renderDirectives() {
  view.innerHTML = `<div class="page context">
    ${pageTitle("Directives","","Standing instructions the orchestrator reads word for word before each turn.")}
    <form class="directive"><textarea rows="2" aria-label="New directive" placeholder="Write an instruction…"></textarea>
      <button class="button primary" disabled>Add directive</button></form><ul class="notes"></ul></div>`;
  const form = view.querySelector("form");
  const field = form.querySelector("textarea");
  function list() {
    showNotes(directives,"Clear","No standing directives.", id => {
      directives = directives.filter(note => note.id !== id);
      notify("Cleared directive #" + id);
      list();
    });
  }
  field.oninput = () => form.querySelector("button").disabled = !field.value.trim();
  form.onsubmit = event => {
    event.preventDefault();
    if (!field.value.trim()) return;
    notify(addDirective(field.value));
    field.value = "";
    field.oninput();
    list();
  };
  list();
}

function suggestionMarkup() {
  if (!suggestion.pending) return '<p class="muted">No pending suggestions.</p>';
  return `<div class="proposal"><h3>web <small>Suggestion #4</small></h3>
    <div class="changes">${changeLines(["+" + suggestion.addition])}</div>
    <div class="inline"><button id="approve" class="button primary">Approve</button>
      <button id="reject" class="button">Reject</button></div></div>`;
}

function review(approve) {
  check(suggestion.pending && typeof approve === "boolean", "Suggestion already resolved");
  if (approve && profiles.web.saved !== suggestion.base) {
    notify("The web profile changed. This suggestion is out of date.");
    return;
  }
  if (approve) profiles.web.saved += "\n\n" + suggestion.addition;
  suggestion.pending = false;
  renderProfile();
  notify(approve ? "Updated the web profile" : "Suggestion rejected");
}

function bindEditor() {
  const profile = profiles[scope];
  const form = view.querySelector(".editor");
  check(profile && form, "Unknown profile scope");
  const field = form.querySelector("textarea");
  const save = form.querySelector("[type=submit]");
  const reload = form.querySelector("[type=button]");
  const status = form.querySelector("[role=status]");
  function paint() {
    const dirty = profile.draft !== undefined;
    const conflict = dirty && profile.base !== profile.saved;
    save.disabled = !dirty || conflict;
    reload.hidden = !conflict;
    status.textContent = conflict ? "Saved profile changed. Copy your draft before reloading." : dirty ? "Unsaved changes" : "";
  }
  field.value = profile.draft ?? profile.saved;
  field.oninput = () => {
    if (profile.draft === undefined) profile.base = profile.saved;
    profile.draft = field.value === profile.saved ? undefined : field.value;
    paint();
  };
  reload.onclick = () => {
    profile.draft = undefined;
    field.value = profile.saved;
    paint();
  };
  form.onsubmit = event => {
    event.preventDefault();
    if (save.disabled) return;
    check(profile.base === profile.saved && profile.draft === field.value, "Stale draft");
    profile.saved = profile.draft;
    profile.draft = undefined;
    paint();
    notify("Profile saved");
  };
  paint();
}

function renderProfile() {
  view.innerHTML = `<div class="page context profile">
    ${pageTitle("Profile","","Global preferences apply to every turn. Repository rules apply when that project comes up.")}
    <section class="between"><h2>Profile updates</h2>
      <select aria-label="Profile updates" id="approval" class="field">
        <option value="ask">Ask for approval</option><option value="auto">Apply automatically</option>
      </select></section>
    <form class="editor">
      <div class="between"><h2>Profile document</h2>
        <label>Scope <select aria-label="Scope" class="field" id="scope">${Object.keys(profiles).map(repo =>
          `<option>${repo}</option>`).join("")}</select></label></div>
      <textarea class="field" rows="8" aria-label="Markdown" spellcheck="false"></textarea>
      <div class="inline"><button class="button primary" type="submit">Save profile</button>
        <button class="button" type="button" hidden>Discard draft and reload</button><small role="status"></small></div>
    </form>
    <section><h2>Pending suggestions</h2>${suggestionMarkup()}</section></div>`;
  const mode = view.querySelector("#approval");
  mode.value = approval;
  mode.onchange = () => {
    approval = mode.value;
    notify(approval === "ask" ? "New suggestions will need approval" : "Future updates will apply automatically");
  };
  const selector = view.querySelector("#scope");
  selector.value = scope;
  selector.onchange = () => {
    check(Object.hasOwn(profiles,selector.value), "Unknown repository");
    scope = selector.value;
    bindEditor();
  };
  bindEditor();
  if (!suggestion.pending) return;
  view.querySelector("#approve").onclick = () => review(true);
  view.querySelector("#reject").onclick = () => review(false);
}
