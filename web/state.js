// What the app knows, kept current from the event stream. Views subscribe to topics.

import { get, getThrough, live } from "./api.js";
import { assert, toast } from "./dom.js";

const CHAT_PAGE = 300;

function emptyBus() {
  return { runs: new Map(), children: new Map(), activeHelpers: new Set(), threads: new Map() };
}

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
  /** Card id -> Card: every open one, and the last ones settled. */
  cards: new Map(),
  bus: emptyBus(),
  /** What the orchestrator wrote and did so far in its running turn. */
  stream: [],
  /** What each item published, by item id; the orchestrator's own shelf is under null. */
  shelves: new Map(),
  /**
   * How the shelves were last loaded; `origin` is null where agent files are out of reach.
   * `dir` is where agents find the shelves, `$AEON_HOME/assets`.
   */
  shelfLink: { loaded: false, origin: null, dir: null, more: false, error: null },
};

const TOPICS = ["chat", "items", "agents", "bus", "stream", "calm", "online", "memory", "directive", "log", "profile",
  "assets", "show-assets", "settings", "cards", "card-message", "card-preferences"];
const listeners = new Map(TOPICS.map((topic) => [topic, new Set()]));
const messageIds = new Set();
let newestId = 0;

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
  assert(messages.every(({ id }) => id === null || Number.isInteger(id)), "chat messages have an integer id or a local null id");
  const added = [];
  for (const message of messages) {
    const { id } = message;
    if (id !== null) {
      if (messageIds.has(id)) continue;
      messageIds.add(id);
    }
    added.push(message);
  }
  if (added.length === 0) return;
  for (const message of added) insertInOrder(state.messages, message);
  emit("chat", { added, fresh });
}

// A reply to a post can arrive before earlier events the live stream has yet to send.
function insertInOrder(messages, message) {
  const { id } = message;
  if (id === null || id > newestId) {
    newestId = Math.max(newestId, id ?? 0);
    messages.push(message);
    return;
  }
  let at = messages.length;
  while (at > 0 && messages[at - 1].id !== null && messages[at - 1].id > id) at -= 1;
  messages.splice(at, 0, message);
  assert(at === messages.length - 1 || messages[at + 1].id === null || messages[at + 1].id > id,
    "a late message goes before the later ones");
}

/** A line the app itself adds to the conversation; it is not stored by the daemon. */
export function addNote(text) {
  const at = Math.floor(Date.now() / 1000);
  addMessages([{ id: null, role: "system", text, at }], { fresh: true });
}

export function putItem(item) {
  assert(Number.isInteger(item.id), "an item has a numeric id");
  // The list carries neither brief nor result, and events no brief: keep the ones already loaded.
  // A result of null says that there is none.
  const known = state.items.get(item.id);
  const { brief = known?.brief, result = known?.result } = item;
  state.items.set(item.id, { ...item, brief, result });
  emit("items", item.id);
}

export function putCard(card) {
  assert(Number.isInteger(card.id) && typeof card.state === "string", "a card has a numeric id and a state");
  // Settled is final: an event from before the answer can still be on its way.
  if (card.state === "open" && (state.cards.get(card.id)?.state ?? "open") !== "open") return;
  state.cards.set(card.id, card);
  emit("cards", card.id);
}

function setCalm(on) {
  state.calm = on;
  emit("calm", on);
}

function applyEvent(event) {
  assert(Number.isInteger(event.id), "an event has a numeric id");
  if (event.id <= state.lastEventId) return;
  state.lastEventId = event.id;
  const data = event.data;
  if (event.kind === "chat") addMessages([data], { fresh: true });
  else if (event.kind === "item") putItem(data.item);
  else if (event.kind === "card") putCard(data);
  else if (event.kind === "card_message") emit("card-message", data);
  else if (event.kind === "card_preferences") emit("card-preferences");
  else if (event.kind === "setting" && data.key === "calm") setCalm(data.value === "on");
  else if (event.kind === "setting" && /^(orchestrator_|card_|max_session_turns$)/.test(data.key)) emit("settings", data);
  else if (event.kind === "repo" || (event.kind === "setting" && data.key === "profile_updates")) emit("profile");
  else if (event.kind === "merge") refreshItem(event.item_id);
  else if (event.kind === "memory" || event.kind === "directive" || event.kind === "profile") emit(event.kind, data);
}

async function refreshItem(id) {
  try {
    putItem((await get(`/api/items/${id}`)).item);
  } catch (err) {
    toast(`Could not reload item #${id}: ${err.message}`, "error");
  }
}

function keepShelf(shelf) {
  assert(shelf.item_id === null || Number.isInteger(shelf.item_id), "a shelf belongs to an item or to the orchestrator");
  assert(Array.isArray(shelf.assets), "a shelf lists its assets");
  if (shelf.assets.length > 0 || shelf.scan_incomplete) state.shelves.set(shelf.item_id, shelf);
  else state.shelves.delete(shelf.item_id);
}

// The owners heard from while a load is under way: the stream is newer than its answer.
let heard = new Set();
let shelfLoad = new AbortController();

async function loadShelves() {
  const during = new Set();
  heard = during;
  shelfLoad.abort();
  shelfLoad = new AbortController();
  const failed = (err) => {
    state.shelfLink = { ...state.shelfLink, error: err.message };
    emit("assets");
  };
  try {
    const { origin, dir = null, shelves, more } = await getThrough("/api/assets", { signal: shelfLoad.signal, onLost: failed });
    assert(Array.isArray(shelves) && typeof more === "boolean", "the shelves come as a list");
    assert(dir === null || (typeof dir === "string" && dir.startsWith("/")), "the shelves' directory is absolute");
    // A later connection has started its own load.
    if (heard !== during) return;
    const listed = new Set(shelves.map((shelf) => shelf.item_id));
    for (const owner of [...state.shelves.keys()]) {
      if (!more && !listed.has(owner) && !during.has(owner)) state.shelves.delete(owner);
    }
    shelves.filter((shelf) => !during.has(shelf.item_id)).forEach(keepShelf);
    state.shelfLink = { loaded: true, origin, dir, more, error: null };
  } catch (err) {
    if (heard === during) failed(err);
    return;
  }
  emit("assets");
}

const shelfReads = new Map();

async function readShelf(itemId, read) {
  const { shelves } = await get(`/api/assets?item=${itemId}`);
  assert(Array.isArray(shelves) && shelves.length <= 1, "an item has at most one shelf");
  assert(shelves.every((shelf) => shelf.item_id === itemId), "the shelf is the requested item's");
  if (read.live || shelves.length === 0) return;
  shelves.forEach(keepShelf);
  emit("assets", itemId);
}

/** Reads one item's shelf: the first load leaves old ones out. Its "assets" event names the item. */
export function loadShelf(itemId) {
  assert(Number.isInteger(itemId), "an item shelf has an integer ID");
  if (shelfReads.has(itemId)) return shelfReads.get(itemId).pending;
  const read = { live: false };
  read.pending = readShelf(itemId, read).finally(() => shelfReads.delete(itemId));
  shelfReads.set(itemId, read);
  return read.pending;
}

/** Opens the asset panel on what one item published. */
export function showAssets(itemId, assetId = null, trigger = null) {
  assert(Number.isInteger(itemId) || itemId === null, "assets belong to an item or the orchestrator");
  assert(assetId === null || assetId.startsWith((itemId ?? "orchestrator") + "/"), "the asset belongs to the requested shelf");
  emit("show-assets", { itemId, assetId, trigger });
}

let link = null;
// True from a `resync` notice until the next connection's hello. What still arrives on
// the old connection is dropped: applying it would move the cursor past what was missed.
let behind = false;

const RUN_STATUSES = new Set(["pending", "running", "ok", "failed", "cancelled", "blocked", "timed_out"]);
const isId = (id) => typeof id === "string" && id.length > 0;

function applyBus({ reset, runs, messages }) {
  assert(typeof reset === "boolean", "a bus frame says whether to reset");
  assert(Array.isArray(runs) && Array.isArray(messages), "a bus frame has run and message lists");
  for (const run of runs) {
    assert(isId(run?.id) && (run.parent === null || isId(run.parent)), "a bus run has an id and a parent or null");
    assert(run.parent !== run.id && RUN_STATUSES.has(run.status), "a bus run has a valid parent and status");
    assert([run.engine, run.model, run.effort].every((value) => value == null || typeof value === "string"),
      "bus run choices are text or null");
  }
  for (const message of messages) {
    assert(isId(message?.from) && isId(message.to), "a bus message has a sender and recipient");
    assert(typeof message.text === "string" && Number.isFinite(message.ts) && Math.abs(message.ts) <= 8.64e12,
      "a bus message has text and a Unix timestamp");
  }

  if (reset) state.bus = emptyBus();
  const registry = state.bus;
  for (const run of runs) {
    const previous = registry.runs.get(run.id);
    if (previous?.parent && previous.parent !== run.parent) registry.children.get(previous.parent).delete(run.id);
    registry.runs.set(run.id, run);
    registry.activeHelpers.delete(run.id);
    if (!run.parent) continue;
    if (!registry.children.has(run.parent)) registry.children.set(run.parent, new Map());
    registry.children.get(run.parent).set(run.id, run);
    if (run.status === "running") registry.activeHelpers.add(run.id);
  }
  for (const message of messages) {
    for (const id of new Set([message.from, message.to])) {
      if (!state.bus.threads.has(id)) state.bus.threads.set(id, []);
      state.bus.threads.get(id).push(message);
    }
  }
  emit("bus");
}

function onMessage(message) {
  assert(typeof message?.type === "string", "a live message names its type");
  if (message.type === "hello") {
    behind = false;
    // Shelf changes are not replayed, and from here on the stream carries every one.
    loadShelves();
  }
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
  } else if (message.type === "cards") {
    assert(Array.isArray(message.cards), "the cards message carries a list");
    message.cards.forEach(putCard);
  } else if (message.type === "bus") applyBus(message);
  else if (message.type === "log") emit("log", message.entry);
  else if (message.type === "assets") {
    heard.add(message.shelf.item_id);
    const read = shelfReads.get(message.shelf.item_id);
    if (read) read.live = true;
    keepShelf(message.shelf);
    emit("assets");
  }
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

/** Loads the first picture, then follows the live stream from where it was taken.
 *  `onLost` as for `getThrough`. */
export async function start(onLost) {
  const status = await getThrough("/api/status", { onLost });
  assert(Number.isInteger(status.last_event_id), "status carries last_event_id");
  state.version = status.version;
  state.maxAgents = status.max_agents;
  state.lastEventId = status.last_event_id;
  setCalm(status.calm === true);
  // An error that the daemon explains for one of them ends the tries for the others.
  const over = new AbortController();
  const through = (path) => getThrough(path, { signal: over.signal, onLost });
  const [chat, items, agents, inbox] = await Promise.all([
    through(`/api/chat?limit=${CHAT_PAGE}`),
    through("/api/items?all=true"),
    through("/api/agents"),
    through("/api/cards?all=true"),
  ]).finally(() => over.abort());
  assert(Array.isArray(items.items) && Array.isArray(agents.agents), "items and agents come as lists");
  assert(Array.isArray(inbox.cards), "cards come as a list");
  items.items.forEach(putItem);
  inbox.cards.forEach(putCard);
  addMessages(chat.messages, { fresh: false });
  state.agents = agents.agents;
  emit("agents");
  // The first shelf should be available even when the live connection cannot open.
  loadShelves();
  link = live({ after: () => state.lastEventId, onMessage, onLink });
}
