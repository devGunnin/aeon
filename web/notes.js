import { del, get, post } from "./api.js";
import { assert, clock, h, icon, pageTitle, toast } from "./dom.js";
import { subscribe } from "./state.js";

const SEARCH_DELAY_MS = 200;

function row(entry, label, remove) {
  assert(Number.isSafeInteger(entry.id) && entry.id > 0, "a memory or directive has an id");
  assert(typeof entry.text === "string", "a memory or directive has text");
  return h("li", { dataset: { note: entry.id } },
    h("div", {}, h("p", {}, entry.text), h("small", {}, `#${entry.id} · Saved ${clock(entry.created_at)}`)),
    h("button.button.quiet", { type: "button", onclick: () => remove(entry) }, label));
}

export function mountMemory(root) {
  const label = "Search memory";
  const search = h("input", { type: "search", name: "q", placeholder: label, "aria-label": label });
  const list = h("ul.notes");
  root.replaceChildren(h("div.page", {},
    pageTitle("Memory", h("label.search.field", {}, icon("search"), search),
      "The orchestrator reads these notes at the start of every turn."), list));

  let timer;
  let latest = 0;
  async function load() {
    const request = ++latest;
    const words = search.value.trim().replace(/^#(?=\d+$)/, "");
    try {
      const { memories } = await get(`/api/memory?q=${encodeURIComponent(words)}`);
      if (request !== latest || !list.isConnected) return;
      assert(Array.isArray(memories), "memories come as a list");
      const empty = words ? "No matching memories." : "Nothing remembered yet.";
      const rows = memories.map((entry) => row(entry, "Forget", forget));
      list.replaceChildren(...(rows.length ? rows : [h("li.muted", {}, empty)]));
    } catch (err) {
      if (request === latest) list.replaceChildren(h("li", {}, `Could not load memory: ${err.message}`));
    }
  }
  async function forget(entry) {
    try {
      const { forgotten } = await del(`/api/memory/${entry.id}`);
      assert(forgotten === entry.id, "the deleted memory matches the request");
      toast(`Forgot memory #${entry.id}`);
      if (list.isConnected) await load();
    } catch (err) {
      toast(`Could not forget it: ${err.message}`, "error");
    }
  }
  search.addEventListener("input", () => {
    latest += 1;
    window.clearTimeout(timer);
    timer = window.setTimeout(load, SEARCH_DELAY_MS);
  });
  const stop = subscribe("memory", load);
  load();
  return () => {
    stop();
    window.clearTimeout(timer);
    latest += 1;
  };
}

function directiveForm(load) {
  const field = h("textarea", {
    rows: 2, name: "directive", placeholder: "Write an instruction…", "aria-label": "New directive",
  });
  const add = h("button.button.primary", { type: "submit", disabled: true }, "Add directive");
  const form = h("form.directive", {}, field, add);
  const paint = () => { add.disabled = field.disabled || !field.value.trim(); };
  field.addEventListener("input", paint);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const text = field.value.trim();
    if (!text || add.disabled) return;
    field.disabled = true;
    paint();
    try {
      const { directive } = await post("/api/directives", { text });
      assert(Number.isSafeInteger(directive.id), "an added directive has an id");
      assert(typeof directive.text === "string", "an added directive has text");
      field.value = "";
      toast(`Added directive #${directive.id}`);
      if (form.isConnected) await load();
    } catch (err) {
      toast(`Could not add the directive: ${err.message}`, "error");
    } finally {
      field.disabled = false;
      paint();
    }
  });
  return form;
}

export function mountDirectives(root) {
  const list = h("ul.notes");
  root.replaceChildren(h("div.page", {},
    pageTitle("Directives", null, "Temporary instructions the orchestrator follows until cleared. Lasting rules go in Profile."),
    h("div.directives", {}, directiveForm(load), list)));

  let latest = 0;
  async function load() {
    const request = ++latest;
    try {
      const { directives } = await get("/api/directives");
      if (request !== latest || !list.isConnected) return;
      assert(Array.isArray(directives), "directives come as a list");
      const rows = directives.map((entry) => row(entry, "Clear", clear));
      list.replaceChildren(...(rows.length ? rows : [h("li.muted", {}, "No directives.")]));
    } catch (err) {
      if (request === latest) list.replaceChildren(h("li", {}, `Could not load directives: ${err.message}`));
    }
  }
  async function clear(entry) {
    try {
      const { cleared } = await del(`/api/directives/${entry.id}`);
      assert(cleared === entry.id, "the deleted directive matches the request");
      toast(`Cleared directive #${entry.id}`);
      if (list.isConnected) await load();
    } catch (err) {
      toast(`Could not clear it: ${err.message}`, "error");
    }
  }
  load();
  return subscribe("directive", load);
}
