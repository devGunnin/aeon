// Setup: seven short steps that check the agent logins, start from a new profile or a pack,
// choose the orchestrator, offer voice, shape the Inbox cards and the profile, and save it all
// at the end through the same endpoints as any edit by hand. Each step says what that part of Aeon does and starts from
// a choice that suits most people, to keep or to change. Nothing is written before the last
// step, and leaving early changes nothing that worked.

import { del, get, post, put } from "./api.js";
import { assert, h, icon, signal, still, toast } from "./dom.js";
import { KEY, dictation } from "./dictation.js";
import { pickPack, readPack } from "./packs.js";
import { createAssistant, mark } from "./setup-assistant.js";
import {
  AGENT_KEYS, CARD_LINES, ENGINE_NAMES, KNOWN_LINES, PROFILE_LINES, STEP, STEPS, STEP_NAMES, agentLabel, applied, fields,
  asks, lineChanges, linesOf, normalize, reverted, starting,
} from "./setup-draft.js";
import { lineList } from "./setup-lines.js";
import { packReview, seeded, startStep } from "./setup-pack.js";
import { CONFLICT, newWork, save, settingNow, settingsOf } from "./setup-save.js";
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
const ADVICE = {
  accounts: ["Sign in with the provider’s own CLI.", "Paste keys or passwords into Aeon."],
  start: ["Read a pack before you save it.", "Expect it to bring logins or chats."],
  orchestrator: ["Give it your strongest model.", "Default to the highest effort."],
  voice: ["Check names and numbers first.", "Dictate passwords or keys."],
  inbox: ["Keep the lines that help you decide.", "Add a rule for one project here."],
  profile: ["Describe lasting habits.", "Write a task here. Use Chat."],
  review: ["Read the text agents will follow.", "Aim for perfect. Edit it later."],
};
const LABEL_NOTES = {
  Engine: "The signed-in account it runs on.",
  Model: "Stronger models plan and check work better.",
  "Thinking level": "How long it reasons before it answers.",
};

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

function dos(name) {
  const [yes, no] = ADVICE[name];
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
  /** What to focus once the page is painted again, when that is not what had the focus. */
  let focusNext = null;
  /** The texts the operator chose to edit as text, by part. */
  const asText = { cards: false, profile: false };
  let work = null;
  let saving = false;
  let looking = 0;
  let listening = 0;
  /** A step asked for before the page could open it. */
  let wanted = null;
  /** The name of a pack being read, and why the last one could not be. */
  let reading = null;
  let packProblem = "";

  // The rail lists the steps while setup is open.
  const pill = h("span.pill");
  const stepButtons = STEP_NAMES.map((name, index) =>
    h("button", { type: "button", onclick: () => go(index) }, h("i", {}, String(index + 1)), h("span", {}, name)));
  const railNav = h("nav.setup-steps", { "aria-label": "Setup steps" }, pill, ...stepButtons);
  const railName = h("p.railname", {}, "Setup");
  rail.querySelector(".brand").after(railName, railNav);
  document.body.classList.add("in-setup");

  const crumb = h("span");
  const leaveButton = h("button.button.quiet", { type: "button", onclick: () => confirmLeave() }, "Skip setup");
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
      // A list the assistant rewrote shows as new, with the parts of the example that follow it.
      const moved = ["cards", "profile"].flatMap((part) =>
        KNOWN_LINES[part].filter((line) => asks(before[part], line) !== asks(change.draft[part], line)));
      if (step !== STEP.review && target !== step) go(target);
      else {
        fresh = { line: "all", ids: moved.map((line) => line.id) };
        paint();
      }
      // Taking it back undoes this change alone: what was typed or chosen since stays.
      return { names: change.names, step: target, undo: () => {
        setDraft(reverted(data.draft, before, change.draft));
        fresh = { line: "all", ids: [] };
        paint();
      } };
    },
    show: (target) => go(target),
    // An answer may change the draft: what is saved is what was read, so saving waits.
    answering: () => paintFooter(),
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
    // A draft that is being saved stays as it is.
    if (!data || !found || saving) return;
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
      // A new home starts from lines that suit most people. A home in use keeps its texts.
      if (data.fresh && firstRun()) {
        for (const part of ["cards", "profile"]) {
          if (data.draft[part].trim() === "") data.draft = { ...data.draft, [part]: starting(part) };
        }
      }
      data.fresh = false;
      follow();
      if (wanted) return show(wanted);
    }
    paint();
    if (step === STEP.voice) watchVoice();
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
    if (step === STEP.voice && installing(voice)) listening = window.setTimeout(watchVoice, LOOK_AGAIN);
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

  /** A skip found an agent's setting changed since its question was put. Nothing was written:
   *  this looks again and puts the question again, with what is saved now. */
  async function askSkipAgain(shown) {
    let answer;
    do {
      if (answer) await new Promise((resolve) => { window.setTimeout(resolve, LOOK_AGAIN); });
      answer = await get("/api/setup");
      if (!live) return;
    } while (answer.checking);
    learned(answer.state);
    found = answer;
    settled();
    if (!dialog.open) return;
    const moved = AGENT_KEYS.filter((key) => answer.repair_base[key] !== shown.repair_base[key]);
    confirmLeave(moved.length > 0
      ? `${moved.length === 1 ? "A setting" : "Settings"} changed elsewhere while this was open: ${moved.map((key) => settingNow(key, answer.repair_base[key])).join("; ")}. Nothing was written over.`
      : "The settings changed elsewhere while this was open. Nothing was written over.");
  }

  function confirmLeave(changed = null) {
    const unsettled = found?.state === "first_run" || found?.state === "offer";
    // What this question says, and what its answer is written from.
    const shown = found;
    const moves = firstRun() ? repairs() : [];
    const stuck = firstRun() && ready().length === 0;
    let written = moves.length === 0;
    const act = h("button.button.primary", { type: "button", onclick: async () => {
      act.disabled = true;
      try {
        // The daemon refuses the move once an agent's setting is no longer what the move was worked out from.
        if (!written) await put("/api/settings", { set: shown.repair, base: shown.repair_base });
        written = true;
        if (unsettled) await settle(firstRun() ? "skipped" : "dismissed");
      } catch (err) {
        let failed = err;
        if (!written && CONFLICT.test(err.message)) {
          try {
            return await askSkipAgain(shown);
          } catch (again) {
            failed = again;
          }
        }
        act.disabled = false;
        return toast(`Could not ${firstRun() ? "skip setup" : "close setup"}: ${failed.message}`, "error");
      }
      dialog.close();
      return finish(firstRun() ? "Setup skipped. Run it any time from Profile." : null);
    } }, firstRun() ? "Skip setup" : "Discard edits");
    modal(firstRun() ? "Skip setup?" : "Discard your edits?",
      changed && h("p.problem", { role: "alert" }, changed),
      h("p", {}, firstRun()
        ? "Aeon keeps its defaults and leaves the profile and card preferences as they are. You can run setup from Profile."
        : "Your saved settings stay as they are."),
      moves.length > 0 && h("p", {}, changed
        ? `Skipping now moves ${moves.join(" and ")}, so they can work.`
        : `The default agents use Claude Code, which can’t run here. Skipping moves ${moves.join(" and ")}, so they can work.`),
      changed && firstRun() && moves.length === 0 && h("p", {}, "Skipping now changes no setting."),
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

  /** Asks for a pack and starts the draft from it. The draft keeps everything else. */
  async function choosePack() {
    const file = await pickPack();
    if (!live) return;
    // A closed picker leaves the choice as it was.
    if (!file) return paint();
    reading = file.name;
    packProblem = "";
    paint();
    try {
      const preview = await readPack(file);
      if (!live || !data) return;
      dropPack();
      const before = data.draft;
      const after = seeded(before, preview);
      setDraft(after);
      data.pack = { name: preview.name, file, preview, before, after };
    } catch (err) {
      packProblem = err.message;
    }
    reading = null;
    if (live) paint();
  }

  /** Takes the pack's part out of the draft: what the operator changed since stays. */
  function dropPack() {
    if (!data.pack) return;
    setDraft(reverted(data.draft, data.pack.before, data.pack.after));
    data.pack = null;
  }

  function start() {
    return startStep({
      pack: data.pack ?? null, reading, problem: packProblem, draft: data.draft,
      choose: choosePack, remove: () => {
        dropPack();
        packProblem = "";
        paint();
      },
      go, dos: dos("start"),
    });
  }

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
        ? `Aeon found ${words[count] ?? count} login${count === 1 ? "" : "s"} on this computer. It works through ${count === 1 ? "it" : "them"} on your own plan and never sees a key or a password.`
        : "Aeon works through the agent programs on this computer, on your own plan. It never sees a key or a password."),
      found && count === 0 && h("div.advice.margin", {}, "Choose ", h("b", {}, "Sign in"), " for terminal instructions, then check again."),
      dos("accounts"),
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
    const label = (name, more = {}) => h(`${more.for ? "label" : "div"}.label${more.margin ? ".margin" : ""}`, more.for ? { for: more.for } : {},
      name, h("small", {}, LABEL_NOTES[name]));
    return [
      h("h1", { tabindex: "-1" }, "Choose your orchestrator"),
      h("p.intro", {}, "The orchestrator is the agent you talk to in Chat. It turns what you ask into tasks, hands them to worker agents, checks their results and brings you the decisions. You can change it at any time from the top of Chat."),
      pick?.model && h("div.advice.pick", { dataset: { on: String(!suggested) } },
        h("div.grow", {}, h("b", {}, "Suggested for this computer"),
          h("p.sub", {}, h("span.what", {}, [ENGINE_NAMES[pick.engine], pick.model, pick.effort].join(" · ")), pick.why ? ` ${pick.why}` : "")),
        suggested
          ? h("button.button", { type: "button", dataset: { key: "suggested" }, onclick: () => {
            data.picks = {};
            choose({ orchestrator_engine: pick.engine, orchestrator_model: pick.model, orchestrator_effort: pick.effort });
          } }, "Use this")
          : h("small.row.ok", { dataset: { key: "suggested-on" } }, icon("succeeded", 18), "In use")),
      label("Engine", { margin: Boolean(pick?.model) }),
      h("div.segmented", { role: "group", "aria-label": "Engine" }, engines().map((option) => h("button", {
        type: "button", "aria-pressed": String(option.id === draft.orchestrator_engine), dataset: { key: `engine-${option.id}` },
        disabled: option.state !== "ready" && option.id !== draft.orchestrator_engine, onclick: () => chooseEngine(option),
      }, ENGINE_NAMES[option.id] ?? option.id, option.state !== "ready" && ` · ${wait[option.state]}`))),
      engine && engine.state !== "ready" && h("p.problem", {}, `${ENGINE_NAMES[engine.id]} can’t run here yet, so the orchestrator won’t answer on it. ${engine.reason ?? ""}`),
      label("Model", { for: "setup-model", margin: true }), ...model,
      found.catalog_error && models.length === 0 && h("p.hint", {}, "Aeon could not list this engine’s models. Type the name of one your plan includes."),
      label("Thinking level", { margin: true }),
      h("div.segmented", { role: "group", "aria-label": "Thinking level" }, efforts.map((effort) => h("button", {
        type: "button", "aria-pressed": String(effort === draft.orchestrator_effort), dataset: { key: `effort-${effort}` },
        onclick: () => choose({ orchestrator_effort: effort }),
      }, effort))),
      h("p.hint", {}, EFFORT_NOTES[draft.orchestrator_effort] ?? ""),
      dos("orchestrator"),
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
      h("p.intro", {}, "Talk instead of typing. Dictate a message in Chat or an answer on an Inbox card, and the words land in your draft to edit before you send. It is optional, and off until you install it."),
      h("div.voice", {}, wave, ...panel),
      h("h3.margin", {}, "How to use it"),
      h("p.hint", {}, "Tap the mic or press ", h("kbd", {}, KEY), " to start and again to stop. Hold to talk. Press ", h("kbd", {}, "Esc"), " to discard."),
      hint("Audio goes to ", h("b", {}, host), ", your Aeon host, for transcription. Recordings are discarded. Avoid dictating secrets."),
      dos("voice"),
    ];
  }

  /** The text of `part` as the chosen pack started it, or null. */
  const imported = (part) => (data.pack && data.pack.preview.seed[part === "cards" ? "cards" : "global"] != null ? data.pack.after[part] : null);

  /** The list editor of one text, and what a change to it does to the page. */
  function preferences(part, name) {
    const seed = imported(part);
    return lineList({
      part, name, read: () => data.draft[part], suggest: seed === null && (firstRun() || data.draft[part].trim() === ""),
      origin: seed === null ? null : data.pack.name, imported: seed,
      fresh: fresh?.line ?? null, asText: asText[part],
      change(text, about) {
        const known = KNOWN_LINES[part];
        const moved = known.filter((line) => asks(data.draft[part], line) !== asks(text, line));
        fresh = { line: about.fresh ?? null, ids: moved.map((line) => line.id) };
        focusNext = about.focus ?? null;
        setDraft({ ...data.draft, [part]: text });
        paint();
      },
      retype(text) {
        data.draft = { ...data.draft, [part]: text };
        work = null;
      },
      mode(on) {
        asText[part] = on;
        focusNext = `${part}-mode`;
        paint();
      },
    });
  }

  /** Whether the example has something to show: a text that asks for nothing it can show
   *  gets none. */
  const exemplified = (part) => data.draft[part].trim() === "" || KNOWN_LINES[part].some((line) => asks(data.draft[part], line));

  /** Marks a part of an example that a change just now gave its shape. */
  const shaped = (...ids) => ({ dataset: { fresh: String(ids.some((id) => fresh?.ids.includes(id))) } });

  function inbox() {
    const has = (id) => asks(data.draft.cards, CARD_LINES.find((line) => line.id === id));
    const says = has("plain")
      ? ["Show the 20 most recent projects first.", "The app opens faster, and older projects are still a click away."]
      : ["Fetch the latest 20 projects on launch and defer the rest.", "Cold start falls from 2.4 s to 0.8 s."];
    return [
      h("h1", { tabindex: "-1" }, "What makes a useful card?"),
      h("p.intro", {}, "When work needs you, it comes to your Inbox as a card: a plan to approve, a choice between options, a change to merge. A small agent writes each card from the work itself, and these preferences tell it how to write for you."),
      exemplified("cards") && h("div.sample", { "aria-label": "Example card", dataset: { wide: String(has("evidence")) } },
        h("div.between", {}, h("small.row", {}, icon("direction", 15), "Direction · Example card"), h("small.mono", {}, "#24")),
        h("div.told", {},
          h("h2", shaped("lead"), has("lead") ? "Load recent projects first?" : "Loading the project list"),
          h("p", shaped("plain", "short"), says.slice(0, has("short") ? 1 : 2).join(" ")),
          has("technical") && h("p.sub.mono", shaped("technical"), "projects.rs  +38 −12   ·   42 tests passed"),
          has("table") && h("p.sub", shaped("table"), h("b", {}, "Recent first"), "  0.8 s, one more click for old work\n", h("b", {}, "Keep all"), "  2.4 s, nothing changes"),
          has("risk") && h("p.sub", shaped("risk"), h("b", {}, "Risk"), "  Older projects take one more click. Easy to undo."),
          h("div.row.wrap.options", shaped("lead"), has("lead") ? tag("Recent first · Recommended") : h("small", {}, "Recent first"), h("small", {}, "Keep all projects"))),
        has("evidence") && h("div.figure", shaped("evidence"),
          h("div.mini", { role: "img", "aria-label": "Example load times for seven runs before and seven after" },
            [90, 82, 88, 97, 80, 84, 86, 33, 24, 31, 25, 28, 34, 25].map((height, bar) => {
              const el = h("i");
              el.style.height = `${height}%`;
              el.style.setProperty("--i", bar);
              return el;
            })),
          h("div.between", {}, h("small", {}, "Before · 2.4 s"), h("small.accent", {}, "After · 0.8 s")))),
      exemplified("cards") && h("p.caption", {}, "An example of what lines like these do. Your real cards follow every line, your own included."),
      ...preferences("cards", "Card preferences"),
      hint("Only the card agent reads these. Rules for one project belong in that project’s profile."),
      dos("inbox"),
    ];
  }

  function profile() {
    const has = (id) => asks(data.draft.profile, PROFILE_LINES.find((line) => line.id === id));
    const done = has("plain")
      ? `The export button now saves a CSV file${has("terms") ? ", a plain table that any spreadsheet opens" : ""}.`
      : `CSV export is implemented behind the toolbar action, with a streaming serializer and RFC 4180 quoting${has("terms") ? " (the rules for commas and quotes in such files)" : ""}.`;
    const how = has("plain")
      ? "I looked at how export works, added the new format and tried it on a large project."
      : "I traced the export pipeline, added the serializer and covered it with twelve tests, among them a 50 MB fixture.";
    const need = has("result") ? "I need one thing from you: approve the merge in your Inbox." : "The merge is waiting in your Inbox.";
    const said = [...(has("result") ? [done, need] : [how, done, need]),
      ...(has("recommend") ? ["I would merge it today: nothing else depends on it."] : []),
      ...(has("honest") ? ["One test was skipped because it needs a network connection."] : [])];
    const marks = shaped("result", "plain", "honest", "bullets", "terms", "recommend");
    return [
      h("h1", { tabindex: "-1" }, "How should Aeon work with you?"),
      h("p.intro", {}, "Your profile is a short note that the orchestrator reads before every reply, in every project. It is the place for habits that should always hold, such as how to answer you."),
      exemplified("profile") && h("div.sample.reply", { "aria-label": "Example reply" },
        h("small.row", {}, icon("chat", 15), "Chat · Example reply"),
        has("bullets") ? h("ul", marks, said.map((sentence) => h("li", {}, sentence))) : h("p", marks, said.join(" "))),
      exemplified("profile") && h("p.caption", {}, "An example of what lines like these do. Real replies follow every line, your own included."),
      ...preferences("profile", "Profile"),
      hint("Later, the orchestrator can suggest a line when it learns a habit of yours. You approve each one in your Inbox."),
      dos("profile"),
    ];
  }

  /** A text as it will be saved, or its lines against the saved one where that has words. */
  function textOrChanges(before, after, empty) {
    if (normalize(before).trim() === "" || normalize(before) === after) {
      const lines = linesOf(after);
      return lines?.length > 0 ? h("ul.read", {}, lines.map((line) => h("li", {}, line))) : h("p", {}, after || empty);
    }
    // A closing newline is no line to show.
    return h("div.changes", {}, lineChanges(normalize(before).trimEnd(), normalize(after).trimEnd()).map(({ text, kind }) =>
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
      ["accounts", [h("p", {}, ready().map((engine) => ENGINE_NAMES[engine.id]).join(", ") || "No login")]],
      ["start", [...packReview(data.pack ?? null), ...status("pack")]],
      ["orchestrator", [h("p", {}, agentLabel(draft, "orchestrator")), was("orchestrator"), ...status("settings")]],
      ["voice", [h("p", {}, voiceLine())]],
      ["inbox", [textOrChanges(base.cards, draft.cards, "No preferences"), h("p.muted", {}, `Written by the card agent · ${draft.card_model} · ${draft.card_effort}`), was("card"), ...status("cards")]],
      ["profile", [textOrChanges(base.profile, draft.profile, "No preferences"), ...status("profile")]],
    ];
    return [
      h("h1", { tabindex: "-1" }, "Review your setup"),
      h("p.intro", {}, "This is everything setup will save, word for word. Nothing has been saved yet, and every part can be changed later in Chat and Profile."),
      ...rows.map(([name, content], index) => {
        const label = STEP_NAMES[STEP[name]];
        const row = h("div.review", {}, h("b", {}, label), h("div", {}, content),
          h("button.ref", { type: "button", "aria-label": `Edit ${label}`, disabled: saving, dataset: { key: `edit-${name}` }, onclick: () => {
            editing = true;
            go(STEP[name]);
          } }, "Edit"));
        row.style.setProperty("--i", index);
        return row;
      }),
      work?.notes.standing && h("p.problem", { role: "alert" }, work.notes.standing),
      hint("Nothing is saved until you choose Save and finish. Each part is saved by itself, so a part that fails can be tried again."),
      dos("review"),
    ];
  }

  async function finishSave() {
    if (saving) return;
    if (!data.draft.orchestrator_model.trim()) {
      editing = true;
      await go(STEP.orchestrator);
      return article.querySelector("#setup-model")?.focus();
    }
    // An answer on its way could change what the operator has read here.
    if (aide.answering()) return;
    // The save keeps hold of its own work: nothing that happens meanwhile takes it away.
    const job = (work ??= newWork(data.base, data.draft, data.pack?.file ?? null));
    saving = true;
    const done = await save(job, () => {
      if (!data) return;
      data.draft = job.draft;
      data.base = job.base;
      work = job;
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
      button.disabled = saving || (index > 0 && (locked || !data || !found));
      bars[index].classList.toggle("filled", index <= step);
      bars[index].disabled = button.disabled;
    });
    const current = stepButtons[step];
    pill.style.transform = `translateY(${current.offsetTop}px)`;
    pill.style.height = `${current.offsetHeight}px`;
  }

  function paintFooter() {
    const stuck = !data || !found || ready().length === 0;
    const back = step === STEP.accounts
      ? h("small.row", {}, icon("queued", 16), "2–3 minutes")
      : h("button.button.quiet", { type: "button", disabled: saving, dataset: { key: "back" }, onclick: () => go(step - 1) }, icon("back", 15), "Back");
    let next;
    let waiting = null;
    if (step === STEP.review) {
      const again = work && Object.values(work.state).some((state) => state === "failed" || state === "changed");
      const answering = aide.answering();
      next = h("button.button.primary", { type: "button", disabled: saving || answering, dataset: { key: "next" }, onclick: finishSave },
        saving ? "Saving…" : again ? "Save again" : "Save and finish", !saving && icon("check"));
      if (answering) waiting = h("small.muted", { role: "status" }, "The assistant is still answering. Save when its answer is in, or stop it.");
    } else if (editing) {
      next = h("button.button.primary", { type: "button", dataset: { key: "next" }, onclick: () => go(STEP.review) }, "Back to review", icon("arrow"));
    } else {
      const later = step === STEP.voice && voice && !voice.ready && !installing(voice);
      next = h("button.button.primary", { type: "button", disabled: stuck, dataset: { key: "next" }, onclick: () => go(step + 1) },
        later ? "Set up later" : "Continue", !later && icon("arrow"));
    }
    const focused = footer.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    footer.replaceChildren(back, h("div.row", {}, waiting, next));
    if (focused) footer.querySelector(`[data-key="${focused}"]:enabled`)?.focus({ preventScroll: true });
  }

  function paint(entering = null) {
    if (!live) return;
    crumb.textContent = STEP_NAMES[step];
    document.title = `${STEP_NAMES[step]} · Setup · Aeon`;
    leaveButton.textContent = found && !firstRun() ? "Cancel" : "Skip setup";
    leaveButton.disabled = saving || (!found && !failure);
    const waiting = !data || !found;
    const focused = article.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    const steps = { accounts, start, orchestrator, voice: voiceStep, inbox, profile, review };
    const build = steps[waiting ? "accounts" : STEPS[step]];
    const parts = build().flat().filter(Boolean);
    parts.forEach((part, index) => part.style.setProperty("--i", Math.min(index, 7)));
    article.replaceChildren(...parts);
    article.className = entering && !still() ? `enter ${entering}` : "";
    article.dataset.step = STEPS[step];
    fresh = null;
    const wantedFocus = focusNext ?? focused;
    focusNext = null;
    if (wantedFocus) article.querySelector(`[data-key="${CSS.escape(wantedFocus)}"]:not(:disabled)`)?.focus({ preventScroll: true });
    paintRail();
    paintFooter();
    aide.update(step, {
      assistant: found?.assistant ?? null, engines: engines(), engine: data?.draft.orchestrator_engine ?? "", saving, imported: Boolean(data?.pack),
    });
  }

  /** Opens step `index` by its address, so that the browser's Back returns to the last one. */
  function go(index) {
    assert(Number.isInteger(index) && index >= 0 && index < STEPS.length, `setup has no step ${index}`);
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
    // Review stays open while it is being saved, also against the browser's Back.
    if (saving && index !== STEP.review) {
      index = STEP.review;
      window.history.replaceState(null, "", "#/setup/review");
    }
    const from = step;
    if (tryBox && index !== STEP.voice) {
      tryBox.mic.forget();
      tryBox = null;
    }
    step = index;
    if (index === STEP.review) editing = false;
    data?.visited.add(index);
    aide.open(false);
    paint(index >= from ? "forward" : "back");
    view.scrollTop = 0;
    article.querySelector("h1")?.focus({ preventScroll: true });
    window.clearTimeout(listening);
    if (index === STEP.voice) watchVoice();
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
