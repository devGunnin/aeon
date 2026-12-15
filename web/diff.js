// A patch, file by file. Used for an item's diff and for published diffs.

import { h, icon } from "./dom.js";

/** Lines that are added, and laid out, in one go. */
const PART_LINES = 400;

/** Adds `patch` to `host` in steps, for the caller to take one at a time. */
export function* addDiff(host, patch) {
  let lines;
  let header;
  let inHunk = false;
  let count = 0;
  // Tells the style sheet how high they are before they are laid out.
  const close = () => lines?.style.setProperty("--lines", lines.childElementCount);
  for (const line of patch.replace(/\n$/, "").split("\n")) {
    const file = line.startsWith("diff --git ");
    if (file || !lines) {
      close();
      inHunk = false;
      header = h("span", {}, file ? line.slice(11) : "Changes");
      lines = h("div.changes");
      host.append(h("section.diff", {}, h("header", {}, icon("branch", 16), header), lines));
    } else if (lines.childElementCount === PART_LINES) {
      close();
      lines.after(h("div.changes"));
      lines = lines.nextElementSibling;
    }
    if (!inHunk && line.startsWith("--- a/")) header.textContent = line.slice(6);
    if (!inHunk && line.startsWith("+++ b/")) header.textContent = line.slice(6);
    if (line.startsWith("@@")) inHunk = true;
    const kind = inHunk && line.startsWith("+") ? "add" : inHunk && line.startsWith("-") ? "remove" : "context";
    lines.append(h(`div.${kind}`, {}, line));
    count += 1;
    if (count % PART_LINES === 0) yield;
  }
  close();
}

export function diffFiles(patch) {
  const files = document.createDocumentFragment();
  Array.from(addDiff(files, patch));
  return files;
}
