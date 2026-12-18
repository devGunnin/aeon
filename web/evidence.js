// Where a facet comes from: the lines of the diff it was read in, or the files it counts.
// The diff is the one the card was written from, kept by Aeon, not the worker's latest.

import { get } from "./api.js";
import { patchFiles, patchLine } from "./diff.js";
import { assert, h, icon, iconButton } from "./dom.js";
import { isOwn, missedText, reading, standing, valueText } from "./facets.js";

/** Lines shown before and after the one that is cited. */
const AROUND = 6;
const FILES_SHOWN = 60;

function changedLines(file, kind) {
  return file.lines.filter((line) => line.kind === kind).length;
}

/** The stretches of a file around its cited lines, joined where they meet. */
export function excerpts(file, cited) {
  const first = Math.max(0, file.lines.findIndex((line) => line.opens));
  const spans = [];
  for (const at of [...cited].sort((a, b) => a - b)) {
    const line = at - file.start;
    const from = Math.max(first, line - AROUND);
    const to = Math.min(file.lines.length, line + AROUND + 1);
    const last = spans.at(-1);
    if (last && from <= last.to) last.to = to;
    else spans.push({ from, to });
  }
  return spans;
}

function excerptView(file, cited) {
  const block = ({ from, to }) => h("div.changes", {}, file.lines.slice(from, to).map((line, index) => {
    const el = patchLine(line);
    if (cited.has(file.start + from + index)) el.dataset.cited = "yes";
    return el;
  }));
  const spans = excerpts(file, cited);
  const host = h("div.excerpts", {}, spans.map(block));
  const shown = spans.reduce((sum, { from, to }) => sum + to - from, 0);
  const whole = h("button.button.quiet", { type: "button", onclick: () => {
    host.replaceChildren(block({ from: 0, to: file.lines.length }));
    whole.remove();
  } }, `Show all ${file.lines.length} lines`);
  return h("section.diff", {},
    h("header", {}, icon("branch", 16), h("span", {}, file.name), shown < file.lines.length && whole), host);
}

function citedLines(files, evidence) {
  const byFile = new Map();
  for (const { at } of evidence) {
    const file = files.findLast((each) => each.start <= at);
    assert(file && at < file.start + file.lines.length, "a cited line is in the diff");
    if (!byFile.has(file)) byFile.set(file, new Set());
    byFile.get(file).add(at);
  }
  return [...byFile].map(([file, cited]) => excerptView(file, cited));
}

/** Every file with its share of the change; one opens to its lines. */
function fileList(files) {
  const counted = files.map((file) => ({ file, added: changedLines(file, "add"), removed: changedLines(file, "remove") }));
  counted.sort((a, b) => b.added + b.removed - a.added - a.removed);
  const most = Math.max(1, ...counted.map(({ added, removed }) => added + removed));
  const row = ({ file, added, removed }) => {
    const share = h("span.share", { "aria-hidden": "true" }, h("i.add"), h("i.remove"));
    share.style.setProperty("--added", added / most);
    share.style.setProperty("--removed", removed / most);
    const el = h("details.changed-file", { ontoggle: () => {
      if (el.open && el.childElementCount === 1) el.append(h("div.changes", {}, file.lines.map(patchLine)));
    } }, h("summary", {}, h("span.file-name", {}, file.name), share, h("span.count", {}, `+${added} −${removed}`)));
    return el;
  };
  const rest = counted.slice(FILES_SHOWN);
  const list = h("div.changed-files", {}, counted.slice(0, FILES_SHOWN).map(row));
  if (rest.length > 0) {
    const more = h("button.button.quiet", { type: "button", onclick: () => more.replaceWith(...rest.map(row)) }, `Show ${rest.length} more files`);
    list.append(more);
  }
  return list;
}

function askButton(words, onclick) {
  return h("button.button", { type: "button", onclick }, words);
}

function facetBody(facet, files, askAgent) {
  const basis = standing(facet);
  if (basis === "measured") return [fileList(files)];
  if (basis === "unchecked") {
    const ask = askAgent && askButton(`Ask the card agent to check ${facet.label}`, () => askAgent(facet));
    return [h("div.unchecked", {}, ask), fileList(files)];
  }
  if (facet.evidence.length === 0) {
    assert(!isOwn(facet), "what rests on no line has no evidence to load");
    const said = "The card agent saw nothing of it in the diff. Aeon’s search, which knows only the usual names, found no sign either.";
    return [h("p.muted", {}, said), fileList(files)];
  }
  if (facet.level === 0) {
    return [h("p.muted", {}, "Aeon’s search pointed here. The card agent judged that these lines do not count."), ...citedLines(files, facet.evidence)];
  }
  return [...citedLines(files, facet.evidence), ...missedLines(facet, files)];
}

/** The agent's words cover only the lines it cites: what else there is to see, the operator is shown. */
function missedLines(facet, files) {
  const { files: count, places } = facet.missed;
  if (count === 0) return [];
  const shown = places.length < count ? ` The first ${places.length}:` : "";
  return [h("p.muted", {}, `${missedText(facet)}: Aeon’s search found signs there that the card agent did not cite.${shown}`),
    ...citedLines(files, places)];
}

/** A change to the operator's own text, without the headers of a patch. */
function wordsChanged(file) {
  const from = file.lines.findIndex((line) => line.opens) + 1;
  return h("div.changes", {}, file.lines.slice(from).map(patchLine));
}

/** The pane with the ground of one facet, or with the whole change. */
export function evidencePane(cardId, { onClose }) {
  const body = h("div.evidence-body");
  const title = h("h2");
  const about = h("p.muted");
  const close = iconButton("close", "Close evidence", { onclick: onClose });
  const el = h("section.evidence", { hidden: true, tabindex: "-1", "aria-label": "Evidence" },
    h("header.between", {}, h("div", {}, title, about), close), body);
  /** The diff of one revision: a card written anew may cite another. */
  let loaded = { revision: null, diff: null };
  let latest = 0;
  /** What the body shows, so that a revision that leaves it alone keeps its place and open files. */
  let shown = null;

  function load(revision) {
    if (loaded.revision !== revision) {
      loaded = { revision, diff: get(`/api/cards/${cardId}/evidence`).then((diff) => ({ ...diff, files: diff.diff ? patchFiles(diff.diff) : [] })) };
    }
    return loaded.diff;
  }

  async function fill(subject, revision, build) {
    const request = ++latest;
    // The old evidence stays until the new one is there, so the page does not jump.
    body.setAttribute("aria-busy", "true");
    try {
      const diff = await load(revision);
      if (request !== latest) return;
      const now = JSON.stringify([subject, diff.truncated, diff.diff]);
      if (now === shown) return;
      const cut = diff.truncated && h("p.asset-note", {}, "The diff is longer than Aeon keeps. This is the first part of it.");
      body.replaceChildren(...(cut ? [cut] : []), ...(diff.files.length > 0 ? build(diff) : [h("p.muted", {}, "There is no diff any more.")]));
      body.scrollTop = 0;
      shown = now;
    } catch (err) {
      if (request !== latest) return;
      loaded = { revision: null, diff: null };
      shown = null;
      const retry = h("button.button", { type: "button", onclick: () => fill(subject, revision, build) }, "Try again");
      body.replaceChildren(h("p.problem", { role: "alert" }, `Could not show the evidence: ${err.message}`), retry);
    } finally {
      if (request === latest) body.removeAttribute("aria-busy");
    }
  }

  function tell(said, ask) {
    latest += 1;
    shown = null;
    body.removeAttribute("aria-busy");
    body.replaceChildren(h("p.muted", {}, said), ...(ask ? [h("div.unchecked", {}, ask)] : []));
  }

  return {
    el,
    showFacet(facet, revision, askAgent) {
      const { weight, grounds } = reading(facet);
      title.textContent = `${facet.label}: ${valueText(facet)}`;
      about.textContent = standing(facet) === "unchecked" ? grounds : `${weight}. ${grounds}`;
      close.hidden = false;
      el.hidden = false;
      if (isOwn(facet) && facet.evidence.length === 0) return tell("No line of a change stands behind it.", askAgent && askButton("Ask what it rests on", () => askAgent(facet)));
      return fill([facet, askAgent !== null], revision, (diff) => facetBody(facet, diff.files, askAgent));
    },
    /** Every file of the change: what there is to see when no facet stands for it. */
    showFiles(revision) {
      title.textContent = "Its files";
      about.textContent = "Open one to read its lines.";
      close.hidden = false;
      el.hidden = false;
      return fill("files", revision, (diff) => [fileList(diff.files)]);
    },
    /** Text of the operator's own, changed: all of it, always. */
    showText(revision) {
      el.dataset.always = "yes";
      title.textContent = "The change";
      about.textContent = "";
      close.hidden = true;
      el.hidden = false;
      return fill("text", revision, (diff) => diff.files.map(wordsChanged));
    },
    hide() {
      latest += 1;
      shown = null;
      el.hidden = true;
      body.replaceChildren();
    },
  };
}
