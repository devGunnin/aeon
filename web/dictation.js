// Voice dictation for the chat boxes: a microphone among the composer's tools that opens into the
// voice it hears, and the words put into the box as text to edit and send. Only this control and
// its key load with the page; the microphone, setup and recording code load on first use.
import { assert, h, icon, signal } from "./dom.js";

/** Holding the key this long makes it push-to-talk: letting go ends the recording, or calls off
 *  one that has not begun to listen yet. Leaving Aeon with the key down does the same however
 *  long it was held, since the key then comes up where Aeon cannot see it. */
const HOLD_MS = 450;
/** A note without a choice in it goes away by itself after this. */
const NOTE_MS = 7000;
const mac = /Mac|iPhone|iPad/.test(globalThis.navigator?.platform ?? "");
/** The key, as it is written where it is shown. */
export const KEY = mac ? "⌃M" : "Ctrl+M";

/** Every dictation control on the page, and the one Ctrl+M went to last. */
const controls = new Set();
let lastUsed = null;
/** While Ctrl+M is down: the control it went to, when, and whether it began a recording, at once
 *  or once the words on their way are in. */
let held = null;
let session = null;
/** The session module once it has loaded. */
let loaded = null;

function load() {
  session ??= import("./dictation-session.js").then((module) => (loaded = module), (error) => {
    session = null;
    throw error;
  });
  return session;
}

/** Control and M: it types nothing, so it works with the caret in a box. */
export function isDictationKey({ key, code, ctrlKey, altKey, metaKey, shiftKey }) {
  // A layout without Latin letters still has the key where M is.
  const letter = key > "~" ? code.replace("Key", "") : key;
  return ctrlKey && !altKey && !metaKey && !shiftKey && letter.toLowerCase() === "m";
}

/** Puts `words` where the caret was when the recording began if the box is as it was then,
 *  else at the end. Spaces are added only where the words would touch other text. In the box with
 *  the caret, they go in as typing does, so that Ctrl+Z takes them back. */
export function insertWords(field, words, mark) {
  assert(typeof words === "string" && words.trim() !== "", "only words are inserted");
  const { value, selectionStart, selectionEnd } = field;
  const same = mark?.value === value;
  const [start, end] = same ? [mark.start, mark.end] : [value.length, value.length];
  const before = value.slice(0, start);
  const after = value.slice(end);
  const lead = before && !/[\s([{"'“‘/]$/.test(before) ? " " : "";
  const trail = after && !/^[\s.,;:!?)\]}"'”’]/.test(after) ? " " : "";
  const text = lead + words + trail;
  const top = field.scrollTop;
  const followed = top + field.clientHeight >= field.scrollHeight - 4;
  const typing = document.activeElement === field;
  if (typing) field.setSelectionRange(start, end);
  if (!typing || !document.execCommand("insertText", false, text)) {
    field.setRangeText(text, start, end);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }
  if (same) {
    const caret = start + lead.length + words.length;
    field.setSelectionRange(caret, caret);
  } else {
    // At the end, the words leave the caret and the view where they were, unless the view
    // followed the end.
    field.setSelectionRange(selectionStart, selectionEnd);
    field.scrollTop = followed ? field.scrollHeight : top;
  }
}

/** Where words said now would go: the caret of a box in use, or its end. */
function markOf(field) {
  const focused = document.activeElement === field;
  const { value } = field;
  return focused
    ? { value, start: field.selectionStart, end: field.selectionEnd, focused }
    : { value, start: value.length, end: value.length, focused };
}

function visible(element) {
  if (!element.isConnected || element.closest("[inert]")) return false;
  if (element.checkVisibility) return element.checkVisibility();
  return element.getClientRects().length > 0;
}

/** The control Ctrl+M is for: the one recording, the one whose box has the focus, else the one
 *  in view. In another box, or a dialog or menu over the page, it is for none. */
function aimed(event) {
  const usable = [...controls].filter((one) => one.usable());
  const busy = usable.find((one) => one.phase() !== "idle");
  if (busy) return busy;
  const at = event.target instanceof Element ? event.target : null;
  const own = at && usable.find((one) => one.holds(at));
  if (own) return own;
  if (at?.closest("input, textarea, select, [contenteditable], dialog, [popover], [role=dialog]")) return null;
  if (usable.includes(lastUsed)) return lastUsed;
  return usable.length === 1 ? usable[0] : null;
}

function onKeyDown(event) {
  if (event.key === "Escape" && !event.isComposing) {
    const busy = [...controls].find((one) => one.escape());
    if (busy) {
      event.preventDefault();
      event.stopPropagation();
    }
    return;
  }
  if (!isDictationKey(event) || event.isComposing) return;
  const control = aimed(event);
  if (!control) return;
  event.preventDefault();
  if (event.repeat) return;
  held = { control, at: performance.now(), began: control.toggle() };
}

function onKeyUp(event) {
  if (!held || !(event.key === "Control" || event.code === "KeyM" || event.key.toLowerCase() === "m")) return;
  const { control, at, began } = held;
  held = null;
  if (began && performance.now() - at >= HOLD_MS) control.finish();
}

/** Aeon is left, for another window or tab, with the key down: it will come up there, unseen.
 *  What the press began ends now, as if let go. A tap was let go before, and goes on. */
function onLeave() {
  if (!held) return;
  const { control, began } = held;
  held = null;
  if (began) control.finish();
}

document.addEventListener("keydown", onKeyDown, true);
document.addEventListener("keyup", onKeyUp, true);
window.addEventListener("blur", onLeave);
document.addEventListener("visibilitychange", () => document.hidden && onLeave());

/**
 * A microphone control that writes into `field`. Place `control` among the composer's tools and
 * `note` under them. `busy()` is true while it records or writes down; `finish()` then ends the
 * recording and puts the words in the box, and listens no more after them. `cancel()` drops the
 * recording and closes the setup panel, for a box that is left. `close()` turns it off for good,
 * and `forget()` takes it off the page's Ctrl+M.
 */
export function dictation(field) {
  assert(field instanceof HTMLTextAreaElement, "dictation writes into a text box");
  const canvas = h("canvas.dictation-wave", { width: 40, height: 18 });
  const word = h("span.dictation-word", {}, "Listening");
  const button = h("button.dictation-button", {
    type: "button", "aria-keyshortcuts": "Control+M", "aria-pressed": "false",
    // The caret stays in the box, and typing goes on there.
    onmousedown: (event) => event.preventDefault(),
    // Loaded on the way to a press, so that the first one starts at once.
    onpointerenter: () => load().catch(() => {}),
    onfocus: () => load().catch(() => {}),
    onclick: () => toggle(),
  },
  h("span.dictation-rest", {}, h("span", {}, icon("mic", 18))),
  h("span.dictation-live", { "aria-hidden": "true" },
    h("span", {}, canvas, signal("thinking"), word, h("i.dictation-stop"))));
  const discard = h("button.icon-button.dictation-discard", {
    type: "button", "aria-label": "Discard recording", title: "Discard recording (Esc)", tabindex: "-1",
    onmousedown: (event) => event.preventDefault(),
    onclick: () => cancel(),
  }, icon("close", 15));
  const said = h("span.dictation-said", { role: "status" });
  const control = h("div.dictation", { dataset: { phase: "idle" } }, button, discard, said);
  const note = h("div.dictation-note", { "aria-live": "polite", hidden: true });
  let phase = "idle";
  /** A press while the words are on their way: listen again once they are in. */
  let again = false;
  /** How many presses were called off: one that was, stops where it got to. */
  let calledOff = 0;
  let closed = false;
  let noteTimer = 0;
  let heardTimer = 0;

  const ui = {
    field, canvas, button,
    form: () => field.form,
    phase: () => phase,
    show,
    tell,
    mark: () => markOf(field),
    insert(words, mark) {
      if (!field.isConnected || closed) return;
      // Back to the box first, so that the words go in as typing does. A touch screen would open
      // its keyboard for it, so there the box is left as it was.
      const away = document.activeElement === document.body || control.contains(document.activeElement);
      if (away && !window.matchMedia("(pointer: coarse)").matches) field.focus({ preventScroll: true });
      insertWords(field, words, mark);
      said.textContent = `Added: ${words}`;
      const form = field.form;
      if (form) {
        clearTimeout(heardTimer);
        form.dataset.heard = "";
        heardTimer = setTimeout(() => delete form.dataset.heard, 900);
      }
    },
    /** Called once a recording is over. A press while it was written down starts the next one,
     *  unless `go` is false because what was said could not be written down. */
    next(go = true) {
      const wanted = again;
      again = false;
      if (go && wanted) toggle();
    },
  };

  function show(next, label) {
    assert(["idle", "starting", "listening", "writing"].includes(next), `dictation has no phase ${next}`);
    if (next !== phase) {
      said.textContent = { idle: "", starting: "", listening: "Listening", writing: "Transcribing" }[next];
    }
    phase = next;
    control.dataset.phase = next;
    const live = next === "listening" || next === "writing";
    const name = {
      idle: "Dictate", starting: "Cancel dictation", listening: "Stop and add what you said", writing: "Transcribing",
    }[next];
    button.setAttribute("aria-label", name);
    button.setAttribute("aria-pressed", String(next === "listening"));
    button.title = `${name} (${KEY})`;
    button.toggleAttribute("aria-busy", next === "starting" || next === "writing");
    word.textContent = label ?? (next === "writing" ? "Transcribing" : "Listening");
    discard.tabIndex = live ? 0 : -1;
    if (!live && control.contains(document.activeElement) && document.activeElement !== button) {
      button.focus({ preventScroll: true });
    }
  }

  /** A line under the tools. Unless it is `lasting` or offers `choices`, it goes by itself. */
  function tell(text = "", tone = "note", choices = [], lasting = false) {
    clearTimeout(noteTimer);
    note.hidden = !text;
    note.dataset.tone = tone;
    note.replaceChildren(...(text ? [h("span", {}, text)] : []), ...choices.map(({ label, run }) =>
      h("button", { type: "button", onclick: () => { tell(); run(); } }, label)));
    if (text && !lasting && choices.length === 0) {
      noteTimer = setTimeout(() => tell(), tone === "error" ? 2 * NOTE_MS : NOTE_MS);
    }
  }

  /** A press of the key or the button. True if it begins a recording, at once or once the words
   *  on their way are in: a held key let go ends that one. */
  function toggle() {
    if (closed || !field.isConnected) return false;
    lastUsed = self;
    if (phase === "writing") {
      again = !again;
      said.textContent = again ? "Listening again once this is written down" : "";
      return again;
    }
    if (phase === "starting") {
      cancel();
      return false;
    }
    if (phase === "listening") {
      loaded.stop(ui);
      return false;
    }
    for (const other of controls) if (other !== self && other.busy()) other.finish();
    start();
    return true;
  }

  // Starting from the press on, also while its code is still on the way: a second press, a key
  // let go, Aeon left with the key down, Esc or leaving the box calls it off.
  async function start() {
    show("starting");
    const off = calledOff;
    let module;
    try {
      module = await load();
    } catch (error) {
      if (off !== calledOff) return;
      show("idle");
      tell(`Dictation could not load: ${error.message}`, "error");
      return;
    }
    if (off !== calledOff) return;
    if (closed || !field.isConnected) return cancel();
    module.press(ui);
  }

  function cancel() {
    if (phase === "idle") return;
    const before = phase;
    calledOff += 1;
    again = false;
    loaded?.cancel(ui);
    show("idle");
    said.textContent = before === "starting" ? "Dictation cancelled" : "Recording discarded";
  }

  const self = {
    phase: () => phase,
    busy: () => phase !== "idle",
    usable: () => !closed && visible(control),
    holds: (element) => Boolean(field.form?.contains(element)),
    toggle,
    /** Escape closes the setup panel first, then drops a recording. False when it did neither. */
    escape() {
      if (loaded?.closeSetup(ui)) return true;
      if (phase === "idle") return false;
      cancel();
      return true;
    },
    // Not by `toggle`: another control's recording ends here, and Ctrl+M stays with the new one.
    // Also where a held key is let go, or Aeon is left with it down: what it began ends, whether
    // or not it listens yet, and a recording asked for while the words were on their way is not
    // begun. Those words still go in.
    finish() {
      if (phase === "listening") loaded.stop(ui);
      else if (phase === "starting") cancel();
      else if (again) {
        again = false;
        said.textContent = "";
      }
    },
  };
  controls.add(self);
  show("idle");

  /** The box is left: nothing goes on listening, and no panel stays open for it. */
  function leave() {
    cancel();
    loaded?.closeSetup(ui);
  }

  return {
    control, note,
    busy: self.busy,
    finish: self.finish,
    cancel: leave,
    close() {
      closed = true;
      leave();
      tell();
      button.disabled = true;
    },
    forget() {
      leave();
      controls.delete(self);
      if (lastUsed === self) lastUsed = null;
    },
  };
}
