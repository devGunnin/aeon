// Where setup stands for this home: `first_run`, `offer`, `completed`, `skipped` or
// `dismissed`. The daemon keeps it apart from the settings; the page only reads and settles it.

import { getThrough, put } from "./api.js";
import { assert } from "./dom.js";

const STATES = ["first_run", "offer", "completed", "skipped", "dismissed"];
const watchers = new Set();
let known = null;

/** The standing last heard of, or null before the daemon said. */
export const standing = () => known;

export function learned(state) {
  assert(STATES.includes(state), `setup has no standing ${state}`);
  if (state === known) return;
  known = state;
  for (const watcher of watchers) watcher(state);
}

/** Calls `watcher` with each new standing. Returns how to stop. */
export function watch(watcher) {
  watchers.add(watcher);
  return () => watchers.delete(watcher);
}

/** Asks at start. A daemon that does not say leaves the app as it was. `onLost` as for `getThrough`. */
export async function ask(onLost) {
  try {
    learned((await getThrough("/api/setup", { onLost })).state);
  } catch {
    known = null;
  }
  return known;
}

/** Records how setup ended: `completed`, `skipped` or `dismissed`. */
export async function settle(outcome) {
  learned((await put("/api/setup", { outcome })).state);
}
