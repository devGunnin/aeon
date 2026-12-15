// A patch, file by file. Used for an item's diff and for published diffs.

import { h, icon } from "./dom.js";

export function diffFiles(patch) {
  const files = document.createDocumentFragment();
  let lines;
  let header;
  let inHunk = false;
  for (const line of patch.replace(/\n$/, "").split("\n")) {
    const file = line.startsWith("diff --git ");
    if (file || !lines) {
      inHunk = false;
      header = h("span", {}, file ? line.slice(11) : "Changes");
      lines = h("div.changes");
      files.append(h("section.diff", {}, h("header", {}, icon("branch", 16), header), lines));
    }
    if (!inHunk && line.startsWith("--- a/")) header.textContent = line.slice(6);
    if (!inHunk && line.startsWith("+++ b/")) header.textContent = line.slice(6);
    if (line.startsWith("@@")) inHunk = true;
    const kind = inHunk && line.startsWith("+") ? "add" : inHunk && line.startsWith("-") ? "remove" : "context";
    lines.append(h(`div.${kind}`, {}, line));
  }
  return files;
}
