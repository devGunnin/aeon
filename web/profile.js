import { get, put } from "./api.js";
import { assert, h, pageTitle, toast } from "./dom.js";
import { openCards } from "./inbox.js";
import { subscribe } from "./state.js";

const PROFILE = "/api/profile";
const drafts = new Map();
const normalize = (text) => text.replace(/\r\n?/g, "\n");
const documentPath = (repo) => `${PROFILE}/document${repo ? `?repo=${encodeURIComponent(repo)}` : ""}`;

function approvalMode(refresh) {
  const select = h("select.field", { id: "profile-mode", disabled: true },
    h("option", { value: "ask" }, "Ask for approval"),
    h("option", { value: "auto" }, "Apply automatically"));
  let current = null;
  let saving = false;
  select.addEventListener("change", async () => {
    const mode = select.value;
    assert(current !== null && !saving, "the approval mode is ready to change");
    assert(mode === "ask" || mode === "auto", "the selected approval mode is valid");
    saving = true;
    select.disabled = true;
    try {
      await put(`${PROFILE}/mode`, { mode });
      current = mode;
    } catch (err) {
      toast(`Could not change profile mode: ${err.message}`, "error");
    } finally {
      saving = false;
      select.value = current;
      select.disabled = false;
      refresh();
    }
  });
  return {
    element: h("section.between", {},
      h("h2", {}, h("label", { for: select.id }, "Profile updates")), select),
    update(mode) {
      if (saving) return;
      current = mode;
      select.value = mode;
      select.disabled = false;
    },
  };
}

class DocumentEditor {
  constructor() {
    this.repo = "";
    this.saved = undefined;
    this.repos = null;
    this.saving = false;
    this.live = true;
    this.read = 0;
    this.error = "";
    this.scope = h("select.field", { id: "profile-scope", disabled: true });
    this.field = h("textarea.field", { id: "profile-text", rows: "8", disabled: true,
      spellcheck: "false", "aria-label": "Markdown", "aria-describedby": "profile-document-status" });
    this.status = h("small", { id: "profile-document-status", role: "status" });
    this.save = h("button.button.primary", { type: "submit", disabled: true }, "Save profile");
    this.reload = h("button.button", { type: "button", hidden: true, onclick: () => {
      if (this.conflicted()) drafts.delete(this.repo);
      this.open(this.repo);
    } }, "Reload");
    this.scope.addEventListener("change", () => this.open(this.scope.value));
    this.field.addEventListener("input", () => this.edit());
    this.element = h("form.editor", { onsubmit: (event) => {
      event.preventDefault();
      if (!this.save.disabled) this.write();
    } },
    h("div.between", {},
      h("h2", {}, "Profile document"),
      h("label", {}, "Scope ", this.scope)),
    this.field,
    h("div.inline", {}, this.save, this.reload, this.status));
  }

  setRepos(repos) {
    if (this.repos?.length === repos.length && this.repos.every((repo, index) => repo === repos[index])) return;
    const first = this.repos === null;
    this.repos = repos;
    this.scope.replaceChildren(h("option", { value: "" }, "Global"),
      ...repos.map((repo) => h("option", { value: repo }, repo)));
    const selected = repos.includes(this.repo) ? this.repo : "";
    this.scope.value = selected;
    if (first || selected !== this.repo) this.open(selected);
  }

  open(repo) {
    assert(repo === "" || this.repos.includes(repo), "the profile scope is global or registered");
    assert(this.scope.value === repo, "the selected profile matches the editor");
    this.repo = repo;
    this.saved = undefined;
    this.error = "";
    this.field.value = drafts.get(repo)?.text ?? "";
    this.paint();
    this.load();
  }

  conflicted() {
    const draft = drafts.get(this.repo);
    return this.saved !== undefined && draft !== undefined && draft.base !== this.saved;
  }

  paint() {
    const draft = drafts.get(this.repo);
    const ready = this.saved !== undefined;
    const conflict = this.conflicted();
    this.scope.disabled = this.saving;
    this.field.disabled = this.saving || (!ready && !draft);
    this.save.disabled = this.saving || !ready || !draft || conflict;
    this.reload.hidden = this.saving || (!conflict && !this.error);
    this.reload.textContent = conflict ? "Discard draft and reload" : "Retry";
    this.status.textContent = this.documentStatus(conflict, draft);
  }

  documentStatus(conflict, draft) {
    if (conflict) return "The saved document changed. Copy your draft before reloading.";
    if (this.error) return this.error;
    if (this.saving) return "Saving…";
    if (draft) return "Unsaved changes";
    return this.saved === undefined ? "Loading…" : "";
  }

  async load() {
    if (this.repos === null || this.saving) return;
    const read = ++this.read;
    const repo = this.repo;
    try {
      const { text } = await get(documentPath(repo));
      assert(typeof text === "string", "the profile document is plain text");
      if (!this.live || read !== this.read) return;
      assert(repo === this.repo, "the latest response matches the selected scope");
      this.saved = text;
      this.error = "";
      const draft = drafts.get(repo);
      if (draft?.text === normalize(text)) drafts.delete(repo);
      if (!drafts.has(repo) && this.field.value !== normalize(text)) this.field.value = text;
    } catch (err) {
      if (!this.live || read !== this.read) return;
      this.error = `Could not load the document: ${err.message}`;
    }
    this.paint();
  }

  edit() {
    assert(this.saved !== undefined || drafts.has(this.repo), "editing starts with a document or draft");
    assert(!this.saving, "editing is paused while saving");
    const text = this.field.value;
    if (this.saved !== undefined && text === normalize(this.saved)) drafts.delete(this.repo);
    else drafts.set(this.repo, { text, base: drafts.get(this.repo)?.base ?? this.saved });
    this.paint();
  }

  async write() {
    const repo = this.repo;
    const draft = drafts.get(repo);
    assert(draft && typeof draft.text === "string", "saving requires a Markdown draft");
    assert(typeof draft.base === "string" && draft.base === this.saved, "saving requires the current base");
    this.saving = true;
    this.read += 1;
    this.paint();
    try {
      await put(documentPath(repo), draft);
      if (drafts.get(repo) === draft) drafts.delete(repo);
      if (repo === this.repo) this.saved = draft.text;
      toast("Profile saved");
    } catch (err) {
      toast(`Could not save the document: ${err.message}`, "error");
    } finally {
      this.saving = false;
      if (this.live) {
        this.paint();
        this.load();
      }
    }
  }
}

/** Suggested changes are decided in the inbox: this only leads there. */
function suggested() {
  const line = h("p.muted");
  return {
    element: h("section", {}, h("h2", {}, "Suggested changes"), line),
    update() {
      const waiting = openCards().filter((card) => card.kind === "profile");
      const many = `${waiting.length} ${waiting.length === 1 ? "waits" : "wait"} in the Inbox`;
      line.replaceChildren(waiting.length === 0 ? "None." : h("a.ref", { href: `#/inbox/${waiting[0].id}` }, many));
    },
  };
}

function checkMetadata({ mode, repos }) {
  assert(mode === "ask" || mode === "auto", "profile mode is ask or auto");
  assert(Array.isArray(repos) && repos.every((repo) => typeof repo === "string" && repo.length > 0),
    "registered repositories have names");
  assert(new Set(repos).size === repos.length, "registered repository names are unique");
}

export function mountProfile(root) {
  let live = true;
  let latest = 0;
  const editor = new DocumentEditor();
  const mode = approvalMode(refresh);
  const pending = suggested();
  const status = h("p.muted", { role: "status" }, "Loading profile…");
  const retry = h("button.button", { type: "button", hidden: true, onclick: refresh }, "Retry");
  const content = h("div.profile-parts", { hidden: true }, mode.element, editor.element, pending.element);
  root.replaceChildren(h("div.page.profile", {},
    pageTitle("Profile", null, "Global preferences apply to every turn. Repository rules apply when that project comes up."),
    status, retry, content));

  async function refresh() {
    if (!live) return;
    const request = ++latest;
    editor.load();
    try {
      const profile = await get(PROFILE);
      if (!live || request !== latest) return;
      checkMetadata(profile);
      mode.update(profile.mode);
      editor.setRepos(profile.repos);
      content.hidden = false;
      status.hidden = true;
      retry.hidden = true;
    } catch (err) {
      if (!live || request !== latest) return;
      status.textContent = `Could not load the profile: ${err.message}`;
      status.hidden = false;
      retry.hidden = false;
    }
  }

  const stops = [subscribe("profile", refresh), subscribe("cards", pending.update)];
  pending.update();
  refresh();
  return () => {
    live = false;
    editor.live = false;
    stops.forEach((stop) => stop());
  };
}
