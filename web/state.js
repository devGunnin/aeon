// What the app knows, kept current from the event stream. Views subscribe to topics.

import { get, live } from "./api.js";
import { assert, toast } from "./dom.js";

const CHAT_PAGE = 300;

export const state = {
  version: "",
  calm: false,
  maxAgents: 0,
  online: false,
  lastEventId: 0,
  /** Chat messages, oldest first; local notes have no id. */
  messages: [],
  /** Item id -> Item. */
  items: new Map(),
  agents: [],
  /** What the orchestrator wrote and did so far in its running turn. */
  stream: [],
};

const TOPICS = ["chat", "items", "agents", "stream", "calm", "online", "memory", "directive", "log"];
const listeners = new Map(TOPICS.map((topic) => [topic, new Set()]));

export function subscribe(topic, listener) {
  assert(listeners.has(topic), `unknown topic ${topic}`);
  listeners.get(topic).add(listener);
  return () => listeners.get(topic).delete(listener);
}

function emit(topic, detail) {
  assert(listeners.has(topic), `unknown topic ${topic}`);
  for (const listener of listeners.get(topic)) listener(detail);
}

export function addMessages(messages, { fresh }) {
  assert(Array.isArray(messages), "chat messages come as a list");
  assert(messages.every((message) => typeof message.text === "string"), "a chat message has text");
  const known = new Set(state.messages.map((message) => message.id));
  const added = messages.filter((message) => message.id === null || !known.has(message.id));
  if (added.length === 0) return;
  state.messages.push(...added);
  emit("chat", { added, fresh });
}

/** A line the app itself adds to the conversation; it is not stored by the daemon. */
export function addNote(text) {
  const at = Math.floor(Date.now() / 1000);
  addMessages([{ id: null, role: "system", text, at }], { fresh: true });
}

export function putItem(item) {
  assert(Number.isInteger(item.id), "an item has a numeric id");
  // Events carry items without their brief: keep the one already loaded.
  const brief = item.brief ?? state.items.get(item.id)?.brief;
  state.items.set(item.id, { ...item, brief });
  emit("items", item.id);
}

function setCalm(on) {
  state.calm = on;
  document.documentElement.dataset.calm = on ? "on" : "off";
  emit("calm", on);
}

function applyEvent(event) {
  assert(Number.isInteger(event.id), "an event has a numeric id");
  if (event.id <= state.lastEventId) return;
  state.lastEventId = event.id;
  const data = event.data;
  if (event.kind === "chat") addMessages([data], { fresh: true });
  else if (event.kind === "item") putItem(data.item);
  else if (event.kind === "setting" && data.key === "calm") setCalm(data.value === "on");
  else if (event.kind === "merge") refreshItem(event.item_id);
  else if (event.kind === "memory" || event.kind === "directive") emit(event.kind, data);
}

async function refreshItem(id) {
  try {
    putItem((await get(`/api/items/${id}`)).item);
  } catch (err) {
    toast(`Could not reload item #${id}: ${err.message}`, "error");
  }
}

let link = null;
// True from a `resync` notice until the next connection's hello. What still arrives on
// the old connection is dropped: applying it would move the cursor past what was missed.
let behind = false;

function onMessage(message) {
  assert(typeof message?.type === "string", "a live message names its type");
  if (message.type === "hello") behind = false;
  if (behind) return;
  if (message.type === "event") applyEvent(message.event);
  else if (message.type === "agents") {
    assert(Array.isArray(message.agents), "the agents message carries a list");
    state.agents = message.agents;
    emit("agents");
  } else if (message.type === "stream") {
    assert(Array.isArray(message.parts), "the stream message carries a list");
    state.stream = message.parts;
    emit("stream");
  } else if (message.type === "log") emit("log", message.entry);
  else if (message.type === "resync") {
    // The new connection replays, in order, every event after the last one applied.
    assert(link !== null, "a resync notice comes over the live link");
    behind = true;
    link.reconnect();
  } else if (message.type === "error") toast(message.error, "error");
}

function onLink(online) {
  state.online = online;
  emit("online", online);
}

/** Loads the first picture, then follows the live stream from where it was taken. */
export async function start() {
  const status = await get("/api/status");
  assert(Number.isInteger(status.last_event_id), "status carries last_event_id");
  state.version = status.version;
  state.maxAgents = status.max_agents;
  state.lastEventId = status.last_event_id;
  setCalm(status.calm === true);
  const [chat, items, agents] = await Promise.all([
    get(`/api/chat?limit=${CHAT_PAGE}`),
    get("/api/items?all=true"),
    get("/api/agents"),
  ]);
  assert(Array.isArray(items.items) && Array.isArray(agents.agents), "items and agents come as lists");
  addMessages(chat.messages, { fresh: false });
  items.items.forEach(putItem);
  state.agents = agents.agents;
  emit("agents");
  link = live({ after: () => state.lastEventId, onMessage, onLink });
}
