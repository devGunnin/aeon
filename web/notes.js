// Long-term memory and standing directives: what outlives every session.

import { del, get, post } from "./api.js";
import { assert, clock, h, toast } from "./dom.js";
import { subscribe } from "./state.js";

const SEARCH_DELAY_MS = 200;
const MEMORY_LEDE =
  "What the orchestrator chose to remember. Every turn starts with these, " +
  "so nothing depends on one session's context.";
const NO_MEMORY = "Nothing is remembered yet. Tell the orchestrator to remember something.";
const DIRECTIVES_LEDE =
  "Standing instructions in your own words. The orchestrator reads all of them, " +
  "word for word, before every turn.";

function row(entry, removeLabel, remove) {
  assert(Number.isInteger(entry.id), "a memory or directive has an id");
  assert(typeof entry.text === "string", "a memory or directive has text");
  return h(
    "li.note",
    {},
    h("p.note-text", {}, entry.text),
    h(
      "div.note-foot",
      {},
      h("span", {}, `number ${entry.id}, saved ${clock(entry.created_at)}`),
      h("button.button.button-quiet", { type: "button", onclick: () => remove(entry) }, removeLabel),
    ),
  );
}

async function attempt(work, failure) {
  try {
    await work();
  } catch (err) {
    toast(`${failure}: ${err.message}`, "error");
  }
}

export function mountMemory(root) {
  const label = "Search memory";
  const search = h("input.field", { type: "search", name: "q", placeholder: label, "aria-label": label });
  const list = h("ul.notes", {});
  root.replaceChildren(
    h(
      "div.page.page-narrow",
      {},
      h("h1.page-title", {}, "Memory"),
      h("p.page-lede", {}, MEMORY_LEDE),
      h("div.notes-tools", {}, search),
      list,
    ),
  );
  const forget = (memory) =>
    attempt(async () => {
      await del(`/api/memory/${memory.id}`);
      toast(`Forgot memory ${memory.id}`);
      await load();
    }, "Could not forget it");
  const load = () =>
    attempt(async () => {
      const words = search.value.trim();
      const { memories } = await get(`/api/memory?q=${encodeURIComponent(words)}`);
      assert(Array.isArray(memories), "memories come as a list");
      const none = words === "" ? NO_MEMORY : "No memory has all of these words.";
      const rows = memories.map((memory) => row(memory, "Forget", forget));
      list.replaceChildren(...(rows.length > 0 ? rows : [h("li.empty", {}, none)]));
    }, "Could not load the memory");
  let timer = 0;
  search.addEventListener("input", () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(load, SEARCH_DELAY_MS);
  });
  load();
  return subscribe("memory", load);
}

export function mountDirectives(root) {
  const example = "Always open pull requests as drafts";
  const field = h("textarea.field", { rows: "2", name: "directive", placeholder: example, "aria-label": "New directive" });
  const add = h("button.button.button-primary", { type: "submit" }, "Add directive");
  const form = h("form.directive-form", {}, field, add);
  const list = h("ul.notes", {});
  root.replaceChildren(
    h(
      "div.page.page-narrow",
      {},
      h("h1.page-title", {}, "Directives"),
      h("p.page-lede", {}, DIRECTIVES_LEDE),
      form,
      list,
    ),
  );
  const clear = (directive) =>
    attempt(async () => {
      await del(`/api/directives/${directive.id}`);
      toast(`Cleared directive ${directive.id}`);
      await load();
    }, "Could not clear it");
  const load = () =>
    attempt(async () => {
      const { directives } = await get("/api/directives");
      assert(Array.isArray(directives), "directives come as a list");
      const rows = directives.map((directive) => row(directive, "Clear", clear));
      list.replaceChildren(...(rows.length > 0 ? rows : [h("li.empty", {}, "No directives stand.")]));
    }, "Could not load the directives");
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const text = field.value.trim();
    if (text === "") return;
    attempt(async () => {
      await post("/api/directives", { text });
      field.value = "";
      await load();
    }, "Could not add the directive");
  });
  load();
  return subscribe("directive", load);
}
