import { get, put } from "./api.js";
import { assert, h, icon, pageTitle, toast } from "./dom.js";
import { openCards } from "./inbox.js";
import { markdown } from "./markdown.js";
import { mountCardAgent } from "./orchestrator.js";
import { exportDialog, importBanner, openImport, pickPack } from "./packs.js";
import { Vision } from "./vision.js";
import { settle, standing as setupStanding, watch as watchSetup } from "./setup-standing.js";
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

/**
 * One Markdown document: read as rendered, edited as text, saved as a whole. A draft outlives the
 * view, and is never saved over a text that changed since it was begun.
 */
class MarkdownEditor {
  constructor({ id, title, edit, save, saved, empty }) {
    this.words = { edit, saved, empty };
    /** The path of the document that is open. Drafts are kept by it. */
    this.path = null;
    this.saved = undefined;
    /** The most bytes the daemon saves, if it says so. */
    this.limit = Infinity;
    this.saving = false;
    this.live = true;
    this.read = 0;
    this.error = "";
    this.field = h("textarea.field", { id: `${id}-text`, rows: "8", disabled: true,
      spellcheck: "false", "aria-label": "Markdown", "aria-describedby": `${id}-document-status` });
    this.status = h("small", { id: `${id}-document-status`, role: "status" });
    this.save = h("button.button.primary", { type: "submit", disabled: true }, save);
    this.reload = h("button.button", { type: "button", hidden: true, onclick: () => {
      if (this.conflicted()) drafts.delete(this.path);
      this.open(this.path);
    } }, "Reload");
    this.field.addEventListener("input", () => this.edit());
    this.preview = h("article.prose");
    this.toggle = h("button.button", { type: "button", onclick: () => {
      this.editing = !this.editing;
      this.paint();
      if (this.editing) this.field.focus();
    } });
    this.actions = h("div.inline", {}, this.save, this.reload, this.status);
    this.element = h("form.editor", { onsubmit: (event) => {
      event.preventDefault();
      if (!this.save.disabled) this.write();
    } },
    h("div.between", {}, h("h2", {}, title), this.toggle),
    this.preview, this.field, this.actions);
  }

  open(path) {
    this.editing = drafts.has(path);
    this.path = path;
    this.saved = undefined;
    this.error = "";
    this.field.value = drafts.get(path)?.text ?? "";
    this.paint();
    this.load();
  }

  conflicted() {
    const draft = drafts.get(this.path);
    return this.saved !== undefined && draft !== undefined && draft.base !== this.saved;
  }

  /** How many bytes the text is over the limit. */
  excess(text) {
    return this.limit === Infinity ? 0 : new TextEncoder().encode(text).length - this.limit;
  }

  paint() {
    const draft = drafts.get(this.path);
    const ready = this.saved !== undefined;
    const conflict = this.conflicted();
    const excess = this.excess(draft?.text ?? this.saved ?? "");
    this.field.disabled = this.saving || (!ready && !draft);
    this.save.disabled = this.saving || !ready || !draft || conflict || excess > 0;
    this.reload.hidden = this.saving || (!conflict && !this.error);
    this.reload.textContent = conflict ? "Discard draft and reload" : "Retry";
    this.status.textContent = this.documentStatus(conflict, draft, excess);
    this.toggle.disabled = this.saving || (!ready && !draft);
    this.toggle.textContent = this.editing ? "Preview" : draft ? "Resume edit" : this.words.edit;
    this.field.hidden = !this.editing;
    this.preview.hidden = this.editing;
    this.actions.hidden = !this.editing && !draft && !this.error && excess <= 0;
    if (!this.editing) {
      const text = draft?.text ?? this.saved;
      const empty = ready ? this.words.empty : this.documentStatus(conflict, draft, excess);
      this.preview.replaceChildren(text?.trim() ? markdown(text) : h("p.muted", {}, empty));
    }
  }

  documentStatus(conflict, draft, excess) {
    if (conflict) return "The saved document changed. Copy your draft before reloading.";
    if (this.error) return this.error;
    if (this.saving) return "Saving…";
    if (excess > 0) return `${Math.ceil(excess / 1024)} KB over the limit of ${this.limit / 1024} KB. Shorten it${draft ? " to save" : ""}.`;
    if (draft) return "Unsaved changes";
    return this.saved === undefined ? "Loading…" : "";
  }

  async load() {
    if (this.path === null || this.saving) return;
    const read = ++this.read;
    const { path } = this;
    try {
      const { text, max_bytes: limit } = await get(path);
      assert(typeof text === "string", "the document is plain text");
      if (!this.live || read !== this.read) return;
      assert(path === this.path, "the latest response is of the open document");
      this.saved = text;
      this.limit = limit ?? Infinity;
      this.error = "";
      const draft = drafts.get(path);
      if (draft?.text === normalize(text)) drafts.delete(path);
      if (!drafts.has(path) && this.field.value !== normalize(text)) this.field.value = text;
    } catch (err) {
      if (!this.live || read !== this.read) return;
      this.error = `Could not load the document: ${err.message}`;
    }
    this.paint();
  }

  edit() {
    assert(this.saved !== undefined || drafts.has(this.path), "editing starts with a document or draft");
    assert(!this.saving, "editing is paused while saving");
    const text = this.field.value;
    if (this.saved !== undefined && text === normalize(this.saved)) drafts.delete(this.path);
    else drafts.set(this.path, { text, base: drafts.get(this.path)?.base ?? this.saved });
    this.paint();
  }

  async write() {
    const { path } = this;
    const draft = drafts.get(path);
    assert(draft && typeof draft.text === "string", "saving requires a Markdown draft");
    assert(typeof draft.base === "string" && draft.base === this.saved, "saving requires the current base");
    this.saving = true;
    this.read += 1;
    this.paint();
    try {
      await put(path, draft);
      if (drafts.get(path) === draft) drafts.delete(path);
      if (path === this.path) {
        this.saved = draft.text;
        this.editing = false;
      }
      toast(this.words.saved);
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

/** The working preferences, for all repositories or for one. */
class ProfileEditor extends MarkdownEditor {
  constructor() {
    super({ id: "profile", title: "Working preferences", edit: "Edit profile", save: "Save profile",
      saved: "Profile saved", empty: "No preferences saved for this scope." });
    this.repo = "";
    this.repos = null;
    this.scope = h("select.field", { id: "profile-scope", disabled: true });
  }

  setRepos(repos) {
    if (this.repos?.length === repos.length && this.repos.every((repo, index) => repo === repos[index])) return;
    const first = this.repos === null;
    this.repos = repos;
    this.scope.replaceChildren(h("option", { value: "" }, "Global"),
      ...repos.map((repo) => h("option", { value: repo }, repo)));
    const selected = repos.includes(this.repo) ? this.repo : "";
    this.scope.value = selected;
    if (first || selected !== this.repo) this.choose(selected);
  }

  choose(repo) {
    assert(repo === "" || this.repos.includes(repo), "the profile scope is global or registered");
    assert(this.scope.value === repo, "the selected profile matches the editor");
    this.repo = repo;
    this.open(documentPath(repo));
  }

  paint() {
    super.paint();
    this.scope.disabled = this.saving;
  }
}

/** The card agent's own settings. Its preferences go to it alone, whatever repository a card is about. */
function cardAgent() {
  const picker = mountCardAgent();
  const editor = new MarkdownEditor({ id: "cards", title: "Card preferences", edit: "Edit preferences", save: "Save preferences",
    saved: "Card preferences saved", empty: "None yet. Say what every card should have, or tell the orchestrator." });
  const stop = subscribe("card-preferences", () => editor.load());
  editor.open(`${PROFILE}/cards`);
  return {
    element: h("section.card-agent", { "aria-label": "Card agent" },
      h("header", {}, h("h2", {}, "Card agent"),
        h("p.muted", {}, "Writes your Inbox cards and answers you under them. Nothing here reaches workers or the orchestrator.")),
      h("div.profile-parts", {}, editor.element, h("section", {}, h("h2", {}, "Engine and model"), picker.el))),
    leave() {
      stop();
      editor.live = false;
      picker.destroy();
    },
  };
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

function documents(editor, mode, pending) {
  const vision = new Vision();
  const profile = h("div.profile-parts", {}, editor.element, mode.element, pending.element);
  const preferences = h("button", { type: "button", onclick: () => show(false) }, "Profile");
  const direction = h("button", { type: "button", onclick: () => show(true) }, "Vision");
  const tabs = h("div.segmented", { role: "group", "aria-label": "Repository documents" }, preferences, direction);
  const element = h("div", { hidden: true }, h("div.document-scope", {},
    h("label", {}, "Scope ", editor.scope), tabs), profile, vision.element);

  function show(active) {
    assert(!active || editor.repo, "Vision requires a repository");
    tabs.hidden = !editor.repo;
    profile.hidden = active;
    vision.element.hidden = !active;
    preferences.setAttribute("aria-pressed", String(!active));
    direction.setAttribute("aria-pressed", String(active));
    if (active) vision.open(editor.repo);
  }

  editor.scope.addEventListener("change", () => {
    editor.choose(editor.scope.value);
    show(profile.hidden && !!editor.repo);
  });
  show(false);
  return {
    element,
    refresh() {
      if (!editor.repo) show(false);
      else if (profile.hidden) vision.open(editor.repo);
    },
    leave: () => vision.leave(),
  };
}

/** The one offer of setup to a home that was in use before setup existed. */
function setupOffer() {
  const dismiss = h("button.button.quiet", { type: "button", onclick: async () => {
    dismiss.disabled = true;
    try {
      await settle("dismissed");
    } catch (err) {
      dismiss.disabled = false;
      toast(`Could not dismiss this: ${err.message}`, "error");
    }
  } }, "Dismiss");
  const element = h("div.advice.setup-offer", {}, h("b", {}, "New to Aeon setup?"),
    " Check your accounts and tailor your preferences in a few minutes.",
    h("div.inline", {}, h("a.button.primary", { href: "#/setup" }, "Review settings"), dismiss));
  const show = () => {
    element.hidden = setupStanding() !== "offer";
  };
  show();
  return { element, stop: watchSetup(show) };
}

/** `part` is `cards` when the operator came for the settings of the card agent. */
export function mountProfile(root, part = null) {
  let live = true;
  let latest = 0;
  const editor = new ProfileEditor();
  const mode = approvalMode(refresh);
  const pending = suggested();
  const status = h("p.muted", { role: "status" }, "Loading profile…");
  const retry = h("button.button", { type: "button", hidden: true, onclick: refresh }, "Retry");
  const content = documents(editor, mode, pending);
  const cards = cardAgent();
  let sought = part === "cards";
  const offer = setupOffer();
  const restore = importBanner();
  const exporter = exportDialog();
  const chooseImport = async () => {
    const file = await pickPack();
    if (file && live) openImport(file);
  };
  const exportButton = h("button.button", { type: "button", onclick: () => exporter.open(exportButton) }, icon("upload", 17), "Export");
  const tools = h("div.inline", {},
    h("button.button", { type: "button", onclick: chooseImport }, icon("download", 17), "Import"),
    exportButton,
    h("a.button", { href: "#/setup" }, icon("sliders", 17), "Run setup"));
  root.replaceChildren(h("div.page.profile", {},
    pageTitle("Profile", tools, "Global preferences apply to every project. Choose a repository for its preferences and Vision."),
    restore.element, offer.element, status, retry, content.element, cards.element, exporter.element));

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
      content.refresh();
      content.element.hidden = false;
      status.hidden = true;
      retry.hidden = true;
      if (sought) cards.element.scrollIntoView({ block: "start" });
      sought = false;
    } catch (err) {
      if (!live || request !== latest) return;
      status.textContent = `Could not load the profile: ${err.message}`;
      status.hidden = false;
      retry.hidden = false;
    }
  }

  const stops = [subscribe("profile", refresh), subscribe("profile", restore.update), subscribe("cards", pending.update)];
  pending.update();
  refresh();
  return () => {
    live = false;
    content.leave();
    cards.leave();
    editor.live = false;
    offer.stop();
    restore.stop();
    if (exporter.element.open) exporter.element.close();
    stops.forEach((stop) => stop());
  };
}
