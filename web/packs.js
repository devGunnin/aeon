// Portable profiles (docs/api.md): a profile exported as a pack file, and a pack read part by part
// before it is imported, with one undo. A pack is someone else's text: all of it enters as text nodes.

import { del, get, post } from "./api.js";
import { assert, clock, h, icon, pageTitle, toast } from "./dom.js";

const PACK = "/api/profile/pack";
const IMPORT = "/api/profile/import";
/** Unchanged lines left in view on each side of a change; longer runs fold. */
const CONTEXT = 3;
const TAGS = new Set(["same", "mine", "add", "theirs"]);
/** The taste settings besides each agent's model and effort, in the order the pack lists them. */
const OTHER_SETTINGS = ["merge_method", "calm", "max_session_turns"];
const VISION = {
  proposed: "Arrives in your Inbox as a proposal, under either choice. Your approved Vision stays in force until you decide there.",
  approved: "The same as your approved Vision, so nothing goes to your Inbox.",
  waiting: "The same proposal is already waiting in your Inbox, so no second one is sent.",
};
const NEVER = "repository paths, origins, agent and load limits, time limits, items, cards, chat, assets, spend and directives";

/** The file chosen on Profile, for the import page to read when it opens. */
let chosen = null;

const plural = (count, one, many = `${one}s`) => `${count} ${count === 1 ? one : many}`;

/** "a, b and c". */
function series(parts) {
  return parts.flatMap((part, index) => [index === 0 ? null : index === parts.length - 1 ? " and " : ", ", part]).filter(Boolean);
}

/** Names as code, in a series. */
const names = (list) => series(list.map((name) => h("code", {}, name)));

/** The daemon's words, with its `quoted` names set as code. */
export function quoted(text) {
  assert(typeof text === "string", "a message is text");
  return text.split("`").map((part, index) => (index % 2 === 1 && part ? h("code", {}, part) : part));
}

export function kindTag(kind) {
  assert(kind === "share" || kind === "migration", `a pack is shared or a migration, not ${kind}`);
  return h("span.kind", { dataset: { kind } }, kind === "migration" ? "Migration pack" : "Shared pack");
}

/** "Exported 18 Dec 2026 from Aeon 0.1.6", from whichever of the two the pack states. */
export function provenance(preview) {
  const date = preview.exported_at ? new Date(preview.exported_at) : null;
  const day = date && !Number.isNaN(date.getTime())
    ? date.toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" }) : null;
  const from = preview.aeon ? `Aeon ${preview.aeon}` : null;
  if (day) return from ? `Exported ${day} from ${from}` : `Exported ${day}`;
  return from ? `Exported from ${from}` : "The pack does not say when it was exported";
}

/** Asks for a pack file: the File, or null when the picker is closed. */
export function pickPack() {
  return new Promise((resolve) => {
    const input = h("input", { type: "file", accept: ".tar,application/x-tar,.gz,.tgz" });
    input.addEventListener("change", () => resolve(input.files[0] ?? null));
    input.addEventListener("cancel", () => resolve(null));
    input.click();
  });
}

/** What importing `file` would change, in each mode. Writes nothing. */
export function readPack(file) {
  assert(file instanceof Blob && typeof file.name === "string", "a pack is a chosen file");
  return post(`${PACK}?${new URLSearchParams({ name: file.name })}`, file);
}

/** Imports `file`; `fingerprint` is the preview's, so a profile changed since is not written over. */
export function importPack(file, mode, fingerprint = "") {
  assert(["merge", "overwrite", "setup"].includes(mode), `an import merges or overwrites, not ${mode}`);
  return post(`${IMPORT}?${new URLSearchParams({ name: file.name, mode, fingerprint })}`, file);
}

/** Opens the import page on `file`. */
export function openImport(file) {
  chosen = file;
  window.location.hash = "#/profile/import";
}

/** A row of a pack's manifest; `absent` greys a part the pack does not hold. */
export function manifestRow(term, value, { note = null, where = null, absent = false, ...props } = {}) {
  return h("div", { "data-absent": absent, ...props }, h("dt", {}, term),
    h("dd", {}, value, note && h("small.muted", {}, note)), where && h("dd.where", {}, where));
}

/** The export dialog: which kind of pack, what it would hold, and the file it saves. */
export function exportDialog() {
  const element = h("dialog.pack-dialog", { "aria-labelledby": "export-title" });

  async function open(trigger) {
    trigger.disabled = true;
    try {
      render(await get(`${PACK}/contents`));
      element.showModal();
    } catch (err) {
      toast(`Could not read your profile for export: ${err.message}`, "error");
    } finally {
      trigger.disabled = false;
    }
  }

  function render(contents) {
    const kinds = [
      ["share", "Share with someone", "Your preferences and settings. Memories stay on this machine."],
      ["migration", "Move to another machine", "A shared pack plus your memories. Keep this file to yourself."],
    ];
    const choices = h("div.choices", { role: "radiogroup", "aria-label": "Kind of pack" }, kinds.map(([kind, title, text], index) =>
      h("label.choice", {}, h("input", { type: "radio", name: "pack-kind", value: kind, checked: index === 0 }), h("i"),
        h("div", {}, h("h3", {}, title), h("p", {}, text)))));
    const problem = h("p.problem", { role: "alert", hidden: true });
    const save = h("button.button.primary", { type: "button" }, icon("download", 17), "Export pack");
    save.addEventListener("click", async () => {
      const kind = choices.querySelector(":checked").value;
      save.disabled = true;
      problem.hidden = true;
      try {
        const name = await download(kind, contents.names[kind]);
        element.close();
        toast(`Saved ${name}`);
      } catch (err) {
        problem.replaceChildren(...quoted(`The pack was not exported: ${err.message}`));
        problem.hidden = false;
      } finally {
        save.disabled = false;
      }
    });
    element.replaceChildren(
      h("div.between", {}, h("h2", { id: "export-title" }, "Export profile"),
        h("button.icon-button", { type: "button", "aria-label": "Close", title: "Close", onclick: () => element.close() }, icon("close"))),
      choices,
      h("div.between", {}, h("h3", {}, "In this pack"), h("span.when-share", {}, kindTag("share")), h("span.when-move", {}, kindTag("migration"))),
      exportManifest(contents),
      h("p.pack-note", {}, icon("lock", 16), h("span", {}, h("b", {}, "Never in a pack:"), ` ${NEVER}. A pack cannot grant a permission.`)),
      problem,
      h("footer", {}, h("small.muted", {}, h("span.when-share", {}, contents.names.share), h("span.when-move", {}, contents.names.migration)),
        h("div.inline", {}, h("button.button.quiet", { type: "button", onclick: () => element.close() }, "Cancel"), save)));
  }

  return { element, open };
}

function exportManifest(contents) {
  const held = [contents.global && "Global", ...contents.repos.map((repo) => h("code", {}, repo))].filter(Boolean);
  const others = OTHER_SETTINGS.filter((key) => Object.hasOwn(contents.settings, key));
  return h("dl.manifest", {},
    manifestRow("Preferences", held.length ? series(held) : "None yet", { absent: held.length === 0 }),
    manifestRow("Card preferences", contents.cards ? plural(contents.cards, "line") : "None yet", { absent: !contents.cards }),
    contents.visions.length
      ? manifestRow("Vision", ["Approved Vision for ", ...names(contents.visions)], { note: "Imports as an Inbox proposal, never as approved text." })
      : manifestRow("Vision", "No approved Vision", { absent: true }),
    manifestRow("Settings", "Orchestrator and card agent model and effort",
      { note: others.flatMap((key, index) => [index ? " " : null, h("code", {}, key)]).filter(Boolean) }),
    manifestRow("Memories", "Not included", { absent: true, class: "when-share" }),
    manifestRow("Memories", plural(contents.memories, "memory", "memories"), { absent: !contents.memories, class: "when-move" }));
}

/** Saves the pack the daemon writes; the name it gives the file. */
async function download(kind, fallback) {
  const response = await fetch(`${PACK}?kind=${kind}`);
  if (!response.ok) {
    const data = await response.json().catch(() => null);
    throw new Error(data?.error || `the daemon answered ${response.status}`);
  }
  const name = /filename="([^"]+)"/.exec(response.headers.get("Content-Disposition") ?? "")?.[1] ?? fallback;
  const url = URL.createObjectURL(await response.blob());
  const link = h("a", { href: url, download: name, hidden: true });
  document.body.append(link);
  link.click();
  link.remove();
  // Revoked later: some browsers start the download after click() returns.
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
  return name;
}

/** The import page: a chosen pack read part by part, and the one choice of how to take it in. */
export function mountImport(root) {
  let live = true;
  let latest = 0;
  const body = h("div");
  root.replaceChildren(h("div.page.import", {},
    h("a.back", { href: "#/profile" }, icon("back", 16), "Profile"),
    pageTitle("Import profile", null, "Preferences line by line, settings value by value. Memories are counted, Visions named, never shown as text. Nothing is written until you confirm."),
    body));

  async function choose() {
    const file = await pickPack();
    if (file && live) read(file);
  }

  async function read(file) {
    const request = ++latest;
    body.replaceChildren(h("div.import-parts", {}, packFile(file.name, null, "Reading…", choose)));
    try {
      const preview = await readPack(file);
      if (!live || request !== latest) return;
      body.replaceChildren(review(file, preview, { choose, again: () => read(file) }));
    } catch (err) {
      if (!live || request !== latest) return;
      body.replaceChildren(h("div.import-parts", {}, packFile(file.name, null, "Not imported", choose),
        h("p.problem", { role: "alert" }, ...quoted(`This file cannot be imported: ${err.message}`))));
    }
  }

  const file = chosen;
  chosen = null;
  if (file) read(file);
  else {
    body.replaceChildren(h("div.choose", {},
      h("p", {}, "Choose a pack exported by another Aeon. You will see what it would change before anything is written."),
      h("button.button", { type: "button", onclick: choose }, icon("file", 17), "Choose file…")));
  }
  return () => {
    live = false;
  };
}

function packFile(name, preview, status, choose) {
  return h("div.pack-file", {}, h("i", {}, icon("file", 18)),
    h("div", {}, h("span.name", {}, name, preview && kindTag(preview.kind)), h("small.muted", {}, status)),
    h("button.button", { type: "button", onclick: choose }, "Choose another"));
}

function review(file, preview, { choose, again }) {
  const status = preview.kind === "share"
    ? `${provenance(preview)}. A shared pack carries no memories.` : `${provenance(preview)}.`;
  return h("div.import-review", {},
    h("div.import-parts", {}, packFile(preview.name, preview, status, choose),
      ...documentParts(preview), visionPart(preview.visions), settingsPart(preview.settings),
      memoriesPart(preview.memories), h("section.part", {}, packNote(preview))),
    decision(file, preview, again));
}

function documentParts(preview) {
  const of = (part) => preview.parts.filter((each) => each.part === part);
  const sections = [];
  for (const part of of("global")) sections.push(h("section.part", {}, partHead("h2", "Global preferences", part), ...partBody(part)));
  const repos = of("repo");
  if (repos.length || preview.skipped.length) {
    sections.push(h("section.part", {}, h("div.part-head", {}, h("h2", {}, "Repository preferences")),
      ...repos.flatMap((part) => [partHead("h3", h("code", {}, part.repo), part), ...partBody(part)]),
      ...preview.skipped.flatMap((repo) => [
        h("div.part-head", {}, h("h3", {}, h("code", {}, repo)), h("small.muted", {}, "Skipped")),
        h("p", {}, "No repository is named ", h("code", {}, repo), " here, so what the pack holds for it is left out."),
      ])));
  }
  for (const part of of("cards")) sections.push(h("section.part", {}, partHead("h2", "Card preferences", part), ...partBody(part)));
  return sections;
}

function partHead(level, title, part) {
  return h("div.part-head", {}, h(level, {}, title),
    h("span.when-merge", {}, tally(part.merge, part.existed)), h("span.when-overwrite", {}, tally(part.overwrite, part.existed)));
}

function tally(outcome, existed) {
  if (outcome.problem) return h("small.muted", {}, "Left as it is");
  if (!outcome.changes) return h("small.muted", {}, existed ? "No change" : "Nothing to add");
  if (!outcome.added && !outcome.removed) return h("small.muted", {}, "Spacing only");
  return h("span.tally", {}, outcome.added > 0 && h("b", {}, `+${outcome.added}`), outcome.removed > 0 && h("span", {}, `−${outcome.removed}`));
}

function partBody(part) {
  const problems = part.merge.problem === part.overwrite.problem
    ? [part.merge.problem && h("p.problem", {}, ...quoted(part.merge.problem))]
    : [part.merge.problem && h("p.problem.when-merge", {}, ...quoted(part.merge.problem)),
      part.overwrite.problem && h("p.problem.when-overwrite", {}, ...quoted(part.overwrite.problem))];
  return [part.lines.length > 0 && changes(part.lines), ...problems].filter(Boolean);
}

/** The union of both texts; runs of unchanged lines fold away, so a long profile stays readable. */
export function changes(lines) {
  const near = new Array(lines.length).fill(false);
  lines.forEach((line, index) => {
    assert(TAGS.has(line.tag), `a line is ${[...TAGS].join(", ")}, not ${line.tag}`);
    if (line.tag === "same") return;
    for (let at = Math.max(0, index - CONTEXT); at <= Math.min(lines.length - 1, index + CONTEXT); at++) near[at] = true;
  });
  const box = h("div.changes");
  for (let index = 0; index < lines.length;) {
    let end = index;
    while (end < lines.length && !near[end]) end++;
    if (end - index > 2) box.append(fold(lines.slice(index, end)));
    else box.append(...lines.slice(index, Math.max(end, index + 1)).map(row));
    index = Math.max(end, index + 1);
  }
  return box;
}

function row(line) {
  return h(line.tag === "same" ? "div" : `div.${line.tag}`, {}, line.text);
}

function fold(hidden) {
  const button = h("button.fold", { type: "button", "aria-label": `Show ${plural(hidden.length, "unchanged line")}` },
    `⋯ ${plural(hidden.length, "unchanged line")}`);
  button.addEventListener("click", () => button.replaceWith(...hidden.map(row)));
  return button;
}

function visionPart(visions) {
  if (!visions.length) return null;
  const states = new Set(visions.map((vision) => vision.state));
  const label = states.has("proposed") ? "To your Inbox"
    : states.has("waiting") ? "Already in your Inbox" : "Already approved";
  return h("section.part", {}, h("div.part-head", {}, h("h2", {}, "Vision"), h("small.muted", {}, label)),
  ...visions.map((vision) => h("div.proposal", {}, h("i", {}, icon("inbox", 16)), h("div", {},
    h("h3", {}, "Vision for ", h("code", {}, vision.repo)),
    h("p", {}, VISION[vision.state])))));
}

function settingsPart(settings) {
  const changed = settings.filter((setting) => setting.changed).length;
  const problems = settings.filter((setting) => setting.problem);
  return h("section.part", {},
    h("div.part-head", {}, h("h2", {}, "Settings"), h("small.muted.when-merge", {}, "Yours kept"),
      changed ? h("span.tally.when-overwrite", {}, h("b", {}, `${changed} changed`)) : h("small.muted.when-overwrite", {}, "None changed")),
    h("div.settings-diff", {}, h("div", {}, h("span", {}, "Setting"), h("span", {}, "Yours"), h("span", {}, "In the pack")),
      settings.map((setting) => h("div", { "data-changed": setting.changed }, h("span", {}, setting.key),
        h("span.yours", {}, setting.yours), h("span.theirs", {}, setting.theirs ?? "—")))),
    problems.length > 0 && h("ul.notes-list", {}, problems.map((setting) =>
      h("li", {}, h("code", {}, setting.key), " stays as it is: ", ...quoted(setting.problem)))));
}

function memoriesPart(memories) {
  if (!memories) return null;
  const { in_pack: held, new: fresh, removed, invalid } = memories;
  const gone = removed === 1 ? "is" : "are";
  return h("section.part", {},
    h("div.part-head", {}, h("h2", {}, "Memories"),
      h("span.tally.when-merge", {}, h("b", {}, `+${fresh}`)),
      h("span.tally.when-overwrite", {}, h("b", {}, `+${fresh}`), removed > 0 && h("span", {}, `−${removed}`))),
    h("p", {}, fresh ? h("b", {}, plural(fresh, "new memory", "new memories")) : "Nothing new",
      ` of ${plural(held, "memory", "memories")} in the pack.`,
      h("span.when-merge", {}, " None of yours is removed."),
      h("span.when-overwrite", {}, removed ? ` ${removed} of yours that the pack does not hold ${gone} removed.` : " None of yours is removed.")),
    invalid.length > 0 && h("ul.notes-list", {}, invalid.map((reason) => h("li", {}, "Left out: ", ...quoted(reason)))));
}

/** What a pack can never do, in `lead` after the first sentence, and what this one held that
 *  was not read. */
export function packNote(preview, lead = ` ${NEVER[0].toUpperCase()}${NEVER.slice(1)} are not read from any pack.`) {
  const ignored = preview.ignored;
  const unread = preview.unread;
  const all = ignored.length === 2 ? "both were" : ignored.length > 2 ? "all were" : "it was";
  return h("p.pack-note", {}, icon("lock", 16), h("span", {},
    h("b", {}, "A pack carries preferences, never permissions."), lead,
    ignored.length > 0 && [" This file also held ", ...names(ignored), `: ${all} ignored.`],
    unread.length > 0 && [" It held files that are not part of a pack, which were not read: ", ...names(unread),
      preview.more_unread ? ` and ${preview.more_unread} more.` : "."]));
}

function decision(file, preview, again) {
  const radios = ["merge", "overwrite"].map((mode) =>
    h("input.plumb", { type: "radio", name: "import-mode", id: `mode-${mode}`, value: mode, checked: mode === "merge" }));
  const mode = () => radios.find((radio) => radio.checked).value;
  const sums = preview.sums;
  const idle = (which) => ["documents", "settings", "proposals", "memories_added", "memories_removed"]
    .every((key) => sums[which][key] === 0);
  const sum = (term, key) => {
    const [merge, overwrite] = [sums.merge[key], sums.overwrite[key]];
    return h("div", {}, h("dt", {}, term), h("dd", {}, merge === overwrite ? String(merge)
      : [h("span.when-merge", {}, String(merge)), h("span.when-overwrite", {}, String(overwrite))]));
  };
  const button = h("button.button.primary", { type: "button" },
    h("span.when-merge", {}, "Merge into my profile"), h("span.when-overwrite", {}, "Overwrite my profile"));
  const note = h("small.muted");
  const problem = h("div.problem", { role: "alert", hidden: true });
  const paint = () => {
    const nothing = idle(mode());
    button.disabled = nothing;
    note.textContent = nothing
      ? "Your profile already holds what this pack would bring this way."
      : "Your profile as it is now is kept, so you can undo this from Profile. Items, agents and chat are not touched.";
  };
  for (const radio of radios) radio.addEventListener("change", paint);
  button.addEventListener("click", async () => {
    button.disabled = true;
    problem.hidden = true;
    try {
      await importPack(file, mode(), preview.fingerprint);
      toast("Profile imported");
      window.location.hash = "#/profile";
    } catch (err) {
      problem.replaceChildren(h("p", {}, ...quoted(`Nothing was imported: ${err.message}`)),
        h("button.button", { type: "button", onclick: again }, icon("again", 16), "Read the pack again"));
      problem.hidden = false;
      paint();
    }
  });
  paint();
  return h("aside.import-decide", { "aria-label": "How to import" },
    h("div.segmented", { role: "radiogroup", "aria-label": "How to import" },
      h("label", {}, radios[0], "Merge"), h("label", {}, radios[1], "Overwrite")),
    h("p.when-merge", {}, h("b", {}, "Adds what is new"), " on top of your profile. Nothing of yours is removed or reworded, and your settings stay as they are."),
    h("p.when-overwrite", {}, h("b", {}, "Replaces each part"), " with the pack’s version, settings included. A part the pack does not hold stays as it is."),
    h("dl.sums", {},
      sum("Lines added", "added"), sum("Lines removed", "removed"), sum("Settings changed", "settings"),
      sum("Proposals to your Inbox", "proposals"), sum("Repositories skipped", "skipped"),
      preview.memories && sum("Memories added", "memories_added"),
      preview.memories && sum("Memories removed", "memories_removed")),
    button, note, problem);
}

/** After an import, the one way back: Undo import or Keep changes. Hidden when there is none. */
export function importBanner() {
  const element = h("div.advice.import-done", { role: "status", hidden: true });
  let live = true;
  let latest = 0;

  async function update() {
    const request = ++latest;
    try {
      const { restore } = await get(IMPORT);
      if (live && request === latest) paint(restore);
    } catch (err) {
      if (!live || request !== latest) return;
      element.replaceChildren(h("p", {}, ...quoted(`Could not check for an import to undo: ${err.message}`)),
        h("button.button", { type: "button", onclick: update }, "Retry"));
      element.hidden = false;
    }
  }

  function paint(restore, conflicts = []) {
    element.hidden = !restore;
    if (!restore) return element.replaceChildren();
    const undo = h("button.button", { type: "button" }, icon("again", 16), conflicts.length ? "Undo anyway" : "Undo import");
    const keep = h("button.button.quiet", { type: "button" }, "Keep changes");
    const act = async (work) => {
      undo.disabled = keep.disabled = true;
      try {
        await work();
      } finally {
        undo.disabled = keep.disabled = false;
      }
    };
    undo.addEventListener("click", () => act(async () => {
      try {
        const result = await post(`${IMPORT}/undo`, { force: conflicts.length > 0 });
        if (!result.undone) return paint(restore, result.conflicts);
        toast(`Import undone. Your profile is as it was at ${clock(result.at)}.`);
        await update();
      } catch (err) {
        toast(`The import was not undone: ${err.message}`, "error");
      }
      return undefined;
    }));
    keep.addEventListener("click", () => act(async () => {
      try {
        await del(IMPORT);
        await update();
      } catch (err) {
        toast(`Could not keep the import: ${err.message}`, "error");
      }
    }));
    const verb = restore.mode === "overwrite" ? "Overwritten from" : "Merged";
    element.replaceChildren(h("p", {}, h("b", {}, `${verb} ${restore.name}`), h("time", {}, clock(restore.at)), h("br"),
      ...summary(restore),
      conflicts.length > 0 && [h("br"), h("b", {}, "Changed since the import."),
        " Undoing puts back the profile as it was before it, so these go too:",
        h("ul.conflicts", {}, conflicts.map((conflict) => h("li", {}, ...quoted(conflict))))]),
    h("div.inline", {}, undo, keep));
    return undefined;
  }

  update();
  return { element, update, stop: () => { live = false; } };
}

function summary({ mode, sums, proposals }) {
  const said = [];
  if (sums.added || sums.removed) {
    const lines = [sums.added && `${plural(sums.added, "line")} added`, sums.removed && `${sums.removed} removed`].filter(Boolean);
    said.push(`${lines.join(", ")} across ${plural(sums.documents, "document")}`);
  } else said.push("no lines changed");
  if (mode === "overwrite") said.push(sums.settings ? `${plural(sums.settings, "setting")} changed` : "settings unchanged");
  else said.push("settings kept");
  if (sums.memories_added) said.push(`${plural(sums.memories_added, "memory", "memories")} added`);
  if (sums.memories_removed) said.push(`${plural(sums.memories_removed, "memory", "memories")} removed`);
  const sentence = said.join(", ");
  const vision = proposals.length === 0 ? []
    : proposals.length === 1 ? [" A Vision proposal for ", h("code", {}, proposals[0]), " is in your Inbox."]
      : [" Vision proposals for ", ...names(proposals), " are in your Inbox."];
  return [`${sentence[0].toUpperCase()}${sentence.slice(1)}.`, ...vision];
}
