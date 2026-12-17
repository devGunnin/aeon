// A recording, from the press to its words in the box: the microphone while it listens, the part
// of the sound with speech in it, and the Aeon host writing that down. It loads on first use, so
// none of it is fetched or runs while dictation sits idle.
import { get, post } from "./api.js";
import { openMicrophone } from "./dictation-mic.js";
import { still } from "./dom.js";

/** Samples a second, and samples in one block of sound from the worklet: 40 ms. */
export const RATE = 16_000;
export const BLOCK = 640;
const blocks = (ms) => Math.round((ms / 1000) * (RATE / BLOCK));

/** The most the Aeon host writes down at once: two minutes. The last ten seconds count down. */
const LONGEST = blocks(120_000);
const COUNTDOWN = blocks(10_000);
const TICK = 250;
/** How long the browser can take before its question about the microphone is pointed out. */
const ASKING = 700;
const NOTHING_YET = 8000;
const NOTHING_LONG = 60_000;
const NO_SOUND = 2000;

// What counts as speech. The room is as loud as its quietest moment, speech is three times
// louder, and there is at least a quarter of a second of it. So a recording of silence, or of
// noise that keeps on, is not sent: given either, Whisper makes words up. Noise louder than an
// earlier quiet moment, such as a fan heard after the microphone's first silent blocks, is sent.
const QUIET = 0.003;
const ABOVE_ROOM = 3;
const SPOKEN = blocks(240);
/** Kept from before the first loud block, where a word starts softly, and after the last. */
const LEAD = blocks(480);
const TAIL = blocks(320);
/** The room while listening: its last few seconds, so that the bars follow a room that changes. */
const ROOM = blocks(4000);
/** A voice between two words is still speaking. */
const PAUSE = blocks(700);

const CONSENT = "aeon.dictation.consent";
const CONSENT_VERSION = "1";

/** How dictation stood when last asked, once it was ready: then a press needs no question. */
let known = null;
let consentHere = false;
/** The setup panel's module, once it was needed. */
let setup = null;

/** What each control is doing. `round` counts its presses and cancels, so that what an older
 *  press opened is closed as soon as it arrives. */
const states = new WeakMap();
function stateOf(ui) {
  if (!states.has(ui)) states.set(ui, { round: 0, recording: null, writing: null });
  return states.get(ui);
}

/** Whether the page was opened at a loopback address. A tunnel can still lead to another host. */
export function loopback(hostname = location.hostname) {
  return /^(localhost|127(\.\d{1,3}){3}|\[::1\])$/.test(hostname) || hostname.endsWith(".localhost");
}

export function consented() {
  try {
    return consentHere || localStorage.getItem(CONSENT) === CONSENT_VERSION;
  } catch {
    return consentHere;
  }
}

function consent() {
  consentHere = true;
  try {
    localStorage.setItem(CONSENT, CONSENT_VERSION);
  } catch {
    // Kept for this page only.
  }
}

/** What keeps this browser from dictating here, in words, or null. */
function lacking() {
  if (!window.isSecureContext) {
    return "Dictation needs a secure page: open Aeon over HTTPS, or at a loopback address such as 127.0.0.1.";
  }
  if (!navigator.mediaDevices?.getUserMedia || !window.AudioWorkletNode) {
    return "This browser gives a page no microphone, so it cannot dictate here.";
  }
  return null;
}

/**
 * The part of a recording with speech in it, softly begun and ended, or null when it has none.
 * `heard` holds a block of samples for every level in `levels`.
 */
export function speech(heard, levels) {
  if (levels.length === 0) return null;
  // A short recording can be all speech: until it is long enough to hold a quiet moment, the
  // room is taken to be quiet.
  let room = levels.length < ROOM ? QUIET : Infinity;
  for (const level of levels) room = Math.min(room, level);
  const least = Math.max(QUIET, room * ABOVE_ROOM);
  let first = -1;
  let last = -1;
  let loud = 0;
  levels.forEach((level, at) => {
    if (level <= least) return;
    loud += 1;
    if (first < 0) first = at;
    last = at;
  });
  if (loud < SPOKEN) return null;
  const from = Math.max(0, first - LEAD);
  const to = Math.min(levels.length, last + 1 + TAIL);
  const sound = new Int16Array((to - from) * BLOCK);
  for (let at = from; at < to; at += 1) sound.set(heard[at], (at - from) * BLOCK);
  return sound;
}

// The voice as it is heard: a bar every 80 ms, as tall as it was loud, drawn on one small canvas
// only while the microphone is open.
const BAR = 2;
const STEP = 4;
const PER_BAR = 2;
const EVERY = 80;
/** A quiet room and a raised voice, in decibels. */
const [FAINT, LOUD] = [-52, -14];

/** How tall a bar is for a level, from 0 to 1, as loudness is heard. */
export function height(level) {
  const decibels = 20 * Math.log10(Math.max(level, 1e-6));
  return Math.min(1, Math.max(0, (decibels - FAINT) / (LOUD - FAINT)));
}

function waveform(canvas) {
  const pen = canvas.getContext("2d");
  let bars = [];
  let part = [];
  let latest = 0;
  let frame = 0;
  let count = 0;
  let size = { width: 0, height: 0 };
  let calm = false;
  let colours = {};

  const bar = (x, tall) => {
    const length = Math.max(BAR, tall * size.height);
    pen.beginPath();
    pen.roundRect(x, (size.height - length) / 2, BAR, length, BAR / 2);
    pen.fill();
  };

  function draw(now) {
    frame = requestAnimationFrame(draw);
    pen.clearRect(0, 0, size.width, size.height);
    if (calm) {
      // For who asked for no motion: a level that fills up in place.
      const lit = Math.round(bars.at(-1) * count);
      for (let at = 0; at < count; at += 1) {
        pen.fillStyle = at < lit ? colours.voice : colours.rest;
        bar(at * STEP + 1, at < lit ? 0.5 : 0);
      }
      return;
    }
    const slid = Math.min(1, (now - latest) / EVERY) * STEP;
    bars.forEach((tall, at) => {
      pen.fillStyle = tall > 0 ? colours.voice : colours.rest;
      bar((at + 1) * STEP - slid, tall);
    });
  }

  return {
    /** Takes the level of one block of sound; `speaking` is whether a voice is in it. */
    push(level, speaking) {
      part.push(speaking ? height(level) : 0);
      if (part.length < PER_BAR) return;
      bars = [...bars.slice(1), Math.max(...part)];
      part = [];
      latest = performance.now();
    },
    /** Reads the colours anew: the theme can change while it runs. */
    tint() {
      const style = getComputedStyle(canvas);
      colours = { voice: style.color, rest: style.getPropertyValue("--edge") };
    },
    start() {
      const scale = devicePixelRatio;
      size = { width: canvas.clientWidth, height: canvas.clientHeight };
      [canvas.width, canvas.height] = [size.width * scale, size.height * scale];
      pen.setTransform(scale, 0, 0, scale, 0, 0);
      calm = still();
      count = Math.floor(size.width / STEP);
      bars = Array(count + 1).fill(0);
      part = [];
      this.tint();
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(draw);
    },
    stop() {
      cancelAnimationFrame(frame);
      frame = 0;
    },
  };
}

/** A press of the control: the setup panel the first time, then the microphone. It leaves the
 *  control idle, or listening, or with the panel open. */
export async function press(ui) {
  if (setup?.closeSetup(ui)) return ui.show("idle");
  const lack = lacking();
  if (lack) {
    ui.show("idle");
    return ui.tell(lack, "error");
  }
  const mine = stateOf(ui);
  const round = (mine.round += 1);
  const mark = ui.mark();
  ui.tell();
  if (known && consented()) return listen(ui, round, mark);
  ui.show("starting");
  let standing;
  try {
    standing = await get("/api/dictation");
    setup ??= standing.ready && consented() ? null : await import("./dictation-setup.js");
  } catch (error) {
    if (round !== mine.round) return;
    ui.show("idle");
    return ui.tell(`Dictation could not start: ${error.message}`, "error");
  }
  if (round !== mine.round) return;
  if (standing.ready) known = standing;
  if (standing.ready && consented()) return listen(ui, round, mark);
  ui.show("idle");
  setup.openSetup(ui, standing, {
    remote: !loopback(),
    begin(ready) {
      known = ready;
      consent();
      press(ui);
    },
  });
}

async function listen(ui, round, mark) {
  const mine = stateOf(ui);
  ui.show("starting");
  const asking = setTimeout(() => {
    if (round === mine.round) ui.tell("Your browser is asking whether Aeon may use the microphone.", "note", [], true);
  }, ASKING);
  let microphone;
  try {
    microphone = await openMicrophone({
      onSound: (block) => round === mine.round && hear(ui, block),
      onLost: (why) => round === mine.round && stop(ui, why),
    });
  } catch (error) {
    if (round !== mine.round) return;
    ui.show("idle");
    return ui.tell(error.message, "error");
  } finally {
    clearTimeout(asking);
  }
  if (round !== mine.round) return microphone.close();
  const now = performance.now();
  const wave = waveform(ui.canvas);
  mine.recording = {
    microphone, mark, wave,
    heard: [], levels: [], room: Array(blocks(1000)).fill(QUIET),
    loud: 0, loudAt: -Infinity, began: now, sound: now, spoke: now, said: false, told: "",
    ticking: setInterval(() => tick(ui), TICK),
  };
  ui.tell();
  ui.show("listening");
  wave.start();
}

function hear(ui, { samples, level }) {
  const recording = stateOf(ui).recording;
  if (!recording) return;
  const { heard, levels, room } = recording;
  recording.sound = performance.now();
  heard.push(samples);
  levels.push(level);
  room.push(level);
  if (room.length > ROOM) room.shift();
  const at = levels.length - 1;
  if (level > Math.max(QUIET, Math.min(...room) * ABOVE_ROOM)) {
    recording.loud += 1;
    recording.loudAt = at;
    recording.spoke = recording.sound;
    if (recording.loud >= SPOKEN) recording.said = true;
  }
  recording.wave.push(level, at - recording.loudAt < PAUSE);
  if (levels.length >= LONGEST) stop(ui, "That was two minutes, the most Aeon writes down at once.");
}

/** Says, in a line under the control, what may be wrong while it listens; once, not each tick. */
function tick(ui) {
  const recording = stateOf(ui).recording;
  if (!recording) return;
  const now = performance.now();
  recording.wave.tint();
  const left = LONGEST - recording.levels.length;
  const label = left <= COUNTDOWN ? `${Math.ceil(left / blocks(1000))}s left` : "Listening";
  if (label !== recording.label) ui.show("listening", (recording.label = label));
  if (now - recording.spoke > NOTHING_LONG) {
    return stop(ui, "Nothing was said for a minute, so Aeon stopped listening.");
  }
  const name = recording.microphone.name || "the microphone";
  let worry = "";
  if (recording.microphone.muted() || now - recording.sound > NO_SOUND) worry = `No sound comes from ${name}. Is it muted?`;
  else if (!recording.said && now - recording.began > NOTHING_YET) worry = `Nothing heard yet from ${name}. Is it the right microphone?`;
  if (worry === recording.told) return;
  recording.told = worry;
  ui.tell(worry, "note", [], true);
}

/** Closes the microphone. What it heard is given back. */
function close(mine) {
  const { recording } = mine;
  if (!recording) return null;
  mine.recording = null;
  recording.microphone.close();
  recording.wave.stop();
  clearInterval(recording.ticking);
  return recording;
}

/** Ends the recording and has what was said in it written down. `why` is told when it was not
 *  the operator who ended it. */
export function stop(ui, why = "") {
  const mine = stateOf(ui);
  const recording = close(mine);
  if (!recording) return;
  mine.round += 1;
  if (recording.told) ui.tell();
  const sound = speech(recording.heard, recording.levels);
  if (!sound) {
    ui.show("idle");
    ui.tell(`${why ? `${why} ` : ""}No speech was heard, so nothing was added.`);
    return ui.next();
  }
  if (why) ui.tell(why, "note");
  write(ui, sound, recording.mark);
}

async function write(ui, sound, mark) {
  const mine = stateOf(ui);
  const calls = new AbortController();
  mine.writing?.abort();
  mine.writing = calls;
  ui.show("writing");
  let text;
  try {
    const body = new Blob([sound], { type: "application/octet-stream" });
    ({ text } = await post("/api/dictation/transcribe", body, { signal: calls.signal }));
  } catch (error) {
    if (calls.signal.aborted) return;
    mine.writing = null;
    ui.show("idle");
    ui.next(false);
    if (/not set up/.test(error.message)) known = null;
    return ui.tell(`What you said was not written down: ${error.message}`, "error", [
      { label: "Try again", run: () => ui.phase() === "idle" && write(ui, sound, mark) },
      { label: "Discard", run: () => {} },
    ]);
  }
  if (calls.signal.aborted) return;
  mine.writing = null;
  ui.show("idle");
  if (typeof text === "string" && text.trim()) ui.insert(text.trim(), mark);
  else ui.tell("Whisper heard no words in that, so nothing was added.");
  ui.next();
}

/** Drops what the control is doing: the microphone, or the words on their way. */
export function cancel(ui) {
  const mine = stateOf(ui);
  mine.round += 1;
  // Starting, the only line is that the browser asks for the microphone, which no longer matters.
  if (close(mine)?.told || ui.phase() === "starting") ui.tell();
  mine.writing?.abort();
  mine.writing = null;
}

/** Closes the setup panel if it is open for this control. True if it was. */
export function closeSetup(ui) {
  return setup?.closeSetup(ui) ?? false;
}
