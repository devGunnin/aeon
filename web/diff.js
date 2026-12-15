// A patch, file by file. Used for an item's diff, for published diffs and for a card's evidence.

import { h, icon } from "./dom.js";

/** Lines that are added, and laid out, in one go. */
const PART_LINES = 400;

/** Characters that turn text around, so that a line reads as what it is not. */
const TURNING = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;
const shown = (text) => text.replace(TURNING, (char) => `⟨U+${char.codePointAt(0).toString(16).toUpperCase()}⟩`);

/** The files of a patch, each with its lines and the number of its first line in the patch. */
export function patchFiles(patch) {
  const files = [];
  let file;
  let inHunk = false;
  patch.replace(/\n$/, "").split("\n").forEach((raw, index) => {
    const text = shown(raw);
    const named = text.startsWith("diff --git ");
    if (named || !file) {
      inHunk = false;
      file = { name: named ? text.slice(11) : "Changes", start: index + 1, lines: [] };
      files.push(file);
    }
    if (!inHunk && (text.startsWith("--- a/") || text.startsWith("+++ b/"))) file.name = text.slice(6);
    const opens = text.startsWith("@@");
    if (opens) inHunk = true;
    const change = inHunk && text.startsWith("+") ? "add" : inHunk && text.startsWith("-") ? "remove" : "context";
    file.lines.push({ text, kind: change, opens });
  });
  return files;
}

export function patchLine({ text, kind }) {
  return h(`div.${kind}`, {}, text);
}

/** Adds `patch` to `host` in steps, for the caller to take one at a time. */
export function* addDiff(host, patch) {
  let added = 0;
  for (const { name, lines } of patchFiles(patch)) {
    const section = h("section.diff", {}, h("header", {}, icon("branch", 16), h("span", {}, name)));
    host.append(section);
    for (let from = 0; from < lines.length; from += PART_LINES) {
      const part = lines.slice(from, from + PART_LINES);
      const block = h("div.changes", {}, part.map(patchLine));
      // Tells the style sheet how high they are before they are laid out.
      block.style.setProperty("--lines", part.length);
      section.append(block);
      added += part.length;
      if (added >= PART_LINES) {
        added = 0;
        yield;
      }
    }
  }
}

export function diffFiles(patch) {
  const files = document.createDocumentFragment();
  Array.from(addDiff(files, patch));
  return files;
}
