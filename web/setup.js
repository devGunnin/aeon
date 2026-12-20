// Setup: six short steps that check the agent logins, choose the orchestrator, offer voice,
// shape the Inbox cards and the profile, and save it all at the end through the same
// endpoints as any edit by hand. Nothing is written before the last step, and leaving early
// changes nothing that worked.

import { del, get, post, put } from "./api.js";
import { assert, h, icon, signal, still, toast } from "./dom.js";
import { KEY, dictation } from "./dictation.js";
import { createAssistant, mark } from "./setup-assistant.js";
import {
  AGENT_KEYS, CARD_STYLES, ENGINE_NAMES, STEPS, STEP_NAMES, SWITCHES, agentLabel, applied, fields,
  lineChanges, nameIn, normalize, styleOf, withName, withStyle, withSwitch,
} from "./setup-draft.js";
import { newWork, save, settingsOf } from "./setup-save.js";
import { learned, settle } from "./setup-standing.js";

const SVG_NS = "http://www.w3.org/2000/svg";
/** How often the page asks again while the daemon checks logins or installs Whisper. */
const LOOK_AGAIN = 450;
const ENGINE_IDS = ["claude-code", "codex", "agy"];
const EFFORTS = ["low", "medium", "high", "xhigh", "max"];
const SIGN_IN = {
  "claude-code": { program: "claude", command: "claude auth login", choose: "Claude.ai" },
  codex: { program: "codex", command: "codex login", choose: "ChatGPT" },
  agy: { program: "agy", command: "agy login", choose: "Google" },
};
const EFFORT_NOTES = {
  low: "For quick replies and simple decisions.",
  medium: "Balances response time with planning.",
  high: "Recommended for coordinating work across agents.",
  xhigh: "For difficult trade-offs. Expect slower replies and higher usage.",
  max: "Spend the most time reasoning. Reserve this for hard problems.",
};
/** Per step: one thing to do and one to avoid. */
const ADVICE = [
  ["Sign in with the provider’s own CLI.", "Paste keys or passwords into Aeon."],
  ["Give it your strongest model.", "Default to the highest effort."],
  ["Check names and numbers first.", "Dictate passwords or keys."],
  ["Pick what helps you decide fast.", "Turn everything on."],
  ["Describe lasting habits.", "Write a task here. Use Chat."],
  ["Read the text agents will follow.", "Aim for perfect. Edit it later."],
];

/** What an open setup holds, kept while the operator looks elsewhere in the app. */
let kept = null;

function svg(tag, attributes = {}, ...children) {
  const el = document.createElementNS(SVG_NS, tag);
  for (const [key, value] of Object.entries(attributes)) el.setAttribute(key, value);
  el.append(...children);
  return el;
}

function logo(id) {
  const art = {
    "claude-code": () => Array.from({ length: 13 }, (_, ray) => svg("path", {
      fill: "#d97757", transform: `rotate(${(ray * 360) / 13} 16 16)`, d: `M14 16 14 ${1 + (ray % 3)}l3 -1L18 17Z`,
    })),
    codex: () => [svg("g", { fill: "none", stroke: "currentColor", "stroke-width": 2.2, "stroke-linejoin": "round", "stroke-linecap": "round" },
      svg("path", { d: "M8 6h16l6 10-6 10H8L2 16Z" }), svg("path", { d: "m10 12 4 4-4 4m7 0h5" }))],
    agy: () => [svg("defs", {}, svg("linearGradient", { id: "setup-agy" },
      svg("stop", { "stop-color": "#3784fa" }), svg("stop", { offset: ".6", "stop-color": "#7d72ee" }),
      svg("stop", { offset: "1", "stop-color": "#e75e6e" }))),
    svg("path", { fill: "url(#setup-agy)", d: "M1 16Q14 14 16 1Q18 14 31 16Q18 18 16 31Q14 18 1 16Z" })],
  }[id];
  return h("div.logo", {}, svg("svg", { width: 32, height: 32, viewBox: "0 0 32 32", "aria-hidden": "true" }, ...(art?.() ?? [])));
}

const hint = (...text) => h("p.row.hint", {}, icon("info", 16), h("span", {}, ...text));
const tag = (text = "Recommended") => h("span.tag", {}, text);
const megabytes = (bytes) => Math.max(1, Math.round(bytes / 1e6));
const total = (parts, what) => parts.reduce((sum, part) => sum + part[what], 0);
const installing = (voice) => ["downloading", "checking"].includes(voice?.job?.status);

function dos(step) {
  const [yes, no] = ADVICE[step];
  return h("div.dos", {},
    h("p", {}, h("i", {}, icon("check", 12)), h("b", {}, "Do"), yes),
    h("p", {}, h("i", {}, icon("close", 12)), h("b", {}, "Don’t"), no));
}

/** Opens setup in `view` at the step named `at`. Returns `{ show, leave }` for the router. */
export function mountSetup(view, at) {
  const rail = document.querySelector(".rail");
  assert(rail?.querySelector(".brand"), "the app has its rail");
  let live = true;
  let data = kept;
  /** The daemon's latest finished look at the logins, and whether one is under way. */
  let found = null;
  let checking = true;
  let voice = null;
  let failure = "";
  let step = 0;
  let editing = false;
  let custom = false;
  let fresh = null;
  let work = null;
  let saving = false;
  let looking = 0;
  let listening = 0;
  /** A step asked for before the page could open it. */
  let wanted = null;

  // The rail lists the steps while setup is open.
  const pill = h("span.pill");
  const stepButtons = STEP_NAMES.map((name, index) =>
    h("button", { type: "button", onclick: () => go(index) }, h("i", {}, String(index + 1)), h("span", {}, name)));
  const railNav = h("nav.setup-steps", { "aria-label": "Setup steps" }, pill, ...stepButtons);
  const railName = h("p.railname", {}, "Setup");
  rail.querySelector(".brand").after(railName, railNav);
  document.body.classList.add("in-setup");

  const crumb = h("span");
  const leaveButton = h("button.button.quiet", { type: "button", onclick: confirmLeave }, "Skip setup");
  const help = h("button.button.compact", { type: "button", dataset: { help: "" }, onclick: () => aide.open(true) }, icon("chat"), "Help");
  const bars = STEP_NAMES.map((name, index) => h("button", { type: "button", "aria-label": name, onclick: () => go(index) }));
  const article = h("article");
  const footer = h("footer.between");
  const dialog = h("dialog.setup-dialog");
  const root = h("div.setup", {},
    h("div.topbar", {},
      h("div.brand.mobile", {}, mark(26), "Aeon"),
      h("div.row.trail", {}, h("strong", {}, "Setup"), icon("next", 13), crumb),
      h("div.row", {}, help, leaveButton)),
    h("div.steps.mobile", {}, bars), article, footer, dialog);
  view.replaceChildren(root);

  const aide = createAssistant({
    fields: () => fields(data.draft),
    apply(patch) {
      const before = data.draft;
      const change = applied(before, patch);
      setDraft(change.draft);
      if (Object.keys(patch).some((key) => key.startsWith("orchestrator_"))) data.touched = true;
      const target = change.step ?? step;
      if (step !== 5 && target !== step) go(target);
      else paint();
      return { names: change.names, step: target, undo: () => {
        setDraft(before);
        paint();
      } };
    },
    show: (target) => go(target),
  });
  view.after(aide.element);

  const engines = () => found?.engines ?? [];
  const engineOf = (id) => engines().find((engine) => engine.id === id) ?? null;
  const ready = () => engines().filter((engine) => engine.state === "ready");
  const firstRun = () => found?.state === "first_run";
  const voiceLine = () => (voice?.ready ? "Whisper ready" : installing(voice) ? `Installing on ${voice.host || "the Aeon host"}` : "Set up later");

  function setDraft(draft) {
    data.draft = draft;
    if (work) work = null;
    const known = engineOf(draft.orchestrator_engine)?.models ?? [];
    custom = known.length === 0 || !known.includes(draft.orchestrator_model);
  }

  /** What the logins suggest, taken until the operator chooses for themselves. */
  function follow() {
    if (!data || !found) return;
    const draft = { ...data.draft };
    const take = (role, pick) => {
      if (!pick?.model) return;
      Object.assign(draft, { [`${role}_engine`]: pick.engine, [`${role}_model`]: pick.model, [`${role}_effort`]: pick.effort });
    };
    if (firstRun()) {
      if (!data.touched) take("orchestrator", found.advice?.orchestrator);
      take("card", found.advice?.card);
    } else {
      // A card agent that cannot run on its engine moves to one that can, as a skip would move it.
      for (const key of AGENT_KEYS.filter((name) => name.startsWith("card_"))) {
        if (found.repair?.[key]) draft[key] = found.repair[key];
      }
    }
    setDraft(draft);
  }

  async function load() {
    try {
      const [settings, cards, profile, dictating] = await Promise.all([
        get("/api/settings"), get("/api/profile/cards"), get("/api/profile/document"),
        get("/api/dictation").catch(() => null),
      ]);
      if (!live) return;
      voice = dictating;
      if (!data) {
        const base = { settings: settingsOf(settings.settings), cards: cards.text, profile: profile.text };
        data = kept = {
          base, visited: new Set([step]), touched: false, picks: {},
          draft: { ...base.settings, cards: normalize(cards.text), profile: normalize(profile.text) },
          fresh: true,
        };
      }
      failure = "";
    } catch (err) {
      if (!live) return;
      failure = `Could not load your settings: ${err.message}`;
    }
    settled();
  }

  async function look(after = null) {
    window.clearTimeout(looking);
    checking = true;
    try {
      const answer = await get(`/api/setup${after === null ? "" : `?after=${after}`}`);
      if (!live) return;
      learned(answer.state);
      if (answer.checking) {
        looking = window.setTimeout(look, LOOK_AGAIN, after);
        return paint();
      }
      found = answer;
      checking = false;
      failure = "";
    } catch (err) {
      if (!live) return;
      checking = false;
      failure = `Could not check the agent accounts: ${err.message}`;
    }
    settled();
  }

  /** Both the settings and the logins are in: the draft can start from them. */
  function settled() {
    if (data && found) {
      if (data.fresh && firstRun() && data.draft.cards.trim() === "") {
        data.draft = { ...data.draft, cards: CARD_STYLES.high_level };
      }
      data.fresh = false;
      follow();
      if (wanted) return show(wanted);
    }
    paint();
    if (step === 2) watchVoice();
    return undefined;
  }

  async function watchVoice(request = () => get("/api/dictation")) {
    window.clearTimeout(listening);
    try {
      voice = await request();
    } catch (err) {
      toast(`Voice setup did not answer: ${err.message}`, "error");
    }
    if (!live) return;
    paint();
    if (step === 2 && installing(voice)) listening = window.setTimeout(watchVoice, LOOK_AGAIN);
  }

  function modal(title, ...content) {
    dialog.replaceChildren(h("div.between", {}, h("h2", {}, title),
      h("button.icon-button", { type: "button", "aria-label": "Close", onclick: () => dialog.close() }, icon("close"))), ...content.filter(Boolean));
    if (!dialog.open) dialog.showModal();
  }

  function signIn(engine) {
    const { program, command, choose } = SIGN_IN[engine.id];
    const name = ENGINE_NAMES[engine.id];
    const copy = h("button.inline.muted", { type: "button", onclick: async () => {
      try {
        await navigator.clipboard.writeText(command);
        copy.textContent = "Copied";
      } catch {
        copy.textContent = "Select it to copy";
      }
    } }, "Copy");
    modal(`Connect ${name}`,
      h("p", {},
        engine.state === "not_installed" && h("span", {}, "Install the provider’s ", h("b", {}, name), " CLI on the computer running Aeon, and make sure ",
          h("code", {}, program), " is on Aeon’s PATH. "),
        engine.state === "unknown" && `${engine.reason ?? "The check did not finish."} `,
        "In a terminal on that computer, run"),
      h("div.advice.command", {}, h("code", {}, command), copy),
      h("p", {}, `Choose ${choose} in the provider’s window, then return here and check again. Keep passwords and codes in that window.`),
      h("div.between", {},
        h("button.button.quiet", { type: "button", onclick: () => dialog.close() }, "Cancel"),
        h("button.button.primary", { type: "button", onclick: () => {
          dialog.close();
          look(found?.check ?? null);
        } }, icon("again", 15), "Check again")));
  }

  /** The agents a skip moves so that they can run, in words; empty when none moves. */
  function repairs() {
    const repair = found?.repair ?? {};
    return ["orchestrator", "card"].filter((role) => repair[`${role}_engine`]).map((role) =>
      `${role === "card" ? "the card agent" : "the orchestrator"} to ${agentLabel(repair, role)}`);
  }

  function confirmLeave() {
    const unsettled = found?.state === "first_run" || found?.state === "offer";
    const moves = firstRun() ? repairs() : [];
    const stuck = firstRun() && ready().length === 0;
    const act = h("button.button.primary", { type: "button", onclick: async () => {
      act.disabled = true;
      try {
        if (moves.length > 0) await put("/api/settings", found.repair);
        if (unsettled) await settle(firstRun() ? "skipped" : "dismissed");
      } catch (err) {
        act.disabled = false;
        return toast(`Could not ${firstRun() ? "skip setup" : "close setup"}: ${err.message}`, "error");
      }
      dialog.close();
      finish(firstRun() ? "Setup skipped. Run it any time from Profile." : null);
    } }, firstRun() ? "Skip setup" : "Discard edits");
    modal(firstRun() ? "Skip setup?" : "Discard your edits?",
      h("p", {}, firstRun()
        ? "Aeon keeps its defaults and leaves the profile and card preferences as they are. You can run setup from Profile."
        : "Your saved settings stay as they are."),
      moves.length > 0 && h("p", {}, `The default agents use Claude Code, which can’t run here. Skipping moves ${moves.join(" and ")}, so they can work.`),
      stuck && h("p", {}, "No agent is signed in yet, so the orchestrator can’t answer until one is."),
      voice && (voice.ready || installing(voice)) && h("p", {}, "Voice setup is separate and is kept."),
      h("div.between", {}, h("button.button", { type: "button", onclick: () => dialog.close() }, "Go back"), act));
  }

  /** Setup is over: forget the draft and go where the operator works next. */
  function finish(note) {
    const first = found?.state === "first_run";
    kept = null;
    data = null;
    if (note) toast(note);
    window.location.hash = first ? "#/chat" : "#/profile";
  }

  // ---- Steps -------------------------------------------------------------------------

  function accounts() {
    const count = ready().length;
    const known = found ? engines() : ENGINE_IDS.map((id) => ({ id, state: null }));
    const rows = known.map((engine) => {
      const state = engine.state;
      const line = { ready: "Signed in", not_signed_in: "Not signed in", not_installed: "Not installed", unknown: engine.reason || "Check did not finish" }[state] ?? "Checking…";
      const action = { not_signed_in: "Sign in", not_installed: "Set up", unknown: "Help" }[state];
      return h("div.row", { dataset: { state: state ?? "checking" } }, logo(engine.id),
        h("div.grow", {}, h("h3", {}, ENGINE_NAMES[engine.id] ?? engine.id), h("small", {}, line)),
        state === "ready" && h("div.row.ok", {}, icon("succeeded", 18), "Ready"),
        state === null && signal("thinking"),
        action && h("button.button", { type: "button", dataset: { key: `sign-${engine.id}` }, onclick: () => signIn(engine) }, action));
    });
    const words = ["no", "one", "two", "three"];
    return [
      h("h1", { tabindex: "-1" }, found && count === 0 ? "Connect an account" : "Welcome to Aeon"),
      h("p.intro.led", {}, found && count === 0
        ? "Sign in to one agent on the computer running Aeon. You can add more later or explore without one."
        : "Tell Aeon what you want to get done. It coordinates agents and brings changes in direction to your Inbox for approval."),
      h("ol.flow", { "aria-label": "How Aeon works" },
        h("li", {}, icon("chat", 16), h("b", {}, "You ask"), h("small", {}, "in Chat")),
        h("li", {}, icon("agents", 16), h("b", {}, "Agents work"), h("small", {}, "in parallel")),
        h("li", {}, icon("inbox", 16), h("b", {}, "You decide"), h("small", {}, "in the Inbox"))),
      h("div.between.heading", {}, h("h3", {}, "Agent accounts"),
        h("button.inline.muted", { type: "button", disabled: checking, dataset: { key: "check" }, onclick: () => look(found?.check ?? null) },
          icon("again", 15), checking ? "Checking…" : "Check again")),
      h("div.accounts", { "aria-busy": String(checking) }, rows),
      failure && h("p.problem", { role: "alert" }, failure),
      found && hint(count > 0
        ? `Aeon found ${words[count] ?? count} compatible login${count === 1 ? "" : "s"} on this host. Plan limits and model access can vary.`
        : "Use a subscription login. Keep API keys and passwords out of chat."),
      found && count === 0 && h("div.advice.margin", {}, "Choose ", h("b", {}, "Sign in"), " for terminal instructions, then check again."),
      dos(0),
    ];
  }

  function choose(change) {
    data.touched = true;
    setDraft({ ...data.draft, ...change });
    paint();
  }

  function chooseEngine(engine) {
    const draft = data.draft;
    data.picks[draft.orchestrator_engine] = { model: draft.orchestrator_model, effort: draft.orchestrator_effort };
    const pick = found.advice?.orchestrator;
    const before = data.picks[engine.id];
    const model = before?.model ?? (pick?.engine === engine.id && pick.model ? pick.model : engine.models[0] ?? "");
    const wanted = before?.effort ?? draft.orchestrator_effort;
    const effort = engine.efforts.includes(wanted) ? wanted : engine.efforts.includes("high") ? "high" : engine.efforts.at(-1) ?? "high";
    choose({ orchestrator_engine: engine.id, orchestrator_model: model, orchestrator_effort: effort });
  }

  function orchestrator() {
    const draft = data.draft;
    const engine = engineOf(draft.orchestrator_engine);
    const pick = found.advice?.orchestrator;
    const models = engine?.models ?? [];
    const efforts = engine?.efforts?.length ? engine.efforts : EFFORTS;
    const wait = { not_signed_in: "Sign in", not_installed: "Set up", unknown: "Check" };
    const model = custom
      ? [h("input.field", { id: "setup-model", value: draft.orchestrator_model, placeholder: "Model name", maxlength: "128", spellcheck: "false",
        dataset: { key: "model" }, oninput: (event) => {
          data.touched = true;
          data.draft = { ...data.draft, orchestrator_model: event.target.value.trim() };
          work = null;
          paintFooter();
        } }),
      models.length > 0 && h("button.ref", { type: "button", onclick: () => choose({ orchestrator_model: models[0] }) }, "See suggestions")]
      : [h("select.field", { id: "setup-model", dataset: { key: "model" }, onchange: (event) => {
        if (event.target.value) return choose({ orchestrator_model: event.target.value });
        custom = true;
        data.touched = true;
        data.draft = { ...data.draft, orchestrator_model: "" };
        paint();
        article.querySelector("#setup-model")?.focus();
      } },
      models.map((name) => h("option", { value: name, selected: name === draft.orchestrator_model },
        pick?.engine === engine.id && pick.model === name ? `${name}   ·   Recommended` : name)),
      h("option", { value: "" }, "Other model…"))];
    const suggested = pick?.model && !(pick.engine === draft.orchestrator_engine && pick.model === draft.orchestrator_model && pick.effort === draft.orchestrator_effort);
    return [
      h("h1", { tabindex: "-1" }, "Choose your orchestrator"),
      h("p.intro", {}, "This is the agent you talk to in Chat. It plans the work, delegates tasks and checks the results."),
      h("div.label", {}, "Engine"),
      h("div.segmented", { role: "group", "aria-label": "Engine" }, engines().map((option) => h("button", {
        type: "button", "aria-pressed": String(option.id === draft.orchestrator_engine), dataset: { key: `engine-${option.id}` },
        disabled: option.state !== "ready" && option.id !== draft.orchestrator_engine, onclick: () => chooseEngine(option),
      }, ENGINE_NAMES[option.id] ?? option.id, option.state !== "ready" && ` · ${wait[option.state]}`))),
      engine && engine.state !== "ready" && h("p.problem", {}, `${ENGINE_NAMES[engine.id]} can’t run here yet, so the orchestrator won’t answer on it. ${engine.reason ?? ""}`),
      h("label.label.margin", { for: "setup-model" }, "Model"), ...model,
      found.catalog_error && models.length === 0 && h("p.hint", {}, "Aeon could not list this engine’s models. Type the name of one your plan includes."),
      h("div.label.margin", {}, "Thinking level"),
      h("div.segmented", { role: "group", "aria-label": "Thinking level" }, efforts.map((effort) => h("button", {
        type: "button", "aria-pressed": String(effort === draft.orchestrator_effort), dataset: { key: `effort-${effort}` },
        onclick: () => choose({ orchestrator_effort: effort }),
      }, effort))),
      h("p.hint", {}, EFFORT_NOTES[draft.orchestrator_effort] ?? ""),
      pick?.model && h("div.advice.margin", {}, h("b", {}, `${ENGINE_NAMES[pick.engine]} is ready.`),
        ` We suggest ${pick.model} with ${pick.effort} effort for planning. `,
        suggested && h("button.ref", { type: "button", dataset: { key: "suggested" }, onclick: () => {
          data.picks = {};
          choose({ orchestrator_engine: pick.engine, orchestrator_model: pick.model, orchestrator_effort: pick.effort });
        } }, "Use recommendation")),
      hint("Change this later in Chat. Switching engines starts a fresh conversation on the next turn."),
      dos(1),
    ];
  }

  // The box to try dictation in outlives repaints: a recording under way is not cut off.
  let tryBox = null;
  function tryDictation() {
    if (tryBox) return tryBox.element;
    const field = h("textarea", { rows: "2", "aria-label": "Try dictation", placeholder: "Tap the microphone and say something. Nothing here is sent." });
    const mic = dictation(field);
    tryBox = { mic, element: h("form.try", { onsubmit: (event) => event.preventDefault() }, field, h("div.between", {}, h("small", {}, "Only a test. Your words stay in this box."), mic.control), mic.note) };
    return tryBox.element;
  }

  function voiceStep() {
    const host = voice?.host || "the Aeon host";
    const busy = installing(voice);
    const share = voice ? total(voice.parts, "have") / Math.max(1, total(voice.parts, "bytes")) : 0;
    const left = voice ? megabytes(total(voice.parts, "bytes") - total(voice.parts, "have")) : 0;
    const begun = voice?.parts.some(({ have, bytes }) => have > 0 && have < bytes);
    const act = (request) => () => watchVoice(request);
    const wave = h("div.wave", { dataset: { live: String(busy) } }, Array.from({ length: 70 }, (_, bar) => {
      const el = h("i");
      el.style.height = `${Math.round(5 + Math.sin((bar * Math.PI) / 69) ** 2 * (16 + 57 * (Math.cos(bar * 0.39) * Math.cos(bar * 2.4)) ** 2))}px`;
      el.style.animationDelay = `${-bar * 0.19}s`;
      return el;
    }));
    let panel;
    if (!voice) panel = [h("h3.centered", {}, "Voice dictation"), h("small", {}, "Aeon could not check voice setup. You can set it up later from the microphone in Chat.")];
    else if (voice.ready) panel = [h("h3.centered", {}, icon("succeeded", 18), "Whisper is ready"), tryDictation()];
    else if (voice.unsupported) panel = [h("h3.centered", {}, "Voice dictation"), h("small", {}, voice.unsupported.replaceAll("`", ""))];
    else if (busy) {
      const bar = h("div.meter", { role: "progressbar", "aria-label": "Installing Whisper", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(Math.round(share * 100)) }, h("i"));
      bar.firstChild.style.transform = `scaleX(${share})`;
      panel = [h("div.row.centered", {}, bar, h("button.button", { type: "button", dataset: { key: "voice" }, onclick: act(() => del("/api/dictation/setup")) }, "Stop")),
        h("small", {}, voice.job.status === "checking" ? `Checking that Whisper runs on ${host}` : `Installing Whisper on ${host} · ${Math.round(share * 100)}%`)];
    } else {
      panel = [h("h3.centered", {}, "Voice dictation", tag()),
        h("button.button.primary", { type: "button", dataset: { key: "voice" }, onclick: act(() => post("/api/dictation/setup")) }, icon("download"),
          voice.job.status === "failed" ? "Try again" : begun ? `Resume download · ${left} MB left` : `Install Whisper · ${left} MB`),
        voice.job.status === "failed" && h("small.problem", { role: "alert" }, voice.job.error),
        h("small", {}, "English · Up to two minutes per recording")];
    }
    return [
      h("h1", { tabindex: "-1" }, "Speak your next message"),
      h("p.intro", {}, "Dictate in Chat or reply to an Inbox card. Aeon adds the words to your draft so you can edit them before sending."),
      h("div.voice", {}, wave, ...panel),
      h("h3.margin", {}, "How to use it"),
      h("p.hint", {}, "Tap the mic or press ", h("kbd", {}, KEY), " to start and again to stop. Hold to talk. Press ", h("kbd", {}, "Esc"), " to discard."),
      hint("Audio goes to ", h("b", {}, host), ", your Aeon host, for transcription. Recordings are discarded. Avoid dictating secrets."),
      dos(2),
    ];
  }

  function toggle(key, label) {
    const on = data.draft[key.startsWith("card_") ? "cards" : "profile"].includes(SWITCHES[key]);
    return h("button.toggle", { type: "button", "aria-pressed": String(on), dataset: { key, fresh: String(fresh === key) }, onclick: () => {
      fresh = key;
      setDraft(withSwitch(data.draft, key, !on));
      paint();
    } }, h("span.box", {}, on && icon("check", 14)), label);
  }

  function inbox() {
    const draft = data.draft;
    const style = styleOf(draft.cards);
    const on = (key) => draft.cards.includes(SWITCHES[key]);
    const appears = (key) => ({ dataset: { fresh: String(fresh === key) } });
    const option = (id, title, line, recommended) => h("button.choice", {
      type: "button", "aria-pressed": String(style === id), dataset: { key: `style-${id}` }, onclick: () => {
        fresh = "style";
        setDraft({ ...data.draft, cards: withStyle(data.draft.cards, id) });
        paint();
      },
    }, h("div.between", {}, h("b", {}, title), recommended && tag()), h("small", {}, line));
    const text = h("textarea.field", { rows: "4", "aria-label": "Card preferences", spellcheck: "false", dataset: { key: "cards-text" }, oninput: (event) => {
      data.draft = { ...data.draft, cards: event.target.value };
      work = null;
    }, onchange: () => paint() });
    text.value = draft.cards;
    return [
      h("h1", { tabindex: "-1" }, "What makes a useful card?"),
      h("p.intro", {}, "Your Inbox is where you decide what happens next. Choose an option, ask a question or answer in your own words."),
      h("div.pair", {}, option("high_level", "High-level", "Lead with the decision.", true), option("technical", "Technical", "Include implementation and tests.", false)),
      h("div.row.wrap.toggles", {}, toggle("card_visual", "Visual"), toggle("card_pros_cons", "Pros and cons"), toggle("card_before_after", "Before and after")),
      h("div.sample.margin", {},
        h("div.between", {}, h("small.row", {}, icon("direction", 15), "Direction · Sample card"), h("small.mono", {}, "#24")),
        h("h2", {}, "Load recent projects first?"),
        h("p", { dataset: { fresh: String(fresh === "style") } }, style === "technical"
          ? "Fetch the latest 20 projects on launch and defer the rest. The cold-start test fell from 2.4 s to 0.8 s."
          : "Show the 20 most recent projects first. The app opens faster, and older projects are still a click away."),
        on("card_visual") && h("div.figure", appears("card_visual"),
          h("div.mini", { role: "img", "aria-label": "Sample load times for seven runs before and seven after" },
            [90, 82, 88, 97, 80, 84, 86, 33, 24, 31, 25, 28, 34, 25].map((height, bar) => {
              const el = h("i");
              el.style.height = `${height}%`;
              el.style.setProperty("--i", bar);
              return el;
            })),
          h("div.between", {}, h("small", {}, "All projects · 2.4 s"), h("small.accent", {}, "Recent first · 0.8 s"))),
        on("card_pros_cons") && h("p.sub", appears("card_pros_cons"), h("b", {}, "Pro"), "  Faster startup   ·   ", h("b", {}, "Con"), "  One extra click for older work"),
        on("card_before_after") && h("p.sub", appears("card_before_after"), "Before   All projects → After   20 recent projects"),
        h("div.row.wrap.options", {}, tag("Recent first · Recommended"), h("small", {}, "Keep all projects"))),
      h("details.own", {}, h("summary", {}, "Edit the text the card agent reads"), text),
      hint("Only card agents see these preferences. Keep project rules in the project profile."),
      dos(3),
    ];
  }

  function profile() {
    const name = h("input", { type: "text", "aria-label": "What Aeon should call you", placeholder: "your name", maxlength: "40", autocomplete: "off",
      dataset: { key: "name" }, oninput: () => {
        setDraft({ ...data.draft, profile: withName(data.draft.profile, name.value) });
        sync(name);
      } });
    const text = h("textarea.field", { id: "setup-profile", rows: "4", placeholder: "Lead with the result. Flag anything I need to decide.",
      spellcheck: "true", dataset: { key: "profile-text" }, oninput: () => {
        setDraft({ ...data.draft, profile: text.value });
        sync(text);
      } });
    const called = h("label.toggle.named", {}, h("span.box", {}), "Call me", name);
    const chips = [["profile_concise", "Concise"], ["profile_bullets", "Bullet points"], ["profile_plain", "Plain language"]];
    const row = h("div.row.wrap.toggles", {});
    /** The chips and the boxes show one text: whichever was typed in stays as typed. */
    function sync(typed) {
      row.replaceChildren(...chips.map(([key, label]) => toggle(key, label)), called);
      const known = nameIn(data.draft.profile);
      if (typed !== name) name.value = known;
      if (typed !== text) text.value = data.draft.profile;
      called.dataset.on = String(known !== "");
      called.querySelector(".box").replaceChildren(...(known ? [icon("check", 14)] : []));
      paintFooter();
    }
    sync(null);
    return [
      h("h1", { tabindex: "-1" }, "How should Aeon reply?"),
      h("p.intro", {}, "Set the tone across all projects. Pick a phrase or write a few words of your own. You can leave this blank."),
      row,
      h("label.label.margin", { for: "setup-profile" }, "Global profile"), text,
      hint("Keep it short. Leave out secrets, temporary requests and rules for a single project."),
      h("div.advice.margin", {}, h("b", {}, "Later changes"),
        h("p.sub", {}, "The orchestrator can suggest new preferences. You’ll review those in the Inbox when Profile updates is set to “Ask for approval”.")),
      dos(4),
    ];
  }

  /** A text as it will be saved, or its lines against the saved one where that has words. */
  function textOrChanges(before, after, empty) {
    if (normalize(before).trim() === "" || normalize(before) === after) return h("p", {}, after || empty);
    return h("div.changes", {}, lineChanges(before, after).map(({ text, kind }) =>
      h(`div${kind === "same" ? "" : `.${kind}`}`, {}, kind === "remove" && h("span.sr", {}, "Removed: "),
        kind === "add" && h("span.sr", {}, "Added: "), text || " ")));
  }

  function review() {
    const draft = data.draft;
    const base = data.base;
    const was = (role) => !firstRun() && agentLabel(base.settings, role) !== agentLabel(draft, role)
      && h("small", {}, `Was ${agentLabel(base.settings, role)}`);
    const status = (part) => {
      const state = work?.state[part];
      const note = work?.notes[part];
      return [
        state === "saving" && h("small.saving", {}, signal("thinking"), "Saving…"),
        state === "saved" && h("small.saved", {}, icon("check", 14), "Saved"),
        note && h("small.problem", { role: "alert" }, state === "failed" ? `Not saved: ${note}` : note),
      ];
    };
    const rows = [
      ["Accounts", [h("p", {}, ready().map((engine) => ENGINE_NAMES[engine.id]).join(", ") || "No login")]],
      ["Orchestrator", [h("p", {}, agentLabel(draft, "orchestrator")), was("orchestrator"), ...status("settings")]],
      ["Voice", [h("p", {}, voiceLine())]],
      ["Inbox", [textOrChanges(base.cards, draft.cards, "No preferences"), h("p", {}, `Card agent · ${draft.card_model} · ${draft.card_effort}`), was("card"), ...status("cards")]],
      ["Profile", [textOrChanges(base.profile, draft.profile, "No preferences"), ...status("profile")]],
    ];
    return [
      h("h1", { tabindex: "-1" }, "Review your setup"),
      h("p.intro", {}, "Save these choices for future work. You can run setup again from Profile."),
      ...rows.map(([label, content], index) => {
        const row = h("div.review", {}, h("b", {}, label), h("div", {}, content),
          h("button.ref", { type: "button", "aria-label": `Edit ${label}`, disabled: saving, dataset: { key: `edit-${index}` }, onclick: () => {
            editing = true;
            go(index);
          } }, "Edit"));
        row.style.setProperty("--i", index);
        return row;
      }),
      work?.notes.standing && h("p.problem", { role: "alert" }, work.notes.standing),
      hint("Nothing is saved until you choose Save and finish. Each part is saved by itself, so a part that fails can be tried again."),
      dos(5),
    ];
  }

  async function finishSave() {
    if (saving) return;
    if (!data.draft.orchestrator_model.trim()) {
      editing = true;
      await go(1);
      return article.querySelector("#setup-model")?.focus();
    }
    work ??= newWork(data.base, data.draft);
    saving = true;
    const done = await save(work, () => {
      data.draft = work.draft;
      data.base = work.base;
      paint();
    });
    saving = false;
    if (!live) return;
    if (done) return finish(firstRun() ? "Setup saved. Tell the orchestrator what you want done." : "Setup saved.");
    paint();
  }

  // ---- Painting ----------------------------------------------------------------------

  function paintRail() {
    const locked = found !== null && ready().length === 0;
    stepButtons.forEach((button, index) => {
      const past = data?.visited.has(index) && index !== step;
      const mark = button.firstChild;
      if (past !== button.classList.contains("past")) {
        button.classList.toggle("past", past);
        mark.replaceChildren(past ? icon("check", 14) : String(index + 1));
      }
      if (index === step) button.setAttribute("aria-current", "step");
      else button.removeAttribute("aria-current");
      button.disabled = index > 0 && (locked || !data || !found);
      bars[index].classList.toggle("filled", index <= step);
      bars[index].disabled = button.disabled;
    });
    const current = stepButtons[step];
    pill.style.transform = `translateY(${current.offsetTop}px)`;
    pill.style.height = `${current.offsetHeight}px`;
  }

  function paintFooter() {
    const stuck = !data || !found || ready().length === 0;
    const back = step === 0
      ? h("small.row", {}, icon("queued", 16), "2–3 minutes")
      : h("button.button.quiet", { type: "button", disabled: saving, dataset: { key: "back" }, onclick: () => go(step - 1) }, icon("back", 15), "Back");
    let next;
    if (step === 5) {
      const again = work && Object.values(work.state).some((state) => state === "failed" || state === "changed");
      next = h("button.button.primary", { type: "button", disabled: saving, dataset: { key: "next" }, onclick: finishSave },
        saving ? "Saving…" : again ? "Save again" : "Save and finish", !saving && icon("check"));
    } else if (editing) {
      next = h("button.button.primary", { type: "button", dataset: { key: "next" }, onclick: () => go(5) }, "Back to review", icon("arrow"));
    } else {
      const later = step === 2 && voice && !voice.ready && !installing(voice);
      next = h("button.button.primary", { type: "button", disabled: stuck, dataset: { key: "next" }, onclick: () => go(step + 1) },
        later ? "Set up later" : "Continue", !later && icon("arrow"));
    }
    const focused = footer.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    footer.replaceChildren(back, h("div.row", {}, next));
    if (focused) footer.querySelector(`[data-key="${focused}"]:enabled`)?.focus({ preventScroll: true });
  }

  function paint(entering = null) {
    if (!live) return;
    crumb.textContent = STEP_NAMES[step];
    document.title = `${STEP_NAMES[step]} · Setup · Aeon`;
    leaveButton.textContent = found && !firstRun() ? "Cancel" : "Skip setup";
    leaveButton.disabled = !found && !failure;
    const waiting = !data || !found;
    const focused = article.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    const open = article.querySelector("details.own")?.open;
    const build = [accounts, orchestrator, voiceStep, inbox, profile, review][waiting ? 0 : step];
    const parts = build().flat().filter(Boolean);
    parts.forEach((part, index) => part.style.setProperty("--i", Math.min(index, 7)));
    article.replaceChildren(...parts);
    article.className = entering && !still() ? `enter ${entering}` : "";
    article.dataset.step = STEPS[step];
    if (open) article.querySelector("details.own").open = true;
    fresh = null;
    if (focused) article.querySelector(`[data-key="${CSS.escape(focused)}"]`)?.focus({ preventScroll: true });
    paintRail();
    paintFooter();
    aide.update(step, { assistant: found?.assistant ?? null, engines: engines(), engine: data?.draft.orchestrator_engine ?? "" });
  }

  /** Opens step `index` by its address, so that the browser's Back returns to the last one. */
  function go(index) {
    assert(index >= 0 && index < STEPS.length, "setup has six steps");
    const hash = `#/setup/${STEPS[index]}`;
    if (window.location.hash === hash) return show(STEPS[index]);
    window.location.hash = hash;
    return undefined;
  }

  function show(name) {
    let index = Math.max(0, STEPS.indexOf(name));
    wanted = null;
    if (index > 0 && (!data || !found)) [wanted, index] = [name, 0];
    if (index > 0 && ready().length === 0) {
      index = 0;
      window.history.replaceState(null, "", "#/setup/accounts");
    }
    const from = step;
    if (tryBox && index !== 2) {
      tryBox.mic.forget();
      tryBox = null;
    }
    step = index;
    if (index === 5) editing = false;
    data?.visited.add(index);
    aide.open(false);
    paint(index >= from ? "forward" : "back");
    view.scrollTop = 0;
    article.querySelector("h1")?.focus({ preventScroll: true });
    window.clearTimeout(listening);
    if (index === 2) watchVoice();
  }

  if (data) setDraft(data.draft);
  const resized = new ResizeObserver(() => paintRail());
  resized.observe(railNav);
  show(at);
  load();
  look();

  return {
    show,
    leave() {
      live = false;
      window.clearTimeout(looking);
      window.clearTimeout(listening);
      tryBox?.mic.forget();
      resized.disconnect();
      if (dialog.open) dialog.close();
      aide.leave();
      railName.remove();
      railNav.remove();
      document.body.classList.remove("in-setup");
    },
  };
}
