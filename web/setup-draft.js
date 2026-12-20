// What setup holds before anything is saved: the two agents' settings and the two texts the
// operator may keep, the global profile and the card preferences. Every choice on the page is
// a sentence in one of those texts, so what is reviewed is exactly what gets saved, and text
// that was there before stays as it was written.

import { assert } from "./dom.js";

export const STEPS = ["accounts", "orchestrator", "voice", "inbox", "profile", "review"];
export const STEP_NAMES = ["Accounts", "Orchestrator", "Voice", "Inbox", "Profile", "Review"];
export const ENGINE_NAMES = { "claude-code": "Claude Code", codex: "Codex", agy: "agy" };
export const AGENT_KEYS = [
  "orchestrator_engine", "orchestrator_model", "orchestrator_effort",
  "card_engine", "card_model", "card_effort",
];

export const CARD_STYLES = {
  high_level: "Lead with the decision and a plain-language recommendation.",
  technical: "Include implementation details and test evidence.",
};

/** The switches of the page, each the sentence it puts into a text, and which text. */
export const SWITCHES = {
  card_visual: "Add a visual when it clarifies the choice.",
  card_pros_cons: "Show the pros and cons of each option.",
  card_before_after: "Show what changes from before to after.",
  profile_concise: "Keep replies concise.",
  profile_bullets: "Use bullet points.",
  profile_plain: "Use plain language.",
  profile_result_first: "Lead with the result.",
};
export const textOf = (key) => (key.startsWith("card_") ? "cards" : "profile");

/** Where each kind of change is made, to lead the operator to it. */
const STEP_OF = { orchestrator: 1, card: 3, profile: 4 };

const STRUCTURE = /^\s*(?:[-*+]\s|\d+[.)]\s|#|>|\||```)/;
const LIST = /^\s*[-*+]\s+/;
const NAME = /Call me ([\p{L}\p{N}][\p{L}\p{N} '’-]{0,39})\./u;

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

export function nameIn(text) {
  return text.match(NAME)?.[1].trim() ?? "";
}

/** The profile calling the operator `name`, or nothing when it is empty. */
export function withName(text, name) {
  const wanted = name.trim().replace(/\.+$/, "");
  const found = text.match(NAME)?.[0];
  if (!found) return wanted ? withSentence(text, `Call me ${wanted}.`) : text;
  return wanted ? text.replace(found, `Call me ${wanted}.`) : withoutSentence(text, found);
}

export function styleOf(text) {
  if (text.includes(CARD_STYLES.technical)) return "technical";
  return text.includes(CARD_STYLES.high_level) ? "high_level" : null;
}

/** The card preferences asking for one style, first where they are plain sentences. */
export function withStyle(text, style) {
  assert(Object.hasOwn(CARD_STYLES, style), `cards have no style ${style}`);
  const other = style === "technical" ? CARD_STYLES.high_level : CARD_STYLES.technical;
  const sentence = CARD_STYLES[style];
  if (text.includes(other) && !text.includes(sentence)) return text.replace(other, sentence);
  const rest = withoutSentence(text, other);
  if (rest.includes(sentence)) return rest;
  const plain = rest.trim() !== "" && !rest.includes("\n") && !STRUCTURE.test(rest) && /[.!?…]$/.test(rest.trim());
  return plain ? `${sentence} ${rest.trim()}` : withSentence(rest, sentence);
}

export function withSwitch(draft, key, on) {
  assert(Object.hasOwn(SWITCHES, key), `the page has no switch ${key}`);
  const part = textOf(key);
  const change = on ? withSentence : withoutSentence;
  return { ...draft, [part]: change(draft[part], SWITCHES[key]) };
}

/** The page's fields as the assistant reads them: choices only, never the texts. */
export function fields(draft) {
  const form = {
    orchestrator_engine: draft.orchestrator_engine,
    orchestrator_model: draft.orchestrator_model,
    orchestrator_effort: draft.orchestrator_effort,
    card_style: styleOf(draft.cards),
    profile_name: nameIn(draft.profile),
  };
  for (const [key, sentence] of Object.entries(SWITCHES)) form[key] = draft[textOf(key)].includes(sentence);
  return form;
}

const FIELD_NAMES = {
  orchestrator_engine: "Engine", orchestrator_model: "Model", orchestrator_effort: "Thinking level",
  card_style: "Card style", card_visual: "Visual", card_pros_cons: "Pros and cons",
  card_before_after: "Before and after", card_add: "Card preferences",
  profile_concise: "Concise", profile_bullets: "Bullet points", profile_plain: "Plain language",
  profile_result_first: "Result first", profile_name: "Name", profile_add: "Profile",
};

/** The draft with the assistant's changes in it, what changed by name, and the step to look at. */
export function applied(draft, patch) {
  let next = { ...draft };
  const names = [];
  let step = null;
  for (const [key, value] of Object.entries(patch)) {
    assert(Object.hasOwn(FIELD_NAMES, key), `the assistant changed an unknown field ${key}`);
    if (key.startsWith("orchestrator_")) next[key] = value;
    else if (key === "card_style") next.cards = withStyle(next.cards, value);
    else if (key === "card_add") next.cards = withSentence(next.cards, value);
    else if (key === "profile_add") next.profile = withSentence(next.profile, value);
    else if (key === "profile_name") next.profile = withName(next.profile, value);
    else next = withSwitch(next, key, value);
    names.push(FIELD_NAMES[key]);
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
