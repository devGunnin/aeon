// The panel beside setup: what the step is about, a few things to ask for, and a box to ask
// in. An answer changes the form on the page and nothing else: the operator reads the change,
// can take it back, and saves on the last step like every other choice.

import { post } from "./api.js";
import { assert, h, icon, signal, still } from "./dom.js";
import { ENGINE_NAMES, STEPS } from "./setup-draft.js";

const SVG_NS = "http://www.w3.org/2000/svg";
const SESSION = "/api/setup/session";
const ENDED = /setup session has ended/;

/** Per step, by name: what the panel says. */
const GUIDES = {
  accounts: ["Let’s set things up.", "Every step starts from a choice that suits most people. Tell me a little about how you work and I’ll adjust them for you. You review everything before saving."],
  start: ["Two ways in", "A pack carries preferences from another Aeon, never permissions. Whichever way you start, every line stays yours to change."],
  orchestrator: ["The agent you talk to", "The suggestion fits the logins on this computer. Ask for quicker answers or more careful planning and I’ll change it."],
  voice: ["Your voice, your draft", "Try a message like “Show me what’s waiting for my approval.” Check names and numbers before sending."],
  inbox: ["Cards that fit how you decide", "The lines on the left suit most people. Tell me what you need to see before you say yes, and I’ll rewrite them."],
  profile: ["Make it sound like you", "A sentence about how you work is enough. I’ll turn it into lines you can read and change."],
  review: ["Ready when you are", "Read the card and profile text closely. Only what you save carries over. This conversation stays here."],
};
/** The same without an assistant to talk to: only the steps that mention it differ. */
const ALONE = {
  accounts: ["Let’s set things up.", "Every step explains one part of Aeon and starts from a choice that suits most people. Keep it or change it. You review everything before saving."],
  orchestrator: ["The agent you talk to", "The suggestion fits the logins on this computer. Pick medium for quicker answers, or a higher level for more careful planning."],
  inbox: ["Cards that fit how you decide", "The lines on the left suit most people. Take out what you don’t need, reword a line, or add one of your own."],
  profile: ["Make it sound like you", "A line or two is enough. Write each one the way you would say it."],
  review: ["Ready when you are", "Read the card and profile text closely. Only what you save carries over."],
};
/** The steps whose lines came from a pack, with and without the assistant. */
const IMPORTED = {
  inbox: ["Cards that fit how you decide", "These lines came from your pack. Tell me what you need to see before you say yes, and I’ll rewrite them."],
  profile: ["Make it sound like you", "These lines came from your pack. A sentence about how you work now is enough, and I’ll turn it into lines you can read and change."],
};
const IMPORTED_ALONE = {
  inbox: ["Cards that fit how you decide", "These lines came from your pack. Take out what you don’t need, reword a line, or add one of your own."],
  profile: ["Make it sound like you", "These lines came from your pack. Reword a line, take one out, or add one of your own."],
};
const NO_LOGIN = ["Start with a login", "Choose an account on the left. Once you sign in, I can fill in your settings. You can always set them yourself."];

function prompts(name, { engines, engine }) {
  const other = engines.find(({ id, state }) => state === "ready" && id !== engine);
  return {
    accounts: ["I’m new to coding", "I’m an experienced developer", "I mostly check in from my phone"],
    start: ["What is in a pack?", "Can a pack change what agents may do?"],
    orchestrator: ["Favor quicker answers", other ? `Use ${ENGINE_NAMES[other.id]} instead` : "Plan more carefully", "Why this model?"],
    voice: ["How private is dictation?", "What if I skip voice?"],
    inbox: ["I’m not technical. Keep cards simple", "Show me the technical detail", "Make cards as short as you can"],
    profile: ["Be brief and direct", "I’m learning. Explain as you go", "Always tell me the risks"],
    review: ["Make everything shorter", "What will agents read?"],
  }[name];
}

export function mark(size) {
  const svg = document.createElementNS(SVG_NS, "svg");
  for (const [key, value] of Object.entries({ width: size, height: size, viewBox: "0 0 32 32", "aria-hidden": "true" })) {
    svg.setAttribute(key, value);
  }
  svg.classList.add("mark");
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("d", "M1 28 13.5 4h5L6 28zm9 0L20 9l11 19h-5.6L20 18l-5.2 10z");
  const dot = document.createElementNS(SVG_NS, "circle");
  for (const [key, value] of Object.entries({ cx: 20, cy: 26, r: 2.4 })) dot.setAttribute(key, value);
  svg.append(path, dot);
  return svg;
}

/** The illustration: rings that take one shape per step and drift slowly through the next.
 *  It moves faster while an answer is on its way, and not at all where motion is unwanted. */
function orbit() {
  const svg = document.createElementNS(SVG_NS, "svg");
  for (const [key, value] of Object.entries({ viewBox: "-100 -100 200 200", fill: "none", "aria-hidden": "true" })) {
    svg.setAttribute(key, value);
  }
  svg.classList.add("orbit");
  const rings = Array.from({ length: 48 }, (_, index) => {
    const ring = document.createElementNS(SVG_NS, "ellipse");
    ring.setAttribute("opacity", (0.45 + 0.43 * Math.sin((index * Math.PI) / 24 + 1)).toFixed(3));
    return ring;
  });
  svg.append(...rings);
  let [shape, aim, drift, pace, hurry, frame, last] = [0, 0, 0, 1, 1, 0, 0];

  function draw(offset) {
    rings.forEach((ring, index) => {
      const r = (index * Math.PI) / 24;
      ring.setAttribute("rx", (52 + 8 * Math.sin(3 * r + offset)).toFixed(2));
      ring.setAttribute("ry", (24 + 10 * Math.cos(2 * r + offset)).toFixed(2));
      ring.setAttribute("cx", (32 + 7 * Math.cos(3 * r)).toFixed(2));
      ring.setAttribute("transform",
        `rotate(${7.5 * index}) rotate(${(25 + 22 * Math.sin(2 * r + offset)).toFixed(2)} 32 0)`);
    });
  }

  function tick(now) {
    frame = 0;
    if (!svg.isConnected || still()) return draw(aim);
    frame = requestAnimationFrame(tick);
    const passed = Math.min(now - (last || now), 100);
    last = now;
    // Out of sight, as behind Help on a phone, nothing is drawn.
    if (svg.getClientRects().length === 0) return;
    pace += (hurry - pace) * Math.min(1, passed / 500);
    drift += passed * 0.00013 * pace;
    shape += (aim - shape) * Math.min(1, passed / 280);
    draw(shape + drift);
  }

  const run = () => {
    if (!frame) frame = requestAnimationFrame(tick);
  };
  draw(0);
  return {
    element: svg,
    /** The shape of `step`. */
    turn(step) {
      aim = step * 0.45;
      run();
    },
    think(busy) {
      hurry = busy ? 5 : 1;
      run();
    },
    stop() {
      cancelAnimationFrame(frame);
      frame = 0;
    },
  };
}

/**
 * `page` is how the panel reaches the form: `fields()` gives its values, `apply(patch)` makes
 * a change and returns `{ names, step, undo }`, `show(step)` opens a step, and
 * `answering(busy)` tells it when an answer is on its way and when it is in.
 */
export function createAssistant(page) {
  const art = orbit();
  const title = h("h2");
  const words = h("p.muted");
  const guide = h("div.guide", {}, art.element, title, words);
  const talk = h("div.talk", { "aria-live": "polite" });
  const offers = h("div.suggestions");
  const body = h("div.body", {}, guide, talk, offers);
  const field = h("textarea", { rows: "2", "aria-label": "Message setup assistant", placeholder: "Ask, or say how you like to work…" });
  const runs = h("small");
  const send = h("button.icon-button", { type: "submit", "aria-label": "Send", disabled: true }, icon("up", 18));
  const form = h("form.ask", {}, field, h("div.between", {}, runs, send));
  const closed = h("p.advice");
  const hide = h("button.icon-button.compact", { type: "button", "aria-label": "Close assistant", onclick: () => open(false) }, icon("close"));
  const element = h("aside.setup-aide", { "aria-label": "Setup assistant" },
    h("div.topbar", {}, h("h3", {}, mark(20), "Setup assistant"), hide), body, form, closed);

  let live = true;
  let step = 0;
  let standing = null;
  let context = { engines: [], engine: "", imported: false };
  let token = null;
  let pending = null;
  /** The form is being saved: nothing is asked or taken back until it is. */
  let held = false;
  /** `{ question, reply, tone, names, step, undo }`, oldest first. */
  const said = [];

  const usable = () => standing?.available === true;

  function paintGuide(fresh) {
    const name = STEPS[step];
    const alone = standing && !usable();
    const imported = context.imported && (alone ? IMPORTED_ALONE : IMPORTED)[name];
    const [head, text] = standing?.needs_login ? NO_LOGIN : imported || (alone && ALONE[name]) || GUIDES[name];
    title.textContent = head;
    words.textContent = text;
    guide.hidden = said.length > 0 || pending !== null;
    offers.replaceChildren(...(usable() ? prompts(name, context) : []).map((text, index) => {
      const offer = h("button", { type: "button", disabled: pending !== null || held, onclick: () => ask(text) }, text, icon("arrow", 15));
      offer.style.setProperty("--i", index + 2);
      return offer;
    }));
    offers.hidden = !usable();
    if (fresh && !still()) {
      for (const part of [guide, offers]) {
        part.classList.remove("enter");
        void part.offsetWidth;
        part.classList.add("enter");
      }
    }
  }

  function line({ question, reply, tone, names, step: target, undo }, latest) {
    const answer = h("div", {}, h("p", { dataset: { tone } }, reply));
    if (names.length > 0) answer.append(h("small.changed", {}, `Changed: ${names.join(", ")}`));
    if (undo && latest) {
      answer.append(h("div.row", {},
        h("button.ref", { type: "button", onclick: () => {
          open(false);
          page.show(target);
        } }, "See draft"),
        h("button.inline.muted", { type: "button", disabled: held, onclick: () => {
          if (held) return;
          said.pop();
          undo();
          paint();
        } }, "Undo")));
    }
    return [h("div.mine", {}, question), h("div.answer", {}, mark(17), answer)];
  }

  function paint(fresh = false) {
    if (!live) return;
    paintGuide(fresh);
    const lines = said.flatMap((entry, index) => line(entry, index === said.length - 1 && pending === null));
    if (pending) {
      lines.push(h("div.mine", {}, pending.question), h("div.answer.waiting", {}, mark(17),
        h("div", {}, h("p.muted", {}, signal("thinking"), "Thinking…"),
          h("button.inline.muted", { type: "button", onclick: () => pending?.stop.abort() }, "Stop"))));
    }
    talk.replaceChildren(...lines);
    form.hidden = !usable();
    closed.hidden = usable();
    closed.textContent = standing?.needs_login
      ? "Sign in using the provider’s own window. Never paste your login details here."
      : standing?.reason ?? "";
    field.disabled = pending !== null || held;
    field.placeholder = held ? "Saving your setup…" : "Ask, or say how you like to work…";
    send.disabled = pending !== null || held || field.value.trim() === "";
    runs.textContent = usable() ? `${standing.model} · ${ENGINE_NAMES[standing.engine] ?? standing.engine}` : "";
    art.think(pending !== null);
    if (said.length > 0 || pending) body.scrollTop = body.scrollHeight;
  }

  async function answer(question, stop) {
    for (let attempt = 0; ; attempt += 1) {
      token ??= (await post(SESSION, {}, { signal: stop.signal })).token;
      try {
        return await post("/api/setup/agent", { token, text: question, step: STEPS[step], fields: page.fields() },
          { signal: stop.signal });
      } catch (err) {
        if (attempt > 0 || !ENDED.test(err.message)) throw err;
        token = null;
      }
    }
  }

  async function ask(text) {
    const question = text.trim().slice(0, 600);
    if (!question || pending || held || !usable()) return;
    const stop = new AbortController();
    pending = { question, stop };
    field.value = "";
    paint();
    page.answering(true);
    const entry = { question, reply: "", tone: "note", names: [], step, undo: null };
    try {
      const result = await answer(question, stop);
      if (typeof result.unavailable === "string") {
        standing = { available: false, reason: result.unavailable };
        entry.reply = "I can’t help in this session. Your choices on the page are as you left them.";
      } else {
        assert(typeof result.reply === "string" && result.patch && typeof result.patch === "object",
          "the assistant answers with words and changes to the form");
        entry.reply = result.reply;
        if (Object.keys(result.patch).length > 0) Object.assign(entry, page.apply(result.patch));
      }
    } catch (err) {
      entry.tone = "error";
      entry.reply = stop.signal.aborted ? "Stopped. Nothing was changed." : `That didn’t work: ${err.message}.`;
    }
    pending = null;
    if (!live) return;
    said.push(entry);
    paint();
    page.answering(false);
    if (!window.matchMedia("(pointer: coarse)").matches && usable()) field.focus({ preventScroll: true });
  }

  function open(shown) {
    element.classList.toggle("open", shown);
    if (shown) field.focus({ preventScroll: true });
  }

  function end() {
    pending?.stop.abort();
    if (token === null) return;
    // The page may be going away: the request outlives it.
    fetch(SESSION, { method: "DELETE", keepalive: true, headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ token }) }).catch(() => {});
    token = null;
  }

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    ask(field.value);
  });
  field.addEventListener("input", () => {
    send.disabled = pending !== null || held || field.value.trim() === "";
  });
  field.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    ask(field.value);
  });
  element.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && element.classList.contains("open")) open(false);
  });
  const outside = (event) => {
    if (element.classList.contains("open") && !element.contains(event.target) && !event.target.closest("[data-help]")) open(false);
  };
  document.addEventListener("pointerdown", outside, true);
  window.addEventListener("pagehide", end);

  return {
    element,
    /** Whether an answer is on its way. */
    answering: () => pending !== null,
    /** Shows the panel for `to`, a step's index, with what the page knows about the logins
     *  and whether its texts were `imported`, and holds it still while the page is `saving`. */
    update(to, found) {
      const fresh = to !== step || (found.assistant?.available ?? null) !== (standing?.available ?? null);
      held = found.saving === true;
      step = to;
      standing = found.assistant ?? standing;
      context = { engines: found.engines, engine: found.engine, imported: found.imported === true };
      art.turn(step);
      paint(fresh);
    },
    open,
    leave() {
      live = false;
      end();
      art.stop();
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("pagehide", end);
      element.remove();
    },
  };
}
