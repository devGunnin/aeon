// What setup holds before anything is saved: the two agents' settings and the two texts the
// operator may keep, the global profile and the card preferences. Each text starts from a
// few lines that suit most people and is shown as a list, one preference a line, so what is
// reviewed is exactly what gets saved, and text that was there before stays as written.

import { assert } from "./dom.js";

export const STEPS = ["accounts", "start", "orchestrator", "voice", "inbox", "profile", "review"];
export const STEP_NAMES = ["Accounts", "Starting point", "Orchestrator", "Voice", "Inbox", "Profile", "Review"];
/** Each step's index by its name. */
export const STEP = Object.freeze(Object.fromEntries(STEPS.map((name, index) => [name, index])));
export const ENGINE_NAMES = { "claude-code": "Claude Code", codex: "Codex", agy: "agy" };
export const AGENT_KEYS = [
  "orchestrator_engine", "orchestrator_model", "orchestrator_effort",
  "card_engine", "card_model", "card_effort",
];

/** Lines for the card preferences: the first four are where a new home starts, the rest are
 *  offered beside them. `id` names what the line shapes in the example on the page, and `cue`
 *  is how a line in other words is seen to ask for the same. */
export const CARD_LINES = [
  { id: "lead", label: "Decision first", cue: /\bdecision|\brecommend/i, starts: true, line: "Lead with the decision I need to make and the option you recommend." },
  { id: "plain", label: "Plain language", cue: /\bplain[- ](?:language|words|english)|\bsimpl|\bnon-?technical|\bnot technical|\beveryday/i, starts: true, line: "Explain it in plain language, as if I have not read the code." },
  { id: "risk", label: "Risks", cue: /\brisk|\bgo wrong|\bundo\b|\bdownside|\btrade-?off/i, starts: true, line: "Say what could go wrong with each option and how hard it is to undo." },
  { id: "evidence", label: "Evidence", cue: /\bevidence|\bscreenshot|\bbefore and after|\btest results|\bchart|\bdiagram|\bvisual/i, starts: true, line: "Show evidence I can check: test results, a screenshot or a before and after." },
  { id: "short", label: "Shorter cards", cue: /\bshort|\bbrief|\bconcise/i, line: "Keep cards short. I will ask when I want more." },
  { id: "technical", label: "Technical detail", cue: /\btechnical|\bfiles? (?:changed|touched)|\bcommands? run|\btest output|\bdiffs?\b/i, line: "Include the technical detail: files changed, commands run and test output." },
  { id: "table", label: "Compare in a table", cue: /\btable/i, line: "Compare the options in a table when there are more than two." },
];
/** The same for the global profile. */
export const PROFILE_LINES = [
  { id: "result", label: "Result first", cue: /\bresult|\boutcome|\bbottom line|\bconclusion/i, starts: true, line: "Lead with the result, then say what you need from me." },
  { id: "plain", label: "Short and plain", cue: /\bplain[- ](?:language|words|english)|\bsimpl|\bshort|\bbrief|\bconcise|\bnon-?technical/i, starts: true, line: "Keep replies short and in plain language." },
  { id: "honest", label: "Honest about problems", cue: /\bfailed|\bskipped|\buncertain|\bhonest|\bwent wrong/i, starts: true, line: "Tell me plainly when something failed, was skipped or is uncertain." },
  { id: "bullets", label: "Bullet points", cue: /\bbullet/i, line: "Use bullet points when listing more than two things." },
  { id: "terms", label: "Explain terms", cue: /\bterms?\b|\bexplain (?:as|things|each|every)|\bbeginner|\bnew to\b|\blearning\b/i, line: "Explain technical terms the first time you use them." },
  { id: "direct", label: "No filler", cue: /\bdirect|\bfiller|\bpraise/i, line: "Be direct. Skip praise and filler." },
  { id: "recommend", label: "Recommend one", cue: /\brecommend|\badvise\b|\bpick one/i, line: "When there are options, recommend one and say why." },
];
export const KNOWN_LINES = { cards: CARD_LINES, profile: PROFILE_LINES };
export const MAX_LINES = 8;
export const LINE_CHARS = 240;

/** Where each kind of change is made, to lead the operator to it. */
const STEP_OF = { orchestrator: STEP.orchestrator, card: STEP.inbox, profile: STEP.profile };

const STRUCTURE = /^\s*(?:[-*+]\s|\d+[.)]\s|#|>|\||```)/;
const LIST = /^\s*[-*+]\s+/;
/** What the assistant may not write, and so is not sent a line with. */
const MARKUP = /[`<>[\]{}|\\#*~^=]|:\/\//;

export const normalize = (text) => text.replace(/\r\n?/g, "\n");

/** `text` with `sentence` in it once: as the next item of a closing list, as the next line
 *  where each line is a preference, after the last sentence of a paragraph, else as a
 *  paragraph of its own. */
export function withSentence(text, sentence) {
  assert(sentence.trim() === sentence && sentence !== "", "a sentence to add is trimmed text");
  if (text.includes(sentence)) return text;
  const body = text.trimEnd();
  if (!body) return sentence;
  const last = body.slice(body.lastIndexOf("\n") + 1);
  if (STRUCTURE.test(sentence)) return `${body}\n${sentence}`;
  const item = last.match(LIST)?.[0];
  if (item) return `${body}\n${item}${sentence}`;
  if (STRUCTURE.test(last) || !/[.!?…]$/.test(last)) return `${body}\n\n${sentence}`;
  const above = body.slice(0, Math.max(0, body.lastIndexOf("\n")));
  const stacked = above !== "" && !above.endsWith("\n") && !/[.!?…]\s+\S/.test(last);
  return `${body}${stacked ? "\n" : " "}${sentence}`;
}

/** `text` without `sentence`, and without the list item or line it stood alone in. */
export function withoutSentence(text, sentence) {
  if (!text.includes(sentence)) return text;
  const lines = text.split("\n").flatMap((line) => {
    if (!line.includes(sentence)) return [line];
    const item = line.match(LIST)?.[0] ?? line.match(/^\s*/)[0];
    const rest = line.slice(item.length).split(sentence).join(" ").replace(/ {2,}/g, " ").trim();
    return rest ? [item + rest] : [];
  });
  return lines.join("\n").replace(/\n{3,}/g, "\n\n").replace(/^\n+/, "").trimEnd();
}

/** The lines a new home starts from, as one text. */
export const starting = (part) => KNOWN_LINES[part].filter((known) => known.starts).map((known) => known.line).join("\n");

/** The lines of a text that reads as a list, one preference a line, or `null`: a text with
 *  Markdown in it, or with more lines than a list holds, is edited as text. */
export function linesOf(text) {
  const lines = normalize(text).split("\n").map((line) => line.trim()).filter(Boolean);
  const fits = (line) => !STRUCTURE.test(line) && [...line].length <= LINE_CHARS;
  return lines.length <= MAX_LINES && lines.every(fits) ? lines : null;
}

/** Whether `text` holds the line a known preference stands for. */
export const holds = (text, known) => normalize(text).split("\n").some((line) => line.trim() === known.line);

const NEGATION = /\b(?:no|not|never|don[’']t|avoid|without|non|less|fewer)\b/i;

/** Whether `text` asks for what a known preference does, in its words or in others: one of
 *  its lines says so, and not after a "no" in the same sentence. Only the example on the
 *  page goes by this; what is saved is the text. */
export function asks(text, known) {
  return holds(text, known) || normalize(text).split("\n").some((line) => {
    const found = known.cue.exec(line);
    if (!found) return false;
    const sentence = line.slice(0, found.index).split(/[.!?;:]/).at(-1);
    return !NEGATION.test(sentence);
  });
}

/** `text` with one more line. Lines that had a blank one between them keep that. */
export function withLine(text, line) {
  const added = line.replace(/\s+/g, " ").trim();
  const body = normalize(text).trimEnd();
  if (!added || body.split("\n").some((had) => had.trim() === added)) return text;
  if (!body) return added;
  return `${body}${/\n[ \t]*\n/.test(body) ? "\n\n" : "\n"}${added}`;
}

/** `text` with its line number `index` (blank lines do not count) reading `line`, or gone
 *  when that is empty. Every other line stays as it was written. */
export function withLineAt(text, index, line) {
  const wanted = line.replace(/\s+/g, " ").trim();
  let at = -1;
  const lines = normalize(text).split("\n").flatMap((had) => {
    if (had.trim() === "") return [had];
    at += 1;
    if (at !== index) return [had];
    return wanted ? [had.match(/^\s*/)[0] + wanted] : [];
  });
  return lines.join("\n").replace(/\n{3,}/g, "\n\n").replace(/^\n+/, "").trimEnd();
}

/** A text's lines as the assistant may read them: `null` where the text is not a list, or
 *  holds a line of a kind the assistant cannot write back. */
function sendable(text) {
  const lines = linesOf(text);
  return lines && lines.every((line) => !MARKUP.test(line) && !/\p{Cc}/u.test(line)) ? lines : null;
}

/** The page's fields as the assistant reads them. */
export function fields(draft) {
  return {
    orchestrator_engine: draft.orchestrator_engine,
    orchestrator_model: draft.orchestrator_model,
    orchestrator_effort: draft.orchestrator_effort,
    card_lines: sendable(draft.cards),
    profile_lines: sendable(draft.profile),
  };
}

const FIELD_NAMES = {
  orchestrator_engine: "Engine", orchestrator_model: "Model", orchestrator_effort: "Thinking level",
  card_lines: "Card preferences", card_add: "Card preferences",
  profile_lines: "Profile", profile_add: "Profile",
};

/** The draft with the assistant's changes in it, what changed by name, and the step to look at. */
export function applied(draft, patch) {
  const next = { ...draft };
  const names = [];
  let step = null;
  for (const [key, value] of Object.entries(patch)) {
    assert(Object.hasOwn(FIELD_NAMES, key), `the assistant changed an unknown field ${key}`);
    const part = key.startsWith("card_") ? "cards" : "profile";
    if (key.startsWith("orchestrator_")) next[key] = value;
    else if (key.endsWith("_lines")) {
      assert(Array.isArray(value) && value.every((line) => typeof line === "string"), `${key} is a list of lines`);
      next[part] = value.join("\n");
    } else {
      assert(typeof value === "string" && value.trim() !== "", `${key} is a sentence`);
      // A text with a shape of its own takes the sentence as that shape does: a list gets an item.
      next[part] = linesOf(next[part]) ? withLine(next[part], value) : withSentence(next[part], value.trim());
    }
    if (!names.includes(FIELD_NAMES[key])) names.push(FIELD_NAMES[key]);
    step ??= STEP_OF[key.split("_")[0]];
  }
  return { draft: next, names, step };
}

/** A text as the pieces a change is made of: its sentences, and its lines of Markdown whole. */
function pieces(text) {
  return normalize(text).split("\n").flatMap((line) => {
    const words = line.trim();
    if (!words) return [];
    return STRUCTURE.test(line) ? [words] : words.split(/(?<=[.!?…])\s+/);
  });
}

/** What the operator did to `base`, done again to `theirs`: a text that changed under setup
 *  keeps its new words, loses what was taken out and gains what was added. */
export function rebased(base, mine, theirs) {
  const had = new Set(pieces(base));
  const have = new Set(pieces(mine));
  let text = normalize(theirs);
  for (const piece of had) if (!have.has(piece)) text = withoutSentence(text, piece);
  for (const piece of have) if (!had.has(piece)) text = withSentence(text, piece);
  return text;
}

/** The lines of `now` without what took the list `before` to the list `after`: a line that
 *  was put in is taken out where it still stands, a line that was taken out is back in its
 *  place, and every line changed or added since stays. */
function linesWithout(now, before, after) {
  const lines = now.filter((line) => before.includes(line) || !after.includes(line));
  let top = 0;
  before.forEach((line, index) => {
    if (after.includes(line) || lines.includes(line)) return;
    // After the nearest line above it that is still there; else among the first.
    const above = before.slice(0, index).findLast((had) => lines.includes(had));
    const at = above === undefined ? top : lines.indexOf(above) + 1;
    if (above === undefined) top += 1;
    lines.splice(at, 0, line);
  });
  return lines.join("\n");
}

/** `now` without the one change that took `before` to `after`. What the operator changed
 *  since stays: an agent's settings go back only while they are still the ones that change
 *  made, and a text loses and regains only the words that change put in and took out. */
export function reverted(now, before, after) {
  const next = { ...now };
  for (const role of ["orchestrator", "card"]) {
    const chosen = AGENT_KEYS.filter((key) => key.startsWith(`${role}_`) && before[key] !== after[key]);
    if (chosen.every((key) => now[key] === after[key])) for (const key of chosen) next[key] = before[key];
  }
  for (const part of ["cards", "profile"]) {
    if (before[part] === after[part]) continue;
    const lists = [now[part], before[part], after[part]].map(linesOf);
    if (now[part] === after[part]) next[part] = before[part];
    else if (lists.every(Boolean)) next[part] = linesWithout(...lists);
    else next[part] = rebased(after[part], before[part], now[part]);
  }
  return next;
}

/** The agent settings that differ between two sets of them. */
export function changedSettings(from, to) {
  return Object.fromEntries(AGENT_KEYS.filter((key) => from[key] !== to[key]).map((key) => [key, to[key]]));
}

export const agentLabel = (settings, role) =>
  `${ENGINE_NAMES[settings[`${role}_engine`]] ?? settings[`${role}_engine`]} · ${settings[`${role}_model`] || "Choose a model"} · ${settings[`${role}_effort`]}`;

/** Lines of `to` against `from`, as `{ text, kind }` with kind `add`, `remove` or `same`. */
export function lineChanges(from, to) {
  const [a, b] = [normalize(from).split("\n"), normalize(to).split("\n")];
  const reach = Array.from({ length: a.length + 1 }, () => new Array(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      reach[i][j] = a[i] === b[j] ? reach[i + 1][j + 1] + 1 : Math.max(reach[i + 1][j], reach[i][j + 1]);
    }
  }
  const lines = [];
  let [i, j] = [0, 0];
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      lines.push({ text: a[i], kind: "same" });
      i += 1;
      j += 1;
    } else if (i < a.length && (j === b.length || reach[i + 1][j] >= reach[i][j + 1])) {
      lines.push({ text: a[i], kind: "remove" });
      i += 1;
    } else {
      lines.push({ text: b[j], kind: "add" });
      j += 1;
    }
  }
  return lines;
}
