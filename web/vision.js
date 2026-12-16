import { get, post } from "./api.js";
import { diffFiles } from "./diff.js";
import { assert, h, toast } from "./dom.js";
import { markdown } from "./markdown.js";
import { putCard } from "./state.js";

const drafts = new Map();
const endpoint = (repo) => `/api/vision/${encodeURIComponent(repo)}`;
const change = (id) => get(`/api/cards/${id}/vision`);
const key = ({ repo, path }) => JSON.stringify([repo, path]);
const button = (label, onclick) => h("button.button", { type: "button", onclick }, label);
const link = (id, label) => h("a.ref", { href: `#/inbox/${id}` }, label);

function reasons({ rationale, tradeoffs }) {
  return [
    h("p", {}, h("strong", {}, "Rationale"), " · ", rationale),
    h("p", {}, h("strong", {}, "Tradeoffs and long-term effects"), " · ", tradeoffs),
  ];
}

/** The exact proposal is immutable and fetched only when the card is opened. */
export function visionReview(card, answers) {
  const element = h("section.vision-review", { "aria-label": "Vision proposal" });
  answers.inert = true;
  async function load() {
    element.replaceChildren("Loading change…");
    try {
      const proposal = await change(card.id);
      const { repo, path, base, author, diff } = proposal;
      assert(repo === card.repo && Number.isInteger(base), "the proposal names its repository and base");
      assert(typeof diff === "string" && diff.length > 0, "a proposal has a diff");
      element.replaceChildren(
        h("p.muted", {}, `Proposed by ${author} · ${base ? `from v${base}` : "from empty"} · ${path}`),
        ...reasons(proposal), diffFiles(diff));
      element.dataset.base = String(base);
      answers.inert = false;
    } catch (err) {
      element.replaceChildren(h("p.problem", { role: "alert" }, err.message), button("Retry", load));
    }
  }
  load();
  return element;
}

function decisionName(entry) {
  if (entry.version) return `v${entry.version} · Approved${entry.restore ? ` from v${entry.restore}` : ""}`;
  return { resolved: "Rejected", overtaken: "Overtaken", withdrawn: "Withdrawn" }[entry.state];
}

function historyRow(entry, view) {
  const when = new Date((entry.settled_at ?? entry.created_at) * 1000).toLocaleString();
  const preview = h("div.prose");
  const actions = h("div.inline", {}, link(entry.card, `Decision c${entry.card}`));
  const row = h("details", {}, h("summary", {}, decisionName(entry)),
    h("small", {}, `${entry.author} · ${when}`), ...reasons(entry), preview, actions);
  async function load() {
    if (!row.open || preview.hasChildNodes() || entry.version === view.document?.version) return;
    preview.replaceChildren("Loading…");
    try {
      const proposal = await change(entry.card);
      if (!row.isConnected) return;
      assert(key(proposal) === key(view.document), "history belongs to this repository");
      assert(typeof proposal.text === "string", "history has Markdown");
      preview.replaceChildren(markdown(proposal.text));
      if (proposal.text !== view.document.text) {
        const label = entry.version ? `Restore v${entry.version}` : "Revise draft";
        actions.prepend(button(label, () => view.start(proposal, entry.version)));
      }
    } catch (err) {
      preview.replaceChildren(h("p.problem", {}, err.message), button("Retry", () => {
        preview.replaceChildren();
        load();
      }));
    }
  }
  row.addEventListener("toggle", load);
  return row;
}

function draftForm(draft, send, discard) {
  const text = h("textarea.field", { id: "vision-text", required: true, readonly: !!draft.restore });
  const why = h("textarea.field", { required: true, rows: 2 });
  const costs = h("textarea.field", { required: true, rows: 2 });
  text.value = draft.text;
  why.value = draft.rationale;
  costs.value = draft.tradeoffs;
  const submit = h("button.button.primary", { type: "submit" }, "Send to Inbox");
  const status = h("p.muted", { role: "status" });
  const rebase = button("Use latest base", () => {
    draft.base = latest;
    update(latest);
  });
  let latest = draft.base;
  const form = h("form.vision-draft", { onsubmit: (event) => {
    event.preventDefault();
    if (!submit.disabled) send(draft, form);
  } }, h("label", {}, draft.restore ? `Restore v${draft.restore}` : "Markdown draft", text),
  h("label", {}, "Rationale", why), h("label", {}, "Tradeoffs and long-term effects", costs),
  status, h("div.inline", {}, submit, rebase, button("Discard draft", discard)));
  form.addEventListener("input", () => {
    draft.text = text.value;
    draft.rationale = why.value;
    draft.tradeoffs = costs.value;
  });
  function update(version) {
    latest = version;
    const stale = latest !== draft.base;
    rebase.hidden = !stale;
    submit.disabled = stale;
    status.textContent = stale
      ? "Vision changed. Compare your draft with the approved version above before using the latest base."
      : "Only your explicit approval in the Inbox will change Vision.";
  }
  return { element: form, update };
}

export class Vision {
  constructor() {
    this.read = 0;
    this.element = h("div.profile-parts", { hidden: true });
    this.content = h("div");
    this.editor = h("div");
    this.pending = h("section.vision-pending");
    this.history = h("section.vision-history");
    this.problem = h("div.problem", { role: "alert" });
    this.startButton = button("Propose edit", () => this.start(this.document));
    this.title = h("h2");
    this.element.append(h("section.editor", {}, h("div.between", {}, this.title, this.startButton),
      this.content, this.problem, this.editor), this.pending, this.history);
  }

  leave() {
    this.read++;
    this.repo = null;
  }

  async open(repo) {
    assert(repo, "Vision has no global scope");
    const read = ++this.read;
    if (this.repo !== repo) {
      this.repo = repo;
      this.document = null;
      this.title.textContent = "Loading Vision…";
      this.startButton.hidden = true;
      for (const part of [this.editor, this.content, this.pending, this.history, this.problem]) part.replaceChildren();
    }
    try {
      const doc = await get(endpoint(repo));
      if (read !== this.read) return;
      assert(doc.repo === repo && Number.isInteger(doc.version), "Vision matches the requested scope");
      assert(typeof doc.text === "string" && Array.isArray(doc.history), "Vision has Markdown and history");
      this.problem.replaceChildren();
      this.render(doc);
    } catch (err) {
      if (read !== this.read) return;
      this.problem.replaceChildren(err.message, button("Retry", () => this.open(repo)));
    }
  }

  render(doc) {
    const changed = !this.document || key(this.document) !== key(doc);
    const updated = changed || this.document.version !== doc.version;
    this.document = doc;
    this.title.textContent = doc.version ? `Approved · v${doc.version}` : "No Vision yet";
    this.startButton.textContent = doc.version ? "Propose edit" : "Propose Vision";
    if (updated) {
      this.content.replaceChildren(doc.version ? h("article.prose", {}, markdown(doc.text))
        : h("p.muted", {}, "Vision is optional. Add lasting goals, architectural principles or essential constraints as this project grows."));
    }
    const pending = doc.history.filter((entry) => entry.state === "open");
    const past = doc.history.filter((entry) => entry.state !== "open");
    this.pending.replaceChildren(h("h2", {}, "Pending changes"), ...(pending.length
      ? pending.map(({ card }) => link(card, `Review diff in Inbox · c${card}`))
      : [h("p.muted", {}, "None. Every change needs approval.")]));
    if (updated || this.lastDecision !== past[0]?.card || this.count !== past.length) {
      this.history.replaceChildren(h("h2", {}, "History"), ...(past.length
        ? past.map((entry) => historyRow(entry, this)) : [h("p.muted", {}, "No decisions yet.")]));
      this.lastDecision = past[0]?.card;
      this.count = past.length;
    }
    if (changed || Boolean(this.form) !== drafts.has(key(doc))) this.showDraft();
    this.form?.update(doc.version);
  }

  start(source, restore = null) {
    const id = key(this.document);
    if (drafts.has(id)) {
      toast("Finish or discard your current draft first.", "error");
      return;
    }
    assert(key(source) === id, "a draft stays in its repository");
    assert(!restore || restore < this.document.version, "restore an earlier version");
    drafts.set(id, { text: source.text, base: this.document.version, restore,
      rationale: restore ? "" : source.rationale ?? "", tradeoffs: restore ? "" : source.tradeoffs ?? "" });
    this.showDraft();
    this.form.element.querySelector("textarea").focus();
  }

  showDraft() {
    const id = key(this.document);
    const draft = drafts.get(id);
    this.editor.replaceChildren();
    this.startButton.hidden = !!draft;
    this.form = null;
    if (!draft) return;
    this.form = draftForm(draft, (current, form) => this.send(current, form), () => {
      drafts.delete(id);
      this.showDraft();
    });
    this.form.update(this.document.version);
    this.editor.append(this.form.element);
  }

  async send(draft, form) {
    const doc = this.document;
    const id = key(doc);
    assert(drafts.get(id) === draft && !form.inert, "submit one active draft");
    assert(doc.version === draft.base, "submit against the reviewed version");
    form.inert = true;
    const submitted = { ...draft };
    try {
      const { card } = await post(endpoint(doc.repo), {
        ...submitted, path: doc.path, text: draft.restore ? undefined : draft.text,
      });
      putCard(card);
      if (drafts.get(id) === draft && Object.keys(submitted).every((field) => draft[field] === submitted[field])) {
        drafts.delete(id);
      }
      if (this.document && this.repo === doc.repo && key(this.document) === id) {
        if (!drafts.has(id)) this.showDraft();
        this.open(doc.repo);
      }
      toast(`Vision awaits approval in the Inbox on c${card.id}`);
    } catch (err) {
      toast(`Could not propose Vision: ${err.message}`, "error");
      if (this.repo === doc.repo) this.open(doc.repo);
    } finally {
      form.inert = false;
    }
  }
}
