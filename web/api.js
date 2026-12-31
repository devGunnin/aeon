// The daemon's API (docs/api.md): JSON over HTTP, forms for uploads, and one WebSocket for everything live.

import { assert } from "./dom.js";

const RETRY_MIN_MS = 800;
const RETRY_MAX_MS = 10000;
// How long a connection may stay silent before `getThrough` gives it up. The limit doubles each
// time, so that a slow one gets through too.
const SILENCE_MIN_MS = 8000;
const SILENCE_MAX_MS = 32000;
// The same when the device is back online or the app back in front.
const SILENCE_ON_RETURN_MS = 1000;

async function request(method, path, body, signal) {
  assert(path.startsWith("/api/"), `${path} is not an API path`);
  const options = { method, headers: {}, signal };
  if (body instanceof FormData || body instanceof Blob) options.body = body;
  else if (body !== undefined) {
    options.headers["Content-Type"] = "application/json";
    options.body = JSON.stringify(body);
  }
  const response = await fetch(path, options);
  let data;
  try {
    data = await response.json();
  } catch (cause) {
    throw new Error(`${method} ${path}: the daemon answered ${response.status} without JSON`, {
      cause,
    });
  }
  return accept(method, path, response, data);
}

function accept(method, path, response, data) {
  if (!response.ok) {
    throw new Error(data?.error || `${method} ${path} failed with ${response.status}`);
  }
  assert(data !== null && typeof data === "object", `${method} ${path} answers a JSON object`);
  return data;
}

export const get = (path, { signal } = {}) => request("GET", path, undefined, signal);
export const post = (path, body, { signal } = {}) => request("POST", path, body, signal);
export const put = (path, body) => request("PUT", path, body);
export const del = (path, body) => request("DELETE", path, body);

/** Reads one whole JSON answer; `onBytes` hears of each part. */
async function readWhole(path, signal, onBytes) {
  const response = await fetch(path, { method: "GET", headers: {}, signal });
  const reader = response.body.getReader();
  const parts = [];
  for (;;) {
    onBytes();
    const { done, value } = await reader.read();
    if (done) return { response, data: JSON.parse(await new Blob(parts).text()) };
    parts.push(value);
  }
}

/** Like `get`, for what the app needs to open. When the connection is cut or goes silent it asks
 *  again until the daemon answers: after a growing pause, or at once when the device is back online
 *  or the app back in front. An error the daemon explains is final. `onLost` hears of each lost try. */
export async function getThrough(path, { signal, onLost = () => {} } = {}) {
  let pause = RETRY_MIN_MS;
  let patience = SILENCE_MIN_MS;
  // What a return and an abort do depends on whether a try or a pause is under way.
  let onReturn = () => {};
  let onAbort = () => {};
  const over = new AbortController();
  const returned = () => document.hidden || onReturn();
  window.addEventListener("online", returned, { signal: over.signal });
  document.addEventListener("visibilitychange", returned, { signal: over.signal });
  signal?.addEventListener("abort", () => onAbort(), { signal: over.signal });

  async function attempt() {
    const connection = new AbortController();
    let heard = Date.now();
    const endAfter = (silence) => {
      if (Date.now() - heard < silence) return false;
      connection.abort(new Error(`GET ${path}: the connection went silent`));
      return true;
    };
    const watch = window.setInterval(() => {
      if (endAfter(patience)) patience = Math.min(patience * 2, SILENCE_MAX_MS);
    }, 250);
    onReturn = () => {
      if (endAfter(SILENCE_ON_RETURN_MS)) pause = 0;
    };
    onAbort = () => connection.abort(signal.reason);
    try {
      return await readWhole(path, connection.signal, () => { heard = Date.now(); });
    } finally {
      window.clearInterval(watch);
    }
  }

  try {
    for (;;) {
      signal?.throwIfAborted();
      let answer = null;
      try {
        answer = await attempt();
      } catch (err) {
        signal?.throwIfAborted();
        onLost(err);
      }
      if (answer) return accept("GET", path, answer.response, answer.data);
      await new Promise((resolve) => {
        onReturn = onAbort = resolve;
        window.setTimeout(resolve, pause);
      });
      pause = Math.min(Math.max(pause * 2, RETRY_MIN_MS), RETRY_MAX_MS);
    }
  } finally {
    over.abort();
  }
}

/** Keeps one WebSocket open, reconnecting with backoff; `after()` gives the last event
 *  id seen, so a reconnect replays exactly what was missed. Returns `{ reconnect }`. */
export function live({ after, onMessage, onLink }) {
  assert(typeof after === "function", "live() needs after()");
  assert(typeof onMessage === "function" && typeof onLink === "function", "live() needs its handlers");
  let delay = RETRY_MIN_MS;
  let socket = null;

  function open() {
    const scheme = window.location.protocol === "https:" ? "wss" : "ws";
    socket = new WebSocket(`${scheme}://${window.location.host}/api/ws?after=${after()}`);
    socket.addEventListener("open", () => {
      delay = RETRY_MIN_MS;
      onLink(true);
    });
    socket.addEventListener("message", (frame) => onMessage(JSON.parse(frame.data)));
    socket.addEventListener("close", () => {
      onLink(false);
      window.setTimeout(open, delay);
      delay = Math.min(delay * 2, RETRY_MAX_MS);
    });
  }

  open();
  // Closing is enough: the close handler opens the next connection.
  return { reconnect: () => socket.close() };
}
