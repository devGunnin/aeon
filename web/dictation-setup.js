// The first press of a dictation control: where a recording goes and what becomes of it, what the
// Aeon host still needs to write speech down, and one button to get it. Installing is the
// daemon's work, so closing the panel, or the page, does not stop it.
import { del, get, post } from "./api.js";
import { KEY, isDictationKey } from "./dictation.js";
import { h, icon } from "./dom.js";

/** How often the panel asks how far an install has come, only while it is open. */
const LOOK_AGAIN = 500;
const MARGIN = 12;

const busy = (standing) => ["downloading", "checking"].includes(standing?.job?.status);
const total = (parts, what) => parts.reduce((sum, part) => sum + part[what], 0);
const megabytes = (bytes) => Math.max(1, Math.round(bytes / 1e6));
const safeLink = (url) => /^https:\/\//.test(url);

/** The host's advice, with `code` set as code. */
function advice(text) {
  return text.split("`").map((piece, at) => (at % 2 ? h("code", {}, piece) : piece));
}

/** What the panel's main button says and does, or null where Aeon cannot help. */
export function offer(standing) {
  if (standing.ready) return { does: "begin", says: "Start dictation" };
  if (standing.unsupported) return null;
  if (busy(standing)) return { does: "stop", says: "Stop" };
  if (standing.job.status === "failed") return { does: "install", says: "Try again" };
  const left = total(standing.parts, "bytes") - total(standing.parts, "have");
  if (left <= 0) return { does: "install", says: "Finish setting up" };
  const begun = standing.parts.some(({ have, bytes }) => have > 0 && have < bytes);
  return { does: "install", says: begun ? `Continue, ${megabytes(left)} MB left` : `Install, ${megabytes(left)} MB` };
}

/** One line on how far setup has come, or null when there is nothing to show. */
export function progress(standing) {
  if (standing.ready || standing.unsupported) return null;
  if (standing.job.status === "checking") return "Checking that Whisper runs on this host";
  const [have, bytes] = [total(standing.parts, "have"), total(standing.parts, "bytes")];
  if (have === 0 && !busy(standing)) return "You can stop and go on later";
  return `${Math.floor(have / 1e6)} of ${megabytes(bytes)} MB`;
}

let panel = null;

/**
 * Opens the panel above `ui`'s control. `begin(standing)` is called when the operator goes on to
 * dictate; on a page from another computer, only once they agreed to send their voice there.
 */
export function openSetup(ui, standing, { remote, begin }) {
  panel ??= createPanel();
  panel.open(ui, standing, remote, begin);
}

/** Closes the panel if it is open for `ui`. True if it was. */
export function closeSetup(ui) {
  return panel?.close(ui) ?? false;
}

function createPanel() {
  const popover = typeof HTMLElement.prototype.showPopover === "function";
  let ui = null;
  let standing = null;
  let failure = null;
  let remote = false;
  let begin = () => {};
  let looking = 0;
  let back = null;
  let drawn = "";

  const title = h("h2", { id: "dictation-setup-title", tabindex: "-1" });
  const where = h("p.dictation-where");
  const parts = h("ul.dictation-parts");
  const fill = h("i");
  const bar = h("div.dictation-bar", {
    role: "progressbar", "aria-label": "Set up", "aria-valuemin": 0, "aria-valuemax": 100,
  }, fill);
  const far = h("p.dictation-far", { role: "status" });
  const refused = h("p.dictation-refused");
  const problem = h("p.dictation-problem", { role: "alert" });
  const agree = h("input", { type: "checkbox", onchange: () => draw() });
  const agreeing = h("span");
  const agreement = h("label.dictation-agree", {}, agree, agreeing);
  const keys = h("p.dictation-keys", {},
    "Press ", h("kbd", {}, KEY), " or tap the microphone to start, and again to add what you said. ",
    "Hold ", h("kbd", {}, KEY), " to talk only while it is down. ", h("kbd", {}, "Esc"), " discards.");
  const touch = h("p.dictation-touch", {}, "Tap the microphone to start, and again to add what you said.");
  const go = h("button.button.primary", { type: "button", onclick: () => act(go.dataset.does) });
  const later = h("button.button.quiet", { type: "button", onclick: () => close(ui, true) }, "Not now");
  const root = h("div.dictation-sheet", {
    role: "dialog", "aria-labelledby": title.id, popover: popover ? "manual" : null, hidden: !popover,
  }, h("div.dictation-head", {}, h("span.dictation-badge", {}, icon("mic", 16)), title), where, parts, bar, far,
  refused, problem, agreement, keys, touch, h("div.dictation-actions", {}, later, go));
  document.body.append(root);

  const isOpen = () => (popover ? root.matches(":popover-open") : !root.hidden);

  async function learn(request) {
    clearTimeout(looking);
    looking = 0;
    try {
      standing = await request();
      failure = null;
    } catch (error) {
      failure = error.message;
    }
    if (!isOpen()) return;
    draw();
    if (!failure && busy(standing)) looking = setTimeout(learn, LOOK_AGAIN, () => get("/api/dictation"));
  }

  async function act(does) {
    if (does === "begin") {
      if (remote && !agree.checked) return;
      const ready = standing;
      const then = begin;
      close(ui, true);
      return then(ready);
    }
    go.disabled = true;
    const request = { install: () => post("/api/dictation/setup"), stop: () => del("/api/dictation/setup") }[does]
      ?? (() => get("/api/dictation"));
    await learn(request);
    go.disabled = false;
    draw();
  }

  function partRow({ what, from, bytes, have }) {
    const here = have >= bytes;
    return h("li", { dataset: { here: String(here) } },
      h("span.dictation-what", {}, what),
      h("span.dictation-size", {}, here ? icon("check", 15) : `${megabytes(bytes)} MB`),
      safeLink(from) && h("a", { href: from, target: "_blank", rel: "noreferrer" }, from.replace("https://", "")));
  }

  function draw() {
    if (!isOpen() || !standing) return;
    const host = standing.host || "the Aeon host";
    title.textContent = standing.ready ? "Dictate into the chat" : "Set up dictation";
    where.replaceChildren(
      "Whisper writes down what you say on ", h("strong", {}, host), ", the computer running Aeon. ",
      remote
        ? `This page comes from ${location.host}, so your voice goes there over the network. `
        : "If you opened Aeon through a tunnel, your voice goes through it to that computer. ",
      "Recordings are not kept, and no one else gets them. You edit the words before you send them.",
    );
    agreeing.textContent = `Send my voice to ${host} to be written down`;
    agreement.hidden = !remote || !standing.ready;
    // Rebuilt only when a part arrived, so that a link being read or tabbed to stays put.
    const now = JSON.stringify([standing.ready, standing.parts.map(({ have, bytes }) => have >= bytes)]);
    if (now !== drawn) {
      parts.replaceChildren(...(standing.ready ? [] : standing.parts.map(partRow)));
      drawn = now;
    }
    parts.hidden = standing.ready;
    const line = progress(standing);
    const share = total(standing.parts, "have") / Math.max(1, total(standing.parts, "bytes"));
    fill.style.transform = `scaleX(${share})`;
    bar.setAttribute("aria-valuenow", String(Math.round(share * 100)));
    bar.hidden = line === null;
    far.textContent = line ?? "";
    far.hidden = line === null;
    refused.replaceChildren(...(standing.unsupported && !standing.ready ? advice(standing.unsupported) : []));
    refused.hidden = !refused.hasChildNodes();
    const error = failure ?? (standing.job.status === "failed" ? standing.job.error : "");
    problem.textContent = error;
    problem.hidden = !error;
    const next = failure ? { does: "look", says: "Look again" } : offer(standing);
    go.hidden = !next;
    if (next) {
      go.dataset.does = next.does;
      go.textContent = next.says;
      go.classList.toggle("primary", next.does !== "stop");
      go.disabled = next.does === "begin" && remote && !agree.checked;
    }
    later.textContent = next ? "Not now" : "Close";
    place();
  }

  /** Above the control where it fits, else below it; inside the composer's width. */
  function place() {
    const anchor = ui?.button;
    if (!anchor?.isConnected || !isOpen()) return;
    const box = anchor.getBoundingClientRect();
    const form = ui.form()?.getBoundingClientRect() ?? box;
    const { offsetWidth: width, offsetHeight: height } = root;
    const above = box.top - 10 - height;
    const top = above >= MARGIN ? above : Math.min(box.bottom + 10, innerHeight - MARGIN - height);
    let left = box.left - 14;
    if (left + width > form.right) left = box.right + 14 - width;
    left = Math.min(left, innerWidth - MARGIN - width);
    root.style.left = `${Math.round(Math.max(MARGIN, left))}px`;
    root.style.top = `${Math.round(Math.max(MARGIN, top))}px`;
    root.dataset.side = top === above ? "above" : "below";
  }

  function outside(event) {
    if (!root.contains(event.target) && !ui?.button.contains(event.target)) close(ui, false);
  }

  function follow() {
    if (!ui?.button.isConnected) close(ui, false);
    else place();
  }

  // The page listens for keys of its own: these are not for it. Its key starts dictating here.
  root.addEventListener("keydown", (event) => {
    event.stopPropagation();
    if (!isDictationKey(event)) return;
    event.preventDefault();
    if (!event.repeat && go.dataset.does === "begin" && !go.disabled) act("begin");
  });

  function open(to, found, far, then) {
    if (ui && ui !== to) close(ui, false);
    [ui, standing, remote, begin, failure] = [to, found, far, then, null];
    back = document.activeElement;
    agree.checked = false;
    if (popover) root.showPopover();
    else root.hidden = false;
    ui.button.setAttribute("aria-expanded", "true");
    drawn = "";
    draw();
    title.focus({ preventScroll: true });
    document.addEventListener("pointerdown", outside, true);
    addEventListener("resize", follow);
    addEventListener("scroll", follow, true);
    if (busy(standing)) learn(() => get("/api/dictation"));
  }

  /** Closes the panel if it is open for `from`; `refocus` puts the caret back where it was. */
  function close(from, refocus) {
    if (!from || from !== ui || !isOpen()) return false;
    clearTimeout(looking);
    looking = 0;
    document.removeEventListener("pointerdown", outside, true);
    removeEventListener("resize", follow);
    removeEventListener("scroll", follow, true);
    const inside = root.contains(document.activeElement);
    if (popover) root.hidePopover();
    else root.hidden = true;
    ui.button.setAttribute("aria-expanded", "false");
    if (refocus || inside) {
      const target = back?.isConnected && back !== document.body ? back : ui.button;
      if (target.isConnected) target.focus({ preventScroll: true });
    }
    ui = null;
    return true;
  }

  return { open, close };
}
