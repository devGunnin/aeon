// Engine, model and effort of the orchestrator, in the chat header, and of the card agent, on
// the profile page: one quiet control each. What is offered is only a suggestion. Any model or
// effort the operator types is sent as typed, and the daemon, not this file, decides what a
// value may be.

import { get, put } from "./api.js";
import { assert, h, icon, toast } from "./dom.js";
import { state, subscribe } from "./state.js";

/** What the list shows until the daemon has named its engines. */
const ENGINE_IDS = ["claude-code", "codex", "agy"];
const STATUS_WORDS = { ready: "Ready", not_installed: "Not installed", not_signed_in: "Not signed in", unknown: "Unknown" };
const CHECK_INTERVAL_MS = 200;

const MIN_ROOM = 200;
// Below this the model list stops scrolling on its own and the whole panel scrolls instead.
const TIGHT_ROOM = 430;
// Shared by every mount, so the control does not flash empty when its view is reopened.
const shared = { engines: null };

/** One agent whose settings the operator picks. `statement` says when a change applies. */
const picked = (name, key, id, statement, effectOf) => ({
  name, id, statement, effectOf,
  keys: { engine: `${key}_engine`, model: `${key}_model`, effort: `${key}_effort` },
  rememberKey: `aeon.${key}.last`,
  settings: null, effect: null, revision: 0, writes: Promise.resolve(),
});
const ORCHESTRATOR = picked("Orchestrator", "orchestrator", "orch", statement, (body) => body.orchestrator);
/** A run of it takes seconds and belongs to one card, so no running choice is shown beside this. */
const CARD_AGENT = picked("Card agent", "card", "card-agent", cardStatement, () => ({ busy: false, running: null }));

/** Per engine, the model and effort last chosen, so going back does not lose a typed model. */
function remembered(agent) {
  try {
    return JSON.parse(window.localStorage.getItem(agent.rememberKey)) ?? {};
  } catch {
    return {};
  }
}

function remember(agent) {
  const { engine, model, effort } = agent.settings;
  const all = { ...remembered(agent), [engine]: { model, effort } };
  window.localStorage.setItem(agent.rememberKey, JSON.stringify(all));
}

const label = ({ engine, model, effort }) => `${engine} · ${model} · ${effort}`;
const same = (a, b) => a.engine === b.engine && a.model === b.model && a.effort === b.effort;

function readChoice({ name, keys }, list) {
  assert(Array.isArray(list), "settings come as a list");
  const value = (key) => list.find((setting) => setting.key === key)?.value;
  const choice = { engine: value(keys.engine), model: value(keys.model), effort: value(keys.effort) };
  assert(Object.values(choice).every((text) => typeof text === "string"), `the settings of the ${name} are present`);
  return choice;
}

function take(agent, body) {
  agent.settings = readChoice(agent, body.settings);
  agent.effect = agent.effectOf(body);
}

/** What keeps an engine from working, for whom. */
function unready(who, name, engine) {
  if (engine?.state === "not_installed") return [`${name} is not installed, so the ${who} cannot answer until it is.`];
  if (engine?.state === "not_signed_in") return [`${name} needs a subscription login before the ${who} can answer.`];
  if (engine?.state === "unknown") return [`Aeon could not confirm that ${name} is ready. ${engine.reason}`];
  return [];
}

/** Who answers while the selected engine is out, in place of a line that says nobody can. */
function standingIn(name, engine, standby) {
  if (engine?.state === "ready") return `${name} is ready again and takes the next turn. ${label(standby)} answered while it was not available.`;
  const why = { not_installed: "is not installed", not_signed_in: "needs a subscription login" }[engine?.state] ?? "is not available";
  return `${name} ${why}, so the orchestrator answers on ${label(standby)} for now. It moves back by itself once ${name} is ready.`;
}

/** When a change to the card agent applies: every card has a conversation of its own. */
export function cardStatement({ engine: name }, effect, engine) {
  return [...unready("card agent", name, engine),
    "A change applies from the next card turn. One that is running finishes as it began, and written cards stay as they are.",
    "On another engine, a card’s agent starts a fresh conversation and reads the card and its material again."];
}

/** When a change applies and what the next turn does, in the daemon's own terms. */
export function statement(selected, effect, engine) {
  const name = selected.engine;
  const standby = effect.standby?.for === name ? effect.standby : null;
  const lines = standby ? [standingIn(name, engine, standby)] : unready("orchestrator", name, engine);
  if (effect.busy) {
    const { running } = effect;
    if (!running) lines.push("A turn is starting and will use this choice.");
    else if (same(running, selected)) lines.push("A turn is running. A change applies from the next turn.");
    else lines.push(`A turn is running on ${label(running)} and finishes as it began. Your choice applies from the next turn.`);
    if (running && running.engine !== name) lines.push("Switching engines starts a fresh conversation.");
    return lines;
  }
  const because = effect.fresh_because;
  if (because === null) {
    lines.push(`A change applies from the next turn, which continues this conversation (${effect.turns} of ${effect.max_turns} turns).`);
  } else {
    lines.push(`The next turn starts a fresh conversation, because ${because}. It rebuilds from saved memory, directives and recent chat.`);
  }
  return lines;
}

export const mountOrchestrator = () => mountPicker(ORCHESTRATOR);
export const mountCardAgent = () => mountPicker(CARD_AGENT);

function mountPicker(agent) {
  const panelId = `${agent.id}-panel`;
  const modelsId = `${agent.id}-models`;
  let open = false;
  let failure = "";
  let checkFailure = "";
  let checking = false;
  let destroyed = false;
  let editingEffort = false;

  const dot = h("i.orch-pending", { hidden: true });
  const model = h("span.orch-model", {}, agent.name);
  const meta = h("span.orch-meta");
  const trigger = h("button.orch-trigger", {
    type: "button", "aria-haspopup": "dialog", "aria-expanded": "false", "aria-controls": panelId,
    onclick: () => (open ? close(true) : show()),
  }, h("span.orch-name", {}, model, meta), dot, icon("next", 14));

  // Engine
  const engineList = h("div.orch-list", { role: "listbox", "aria-label": "Engine", "aria-orientation": "vertical" });
  // Model
  const modelInput = h("input.orch-input", {
    type: "text", role: "combobox", "aria-label": "Model", "aria-controls": modelsId, "aria-expanded": "true",
    "aria-autocomplete": "list", autocomplete: "off", autocapitalize: "off", spellcheck: "false",
    placeholder: "Model name", enterkeyhint: "done",
  });
  const modelList = h("div.orch-list.models", { id: modelsId, role: "listbox", "aria-label": "Model suggestions" });
  // Effort
  const thumb = h("i.orch-thumb", { "aria-hidden": "true" });
  const effortList = h("div.orch-segments", { role: "listbox", "aria-label": "Effort", "aria-orientation": "horizontal" }, thumb);
  const note = h("div.orch-note", { "aria-live": "polite" });
  const problem = h("p.orch-problem", { role: "alert", hidden: true });

  const section = (title, ...body) => h("section.orch-section", {}, h("h3", {}, title), ...body);
  const modelSection = section("Model", modelInput, modelList);
  modelSection.classList.add("model");
  const panel = h("div.orch-panel", { id: panelId, role: "dialog", "aria-label": agent.name, hidden: true },
    section("Engine", engineList),
    modelSection,
    section("Effort", effortList),
    h("div.orch-foot", {}, problem, note));
  const root = h("div.orch", {}, trigger, panel);

  const engineFor = (id) => shared.engines?.engines.find((engine) => engine.id === id);
  const selected = () => agent.settings;

  // ---- writing ----

  function write(changes) {
    const body = Object.fromEntries(Object.entries(changes).map(([name, value]) => [agent.keys[name], value]));
    agent.writes = agent.writes.then(async () => {
      failure = "";
      try {
        const reply = await put("/api/settings", body);
        agent.revision++;
        take(agent, reply);
      } catch (err) {
        failure = `Could not save: ${err.message}`;
        toast(failure, "error");
        await refresh({ keepFailure: true });
        return;
      }
      try {
        remember(agent);
      } catch (err) {
        failure = `Saved, but this browser could not remember the choice for switching later: ${err.message}`;
      }
      paint();
    });
    return agent.writes;
  }

  function chooseEngine(id) {
    const now = selected();
    if (id === now.engine) return;
    if (checking && !shared.engines) {
      checkFailure = "Wait for the engine check before switching engines.";
      return paint();
    }
    const entry = engineFor(id);
    const last = remembered(agent)[id];
    const models = entry?.models ?? [];
    const efforts = entry?.efforts ?? [];
    // A model of another engine means nothing here: start from this engine's own, or ask.
    const model = last?.model ?? (models.includes(now.model) ? now.model : models[0]);
    if (!model) {
      failure = `Aeon has no model to suggest for ${id}, so it will not guess one. Reopen this panel to check again.`;
      toast(failure, "error");
      return paint();
    }
    const keep = efforts.length === 0 || efforts.includes(now.effort);
    const effort = last?.effort ?? (keep ? now.effort : efforts.includes("high") ? "high" : efforts[0]);
    write({ engine: id, model, effort });
  }

  function chooseModel(value) {
    const text = value.trim();
    if (!text || !selected()) return paint();
    if (text !== selected().model) write({ model: text });
    modelInput.value = "";
    paint();
  }

  function chooseEffort(value) {
    const text = value.trim();
    if (text && text !== selected().effort) write({ effort: text });
    paint();
  }

  // ---- reading ----

  /** `keepFailure`: a write just failed, so its message outranks a failed re-read. */
  async function refresh({ keepFailure = false } = {}) {
    const revision = ++agent.revision;
    try {
      const body = await get("/api/settings");
      if (revision === agent.revision) take(agent, body);
    } catch (err) {
      if (!keepFailure && revision === agent.revision) failure = `Could not read the settings: ${err.message}`;
    }
    paint();
  }

  async function check() {
    if (checking || destroyed) return;
    checking = true;
    paint();
    try {
      let result = await get("/api/engines");
      for (let attempt = 0; result.checking; attempt++) {
        if (attempt >= 25) throw new Error("The engine check did not finish.");
        await new Promise((resolve) => setTimeout(resolve, CHECK_INTERVAL_MS));
        if (destroyed) return;
        result = await get("/api/engines");
      }
      if (destroyed) return;
      shared.engines = result;
      checkFailure = "";
    } catch (err) {
      if (destroyed) return;
      checkFailure = `Could not check the engines: ${err.message}`;
      // Suggestions from an earlier check stay useful; a status nobody confirmed does not.
      const unconfirmed = (entry) => ({ ...entry, state: "unknown", reason: checkFailure });
      shared.engines = shared.engines && { ...shared.engines, engines: shared.engines.engines.map(unconfirmed) };
    }
    checking = false;
    paint();
  }

  // ---- painting ----

  /** One tab stop per list: the selected option, else the first. */
  function restOn(list) {
    const options = [...list.querySelectorAll('[role="option"]')];
    const stop = options.find((item) => item === document.activeElement)
      ?? options.find((item) => item.getAttribute("aria-selected") === "true") ?? options[0];
    for (const item of options) item.tabIndex = item === stop ? 0 : -1;
  }

  /** Swaps a list's rows without losing the keyboard's place when one is focused. */
  function renew(list, rows) {
    const held = list.contains(document.activeElement) ? document.activeElement.dataset : null;
    const key = held && (held.id ?? held.value ?? held.other);
    list.replaceChildren(...rows);
    if (key === undefined || key === null) return;
    const same = [...list.children].find((row) => (row.dataset.id ?? row.dataset.value ?? row.dataset.other) === key);
    same?.focus({ preventScroll: true });
  }

  function option(props, ...children) {
    return h("div.orch-option", { role: "option", tabindex: "-1", ...props }, ...children);
  }

  function paintTrigger(now) {
    const effect = agent.effect;
    model.textContent = now.model;
    const state = engineFor(now.engine)?.state;
    const unavailable = state === "not_installed" || state === "not_signed_in";
    meta.textContent = unavailable ? `${now.engine} · ${STATUS_WORDS[state]}` : `${now.engine} · ${now.effort}`;
    trigger.dataset.state = state ?? "";
    const pending = effect.busy && effect.running && !same(effect.running, now);
    dot.hidden = !pending;
    trigger.title = pending ? "Applies from the next turn" : "Engine, model and effort";
    const caution = unavailable ? `, ${STATUS_WORDS[state].toLowerCase()}` : "";
    trigger.setAttribute("aria-label", `${agent.name}: ${label(now)}${caution}${pending ? ", applies from the next turn" : ""}`);
  }

  function paintEngines(now) {
    const known = shared.engines?.engines.map((engine) => engine.id) ?? ENGINE_IDS;
    const rows = [...new Set([...known, now.engine])].map((id) => {
      const entry = engineFor(id);
      const state = entry?.state ?? "checking";
      const word = entry ? STATUS_WORDS[state] : checking ? "Checking…" : "Unknown";
      return option({ dataset: { id, state }, "aria-selected": String(id === now.engine) },
        h("span.orch-tick"),
        h("span.orch-row", {}, h("b", {}, id), h("small", {}, word)),
        entry?.reason && h("small.orch-reason", {}, entry.reason));
    });
    renew(engineList, rows);
    restOn(engineList);
  }

  function modelRows(now) {
    const typed = modelInput.value.trim();
    const listed = engineFor(now.engine)?.models ?? [];
    const names = listed.includes(now.model) ? listed : [now.model, ...listed];
    const shown = typed ? names.filter((name) => name.toLowerCase().includes(typed.toLowerCase())) : names;
    const rows = shown.map((name) => option({ dataset: { value: name }, "aria-selected": String(name === now.model) },
      h("span.orch-tick"), h("span.orch-row", {}, h("b", {}, name), !listed.includes(name) && h("small", {}, "Custom"))));
    if (typed && !names.includes(typed)) {
      rows.push(option({ dataset: { value: typed }, "aria-selected": "false" },
        h("span.orch-tick"), h("span.orch-row", {}, h("b", {}, `Use “${typed}”`), h("small", {}, "Any name"))));
    }
    return rows;
  }

  function paintModels(now) {
    modelInput.placeholder = now.model;
    renew(modelList, modelRows(now));
    restOn(modelList);
  }

  function paintEfforts(now) {
    if (editingEffort) return;
    const listed = engineFor(now.engine)?.efforts ?? [];
    const levels = listed.includes(now.effort) ? listed : [...listed, now.effort];
    const cells = levels.map((level) => option({ dataset: { value: level }, "aria-selected": String(level === now.effort) }, level));
    cells.push(option({ dataset: { other: "yes" }, "aria-label": "Other effort", "aria-selected": "false" }, "Other…"));
    renew(effortList, [thumb, ...cells]);
    const index = Math.max(0, levels.indexOf(now.effort));
    effortList.style.setProperty("--n", cells.length);
    effortList.style.setProperty("--i", index);
    restOn(effortList);
  }

  function paintNote(now) {
    const lines = agent.statement(now, agent.effect, engineFor(now.engine));
    note.replaceChildren(...lines.map((line) => h("p", {}, line)));
    const trouble = failure || checkFailure;
    problem.textContent = trouble;
    problem.hidden = !trouble;
    if (shared.engines?.catalog_error) {
      note.append(h("p", {}, `Suggestions are unavailable (${shared.engines.catalog_error}). Type any model name.`));
    }
  }

  function paint() {
    const now = selected();
    if (!now || !agent.effect) {
      problem.textContent = failure || "Loading settings…";
      problem.hidden = false;
      return;
    }
    paintTrigger(now);
    if (!open) return;
    paintEngines(now);
    if (document.activeElement !== modelInput) modelInput.value = "";
    paintModels(now);
    paintEfforts(now);
    paintNote(now);
  }

  // ---- opening, closing, keys ----

  function show() {
    open = true;
    panel.hidden = false;
    trigger.setAttribute("aria-expanded", "true");
    fit();
    paint();
    check();
    panel.querySelector('[aria-selected="true"]')?.focus({ preventScroll: true });
  }

  /** Gives the panel the room between the trigger and the bottom of the view, with a floor. It
   *  opens upwards when that is tight and there is more above. */
  function fit() {
    const view = (root.closest("#view") ?? document.documentElement).getBoundingClientRect();
    const at = trigger.getBoundingClientRect();
    const [above, below] = [at.top - view.top - 18, view.bottom - at.bottom - 18];
    const up = below < TIGHT_ROOM && above > below;
    const room = up ? above : below;
    panel.classList.toggle("up", up);
    panel.style.setProperty("--orch-room", `${Math.max(room, MIN_ROOM)}px`);
    panel.classList.toggle("tight", room < TIGHT_ROOM);
  }

  function close(refocus) {
    if (!open) return;
    open = false;
    panel.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    if (refocus) trigger.focus({ preventScroll: true });
  }

  function activate(item) {
    if (engineList.contains(item)) chooseEngine(item.dataset.id);
    else if (modelList.contains(item)) chooseModel(item.dataset.value);
    else if (item.dataset.other) editEffort(item);
    else chooseEffort(item.dataset.value);
  }

  function editEffort(cell) {
    editingEffort = true;
    const field = h("input.orch-input.other", {
      type: "text", "aria-label": "Effort", autocomplete: "off", autocapitalize: "off", spellcheck: "false",
      placeholder: "effort",
      onkeydown: (event) => {
        event.stopPropagation();
        if (event.key === "Enter" || event.key === "Escape") {
          event.preventDefault();
          const value = event.key === "Enter" ? field.value : "";
          editingEffort = false;
          chooseEffort(value);
          effortList.querySelector('[aria-selected="true"]')?.focus({ preventScroll: true });
        }
      },
      onblur: () => {
        if (!editingEffort) return;
        editingEffort = false;
        paint();
      },
    });
    cell.replaceChildren(field);
    field.focus({ preventScroll: true });
  }

  function moveWithin(list, from, step) {
    const items = [...list.querySelectorAll('[role="option"]')];
    const at = items.indexOf(from);
    assert(at >= 0, "focus is on an option in this list");
    const next = items[Math.min(items.length - 1, Math.max(0, at + step))];
    assert(next.parentElement === list, "the next option belongs to this list");
    next.focus();
  }

  panel.addEventListener("click", (event) => {
    const item = event.target.closest('[role="option"]');
    if (item && panel.contains(item) && !event.target.closest("input")) activate(item);
  });

  panel.addEventListener("keydown", (event) => {
    const item = event.target.closest?.('[role="option"]');
    if (event.key === "Escape") {
      event.preventDefault();
      if (event.target === modelInput && modelInput.value) {
        modelInput.value = "";
        paint();
      } else {
        close(true);
      }
      return;
    }
    if (!item) return;
    const list = item.parentElement;
    const horizontal = list === effortList;
    const forward = horizontal ? "ArrowRight" : "ArrowDown";
    const back = horizontal ? "ArrowLeft" : "ArrowUp";
    if (event.key === forward) moveWithin(list, item, 1);
    else if (event.key === back) {
      if (list === modelList && item === list.firstElementChild) modelInput.focus();
      else moveWithin(list, item, -1);
    } else if (event.key === "Home" || event.key === "End") moveWithin(list, item, event.key === "Home" ? -Infinity : Infinity);
    else if (event.key === "Enter" || event.key === " ") activate(item);
    else return;
    event.preventDefault();
  });

  modelInput.addEventListener("input", () => {
    if (selected()) paintModels(selected());
  });
  modelInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      chooseModel(modelInput.value);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      modelList.querySelector('[role="option"]')?.focus();
    }
  });

  // Roving focus: only the selected option is a tab stop in its list.
  panel.addEventListener("focusin", (event) => {
    const list = event.target.closest?.('[role="listbox"]');
    if (!list) return;
    for (const item of list.querySelectorAll('[role="option"]')) item.tabIndex = item === event.target ? 0 : -1;
  });

  root.addEventListener("focusout", (event) => {
    if (open && event.relatedTarget && !root.contains(event.relatedTarget)) close(false);
  });
  const outside = (event) => {
    if (open && !root.contains(event.target)) close(false);
  };
  document.addEventListener("pointerdown", outside);
  const onResize = () => open && fit();
  window.addEventListener("resize", onResize);

  // Whether a turn is running decides what the note says: read again when that flips.
  let wasBusy = null;
  const stops = [
    subscribe("settings", refresh),
    subscribe("profile", refresh),
    subscribe("agents", () => {
      const busy = state.agents.some((agent) => agent.kind === "orchestrator" && agent.phase !== "idle");
      if (busy === wasBusy) return;
      wasBusy = busy;
      refresh();
    }),
  ];
  assert(stops.every((stop) => typeof stop === "function"), "each subscription of the control can be removed");

  if (agent.settings) paint();
  refresh();
  check();
  return {
    el: root,
    destroy: () => {
      destroyed = true;
      stops.forEach((stop) => stop());
      document.removeEventListener("pointerdown", outside);
      window.removeEventListener("resize", onResize);
    },
  };
}
