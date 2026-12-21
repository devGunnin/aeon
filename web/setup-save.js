// Saving what setup holds, through the endpoints any edit by hand goes through. Each write is
// tried by itself and remembered once it is in, so trying again repeats only what failed. A
// setting or text that changed elsewhere while setup was open is never written over unseen:
// each write names what it was made from, and the daemon refuses it when that is no longer
// what is saved. Both values are then shown, and the next press saves the operator's.

import { get, put } from "./api.js";
import { assert } from "./dom.js";
import { importPack } from "./packs.js";
import { AGENT_KEYS, ENGINE_NAMES, changedSettings, normalize, rebased } from "./setup-draft.js";
import { settle } from "./setup-standing.js";

/** The writes, in order; `pack` only when setup started from one. */
export const PARTS = ["settings", "cards", "profile", "pack"];
const PATHS = { cards: "/api/profile/cards", profile: "/api/profile/document" };
const NAMES = { cards: "card preferences", profile: "profile" };
/** How the daemon refuses a text whose saved version is not the one the edit began with. */
export const CONFLICT = /reload (?:it|them) before saving/;

/** The agent settings out of `GET /api/settings`. */
export function settingsOf(list) {
  assert(Array.isArray(list), "settings come as a list");
  const found = Object.fromEntries(AGENT_KEYS.map((key) => [key, list.find((setting) => setting.key === key)?.value]));
  assert(Object.values(found).every((value) => typeof value === "string"), "the agents' settings are present");
  return found;
}

const worded = (key, value) => (key.endsWith("_engine") ? ENGINE_NAMES[value] ?? value : value);
const SETTING_NAMES = { engine: "engine", model: "model", effort: "thinking level" };
const settingName = (key) => `the ${key.startsWith("card_") ? "card agent’s" : "orchestrator’s"} ${SETTING_NAMES[key.split("_")[1]]}`;
/** What an agent setting holds now, in words. */
export const settingNow = (key, value) => `${settingName(key)} is now ${worded(key, value)}`;
/** How often a write is made again from a fresh look when the settings moved under it. */
const LOOKS = 3;

async function writeSettings(work) {
  for (let look = 1; ; look += 1) {
    const wanted = changedSettings(work.base.settings, work.draft);
    const now = settingsOf((await get("/api/settings")).settings);
    const moved = Object.keys(wanted).filter((key) => now[key] !== work.base.settings[key] && now[key] !== wanted[key]);
    // What the operator left alone follows what is saved now, so it is not put back.
    const untouched = AGENT_KEYS.filter((key) => !Object.hasOwn(wanted, key));
    work.draft = { ...work.draft, ...Object.fromEntries(untouched.map((key) => [key, now[key]])) };
    work.base.settings = now;
    if (moved.length > 0) {
      const what = moved.map((key) => `${settingNow(key, now[key])}, and you chose ${worded(key, wanted[key])}`).join("; ");
      work.notes.settings = `Changed elsewhere while setup was open: ${what}. Nothing was written over. Save again to use your choice, or edit it to keep what is saved.`;
      return "changed";
    }
    const left = changedSettings(now, work.draft);
    if (Object.keys(left).length === 0) return "saved";
    try {
      // Made from what was just read: the daemon refuses it when a setting moved since.
      await put("/api/settings", { set: left, base: now });
      work.base.settings = { ...now, ...left };
      return "saved";
    } catch (err) {
      if (!CONFLICT.test(err.message) || look === LOOKS) throw err;
    }
  }
}

async function writeText(work, part) {
  const base = work.base[part];
  const text = work.draft[part];
  if (text === normalize(base)) return "saved";
  try {
    await put(PATHS[part], { text, base });
    work.base[part] = text;
    return "saved";
  } catch (err) {
    if (!CONFLICT.test(err.message)) throw err;
  }
  const { text: theirs } = await get(PATHS[part]);
  assert(typeof theirs === "string", "a saved text is plain text");
  const merged = rebased(base, text, theirs);
  work.base[part] = theirs;
  work.draft = { ...work.draft, [part]: merged };
  if (merged === normalize(theirs)) return "saved";
  work.notes[part] = `The saved ${NAMES[part]} changed while setup was open. Your changes are now made to the new text. Read it, then save again.`;
  return "changed";
}

/** What the pack brings besides the two texts and the agents, which are in the draft: its
 *  repository preferences, taste settings, Vision proposals and memories. */
async function writePack(work) {
  await importPack(work.pack, "setup");
  return "saved";
}

/** A save to run and run again: what was loaded, what is wanted, the pack file setup started
 *  from or null, and how far each write got. */
export function newWork(base, draft, pack = null) {
  assert(pack === null || pack instanceof Blob, "a pack is a chosen file");
  const parts = PARTS.filter((part) => part !== "pack" || pack !== null);
  return { base, draft, pack, state: Object.fromEntries(parts.map((part) => [part, "todo"])), notes: {} };
}

/** Does the writes that are not in yet, calling `painted` as each starts and ends. True once
 *  all are in and the home has recorded that setup is done. */
export async function save(work, painted) {
  const write = {
    settings: writeSettings, cards: (job) => writeText(job, "cards"), profile: (job) => writeText(job, "profile"), pack: writePack,
  };
  const parts = Object.keys(work.state);
  delete work.notes.standing;
  for (const part of parts) {
    if (work.state[part] === "saved") continue;
    work.state[part] = "saving";
    delete work.notes[part];
    painted();
    try {
      work.state[part] = await write[part](work);
    } catch (err) {
      work.state[part] = "failed";
      work.notes[part] = err.message;
    }
    painted();
  }
  if (!parts.every((part) => work.state[part] === "saved")) return false;
  try {
    await settle("completed");
  } catch (err) {
    work.notes.standing = `Everything is saved, but Aeon could not record that setup is done: ${err.message}`;
    painted();
    return false;
  }
  return true;
}
