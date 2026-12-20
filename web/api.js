// The daemon's API (docs/api.md): JSON over HTTP, forms for uploads, and one WebSocket for everything live.

import { assert } from "./dom.js";

const RETRY_MIN_MS = 800;
const RETRY_MAX_MS = 10000;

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
