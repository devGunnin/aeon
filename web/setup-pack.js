// Setup's starting point: a new profile, or one from a pack. A pack seeds the draft's two texts
// and, where it was made on the same engine, each agent's model and effort. The rest of what it
// brings is shown here and at Review, and saved there with the rest.

import { assert, h, icon } from "./dom.js";
import { kindTag, manifestRow, packNote, provenance, quoted } from "./packs.js";
import { ENGINE_NAMES, STEP, linesOf, normalize } from "./setup-draft.js";

const ROLES = ["orchestrator", "card"];
const ROLE_SETTING = /^(?:orchestrator|card)_(?:model|effort)$/;

const plural = (count, one, many = `${one}s`) => `${count} ${count === 1 ? one : many}`;
const code = (text) => h("code", {}, text);
const engineName = (id) => ENGINE_NAMES[id] ?? id;

function series(parts) {
  return parts.flatMap((part, index) => [index === 0 ? null : index === parts.length - 1 ? " and " : ", ", part]).filter(Boolean);
}

/** What a pack holds for `role`'s model and effort, and whether the draft takes it: only on the
 *  engine the pack chose them for, and only values this machine accepts. */
export function roleSeed(preview, draft, role) {
  assert(ROLES.includes(role), `an agent role, not ${role}`);
  const rows = ["model", "effort"].map((what) => preview.settings.find((setting) => setting.key === `${role}_${what}`));
  const values = Object.fromEntries(rows.filter((row) => row?.theirs).map((row) => [row.key, row.theirs]));
  if (Object.keys(values).length === 0) return { values, taken: false, why: null };
  const engine = preview.engines?.[role];
  if (engine !== draft[`${role}_engine`]) {
    const why = engine ? `chosen for ${engineName(engine)}; this setup uses ${engineName(draft[`${role}_engine`])}` : "the pack does not say which engine it was chosen for";
    return { values, taken: false, why };
  }
  const problem = rows.find((row) => row?.theirs && row.problem)?.problem ?? null;
  return { values, taken: problem === null, why: problem };
}

/** `draft` as the pack starts it: its texts, and each agent the pack may choose for. */
export function seeded(draft, preview) {
  const next = { ...draft };
  for (const [part, seed] of [["profile", preview.seed.global], ["cards", preview.seed.cards]]) {
    if (typeof seed === "string") next[part] = normalize(seed);
  }
  for (const role of ROLES) {
    const seed = roleSeed(preview, draft, role);
    if (seed.taken) Object.assign(next, seed.values);
  }
  return next;
}

/** The settings the pack sets at Review: its taste, not the agents, which are in the draft. */
const tasteChanges = (preview) => preview.settings.filter((setting) => setting.changed && !ROLE_SETTING.test(setting.key));
const repoParts = (preview) => preview.parts.filter((part) => part.part === "repo");
const proposals = (preview) => preview.visions.filter((vision) => vision.state === "proposed");

function preferences(text) {
  const lines = linesOf(text) ?? normalize(text).split("\n").filter((line) => line.trim());
  return plural(lines.length, "preference");
}

/** "What it brings": each part, and the step it opens in. */
function brings(preview, draft, go) {
  const step = (name) => h("button.ref", { type: "button", onclick: () => go(STEP[name]) }, `Step ${STEP[name] + 1}`);
  const rows = [];
  const orchestrator = roleSeed(preview, draft, "orchestrator");
  const said = (seed, role) => [seed.values[`${role}_model`], seed.values[`${role}_effort`]].filter(Boolean).join(" · ");
  rows.push(Object.keys(orchestrator.values).length === 0
    ? manifestRow("Orchestrator", "Not in this pack", { absent: true })
    : manifestRow("Orchestrator", said(orchestrator, "orchestrator"), {
      note: orchestrator.taken ? null : quoted(`Not used: ${orchestrator.why}.`), where: step("orchestrator"),
    }));
  const card = roleSeed(preview, draft, "card");
  const cardNote = Object.keys(card.values).length === 0 ? null
    : card.taken ? `Written by the card agent on ${said(card, "card")}` : quoted(`Its card agent is not used: ${card.why}.`);
  rows.push(typeof preview.seed.cards === "string"
    ? manifestRow("Inbox cards", preferences(preview.seed.cards), { note: cardNote, where: step("inbox") })
    : manifestRow("Inbox cards", "Not in this pack", { absent: true, note: cardNote }));
  rows.push(typeof preview.seed.global === "string"
    ? manifestRow("Profile", preferences(preview.seed.global), { where: step("profile") })
    : manifestRow("Profile", "Not in this pack", { absent: true }));

  const documents = repoParts(preview).map((part) => part.repo);
  const visions = preview.visions.map((vision) => vision.repo);
  const repos = [...new Set([...documents, ...visions])].sort();
  const skipped = preview.skipped;
  const states = new Set(preview.visions.map((vision) => vision.state));
  const repoNote = [
    states.has("proposed") && (preview.visions.length === 1 ? "The Vision arrives in your Inbox as a proposal." : "Each new Vision arrives in your Inbox as a proposal."),
    !states.has("proposed") && states.has("waiting") && "The same Vision proposal is already in your Inbox.",
    !states.has("proposed") && !states.has("waiting") && states.has("approved") && "The Vision is the one you approved.",
    skipped.length > 0 && [" ", ...series(skipped.map(code)), ` ${skipped.length === 1 ? "is" : "are"} skipped: no repository has that name here.`],
  ].filter(Boolean).flat();
  const what = (repo) => (documents.includes(repo) && visions.includes(repo) ? "Preferences and Vision"
    : documents.includes(repo) ? "Preferences" : "Vision");
  const kinds = new Set(repos.map(what));
  rows.push(repos.length > 0
    ? manifestRow("Repositories", kinds.size === 1 ? [`${[...kinds][0]} for `, ...series(repos.map(code))]
      : series(repos.map((repo) => [`${what(repo)} for `, code(repo)])).flat(), { note: repoNote.length ? repoNote : null, where: step("review") })
    : manifestRow("Repositories", skipped.length ? "None for the repositories here" : "Not in this pack", { absent: true, note: repoNote.length ? repoNote : null }));

  const taste = preview.settings.filter((setting) => setting.theirs !== null && !ROLE_SETTING.test(setting.key));
  rows.push(taste.length > 0
    ? manifestRow("Settings", taste.flatMap((setting, index) => [index ? " " : null, code(setting.key)]).filter(Boolean), { where: step("review") })
    : manifestRow("Settings", "Not in this pack", { absent: true }));

  const memories = preview.memories;
  const fresh = !memories ? null : memories.new === memories.in_pack ? "Only a migration pack carries them."
    : memories.new === 0 ? "You have all of them already."
    : `${memories.new} of them ${memories.new === 1 ? "is" : "are"} new here.`;
  rows.push(memories
    ? manifestRow("Memories", plural(memories.in_pack, "memory", "memories"), {
      note: fresh,
      where: step("review"),
    })
    : manifestRow("Memories", "None", { absent: true, note: "A shared pack carries no memories." }));
  return h("dl.manifest", {}, rows);
}

/**
 * The starting point step. `pack` is `{ name, preview }` or null, `reading` the name of a file
 * being read, `problem` why the last one could not be. `choose()` asks for a pack, `remove()`
 * drops it and `go(index)` opens a step; `dos` is the step's advice.
 */
export function startStep({ pack, reading, problem, draft, choose, remove, go, dos }) {
  const picked = pack !== null;
  const radio = (checked, onchange) => h("input", { type: "radio", name: "setup-start", checked, dataset: { key: checked ? "start-on" : "start-off" }, onchange });
  const fresh = h("label.choice", {}, radio(!picked, remove), h("i"),
    h("div", {}, h("h3", {}, "Build a new profile"), h("p", {}, "Start from a few lines that suit most people, then make them yours.")));
  const file = picked && h("div.pack-file", {}, h("div", {},
    h("span.name", {}, pack.name, kindTag(pack.preview.kind)), h("small.muted", {}, provenance(pack.preview))));
  const imported = h("label.choice", {}, radio(picked, choose), h("i"),
    h("div", {}, h("h3", {}, "Import a profile"),
      file || h("p", {}, reading ? `Reading ${reading}…` : "Start from a pack exported by another Aeon, then make it yours.")),
    picked
      ? h("button.button", { type: "button", dataset: { key: "start-remove" }, onclick: remove }, "Remove")
      : h("button.button", { type: "button", disabled: Boolean(reading), dataset: { key: "start-choose" }, onclick: choose }, icon("file", 17), "Choose file…"));
  const lead = " It cannot sign you in, let anyone merge, raise a limit or add an origin. Repository paths, items, chat and spend stay on the machine they came from.";
  return [
    h("h1", { tabindex: "-1" }, "Where do you want to start?"),
    h("p.intro", {}, "Your profile tells Aeon how to work with you. Build one in the next steps, or bring one you already have and shape it from there."),
    h("div.choices", { role: "radiogroup", "aria-label": "Starting point" }, fresh, imported),
    problem && h("p.problem", { role: "alert" }, ...quoted(`This file cannot be imported: ${problem}`)),
    picked && h("div.between.heading", {}, h("h3", {}, "What it brings"), h("small", {}, "Each part opens in its step, for you to change")),
    picked && brings(pack.preview, draft, go),
    picked && packNote(pack.preview, lead),
    !picked && h("p.row.hint", {}, icon("info", 16), h("span", {}, "Either way, nothing is saved until you review it in the last step.")),
    dos,
  ];
}

/** Review's account of the starting point: what saving writes from the pack, word for word
 *  where it adds lines. The two texts and the agents are in their own rows. */
export function packReview(pack) {
  if (!pack) return [h("p", {}, "A new profile")];
  const { preview } = pack;
  const lines = [h("p", {}, "From ", h("span.mono", {}, pack.name))];
  for (const part of repoParts(preview)) {
    const added = part.lines.filter((line) => line.tag === "add");
    if (!part.merge.changes || added.length === 0) continue;
    lines.push(h("p.muted", {}, "Added to the preferences for ", code(part.repo)),
      h("div.changes", {}, added.map((line) => h("div.add", {}, h("span.sr", {}, "Added: "), line.text || " "))));
  }
  const taste = tasteChanges(preview);
  if (taste.length > 0) {
    lines.push(h("p", {}, "Sets ", ...series(taste.map((setting) => [code(setting.key), ` to ${setting.theirs}`])), "."));
  }
  for (const vision of proposals(preview)) lines.push(h("p", {}, "A proposal for the Vision of ", code(vision.repo), " to your Inbox."));
  if (preview.memories?.new) lines.push(h("p", {}, `Adds ${plural(preview.memories.new, "memory", "memories")}.`));
  if (preview.skipped.length > 0) {
    lines.push(h("p.muted", {}, ...series(preview.skipped.map(code)), ` ${preview.skipped.length === 1 ? "is" : "are"} skipped: no repository has that name here.`));
  }
  return lines;
}
