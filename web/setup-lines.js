// One of setup's two texts as a list: a row per line to reword or take out, a box to add a
// line in the operator's own words, and more lines to add with a click. A text that is no
// list, as one with headings, is edited as the text it is.

import { h, icon } from "./dom.js";
import { KNOWN_LINES, LINE_CHARS, MAX_LINES, linesOf, normalize, starting, withLine, withLineAt } from "./setup-draft.js";

const GROWS = typeof CSS !== "undefined" && CSS.supports("field-sizing", "content");

/** A box as tall as its words, where the browser does not see to that itself. */
function fit(area) {
  if (GROWS || !area.isConnected) return;
  area.style.height = "auto";
  area.style.height = `${area.scrollHeight}px`;
}

/**
 * The editor for `part` (`cards` or `profile`), named `name` on the page.
 * `read()` gives the text as it stands. `change(text, about)` takes a new one and paints
 * again: `about.fresh` is the line that is new and `about.focus` the key to focus.
 * `retype(text)` takes one while the operator types, without painting. `suggest` offers the
 * lines a new home starts from in one click, `fresh` is the line added last, and `asText`
 * with `mode(asText)` is whether the operator edits the text itself. `imported` is the text as
 * the pack named `origin` started it, to go back to; both are null without a pack.
 */
export function lineList({ part, name, read, change, retype, suggest, fresh, asText, mode, origin = null, imported = null }) {
  const text = read();
  const lines = linesOf(text);
  const known = KNOWN_LINES[part];
  const tools = h("div.row");
  const head = h("div.between.heading.margin", {},
    h("h3", {}, name, origin !== null && h("small.origin", {}, "Started from ", h("span.mono", {}, origin))), tools);
  if (imported !== null && normalize(text).trimEnd() !== normalize(imported).trimEnd()) {
    tools.append(h("button.inline.muted", { type: "button", dataset: { key: `${part}-imported` },
      onclick: () => change(imported, { fresh: "all" }) }, icon("again", 14), "Back to imported"));
  }

  if (lines === null || asText) {
    const area = h("textarea.field", { rows: "7", "aria-label": name, spellcheck: "true", dataset: { key: `${part}-text` },
      oninput: () => retype(area.value), onchange: () => change(area.value, {}) });
    area.value = text;
    if (lines !== null) {
      tools.append(h("button.inline.muted", { type: "button", dataset: { key: `${part}-mode` }, onclick: () => mode(false) }, "Edit as a list"));
    }
    const many = text.split("\n").filter((line) => line.trim()).length > MAX_LINES;
    return [head, area, lines === null && h("p.hint", {}, many
      ? `This has more than ${MAX_LINES} lines, so you edit it as text. Agents follow a short list best.`
      : "This text has a shape of its own, so you edit it as text. It is saved exactly as you leave it.")];
  }

  const full = lines.length >= MAX_LINES;
  const rows = lines.map((line, index) => {
    const area = h("textarea", { rows: "1", maxlength: String(LINE_CHARS), spellcheck: "true",
      "aria-label": `Preference ${index + 1}`, dataset: { key: `${part}-line-${index}` },
      oninput: () => {
        if (area.value.includes("\n")) area.value = area.value.replace(/\s*\n\s*/g, " ");
        fit(area);
        if (area.value.trim()) retype(withLineAt(read(), index, area.value));
      },
      onchange: () => change(withLineAt(read(), index, area.value), {}),
      onkeydown: (event) => {
        if (event.key !== "Enter" || event.isComposing) return;
        event.preventDefault();
        area.blur();
      } });
    area.value = line;
    queueMicrotask(() => fit(area));
    return h("div.line", { role: "listitem", dataset: { fresh: String(fresh === line) } },
      h("i", {}, icon("check", 12)), area,
      h("button.icon-button", { type: "button", "aria-label": `Remove: ${line}`, title: "Remove", dataset: { key: `${part}-drop-${index}` },
        onclick: () => change(withLineAt(read(), index, ""), { focus: `${part}-${lines.length > 1 ? `drop-${Math.min(index, lines.length - 2)}` : "add"}` }) },
      icon("close", 15)));
  });

  const box = h("input", { type: "text", maxlength: String(LINE_CHARS), autocomplete: "off", disabled: full,
    "aria-label": `Add to ${name.toLowerCase()}`, dataset: { key: `${part}-add` },
    placeholder: full ? `${MAX_LINES} lines is plenty. Take one out to add another.` : "Add your own, in your own words" });
  const add = h("button.button.compact", { type: "submit", hidden: true }, "Add");
  box.addEventListener("input", () => {
    add.hidden = box.value.trim() === "";
  });
  const adding = h("form.line.add", { onsubmit: (event) => {
    event.preventDefault();
    const line = box.value.replace(/\s+/g, " ").trim();
    if (line) change(withLine(read(), line), { fresh: line, focus: `${part}-add` });
  } }, h("i", {}, icon("plus", 12)), box, add);

  const ideas = known.filter((idea) => !lines.includes(idea.line)).map((idea, index, left) =>
    h("button.idea", { type: "button", disabled: full, title: idea.line, dataset: { key: `${part}-idea-${idea.id}` },
      onclick: () => change(withLine(read(), idea.line), {
        fresh: idea.line, focus: left.length > 1 ? `${part}-idea-${left[index + 1 < left.length ? index + 1 : index - 1].id}` : `${part}-add`,
      }) }, icon("plus", 12), idea.label));

  if (suggest && text.trim() !== starting(part)) {
    tools.append(h("button.inline.muted", { type: "button", dataset: { key: `${part}-suggested` },
      onclick: () => change(starting(part), { fresh: "all" }) }, icon("again", 14), lines.length === 0 ? "Use the suggested lines" : "Back to suggested"));
  }
  tools.append(h("button.inline.muted", { type: "button", dataset: { key: `${part}-mode` }, onclick: () => mode(true) }, "Edit as text"));

  return [
    head,
    h("div.lines", { role: "list", "aria-label": name, dataset: { fresh: String(fresh === "all") } },
      rows.length > 0 ? rows : h("p.line.none", { role: "listitem" }, "Nothing here yet, so agents use their own judgement."),
      adding),
    ideas.length > 0 && h("div.row.wrap.ideas", {}, h("small", {}, "More ideas"), ideas),
  ];
}
