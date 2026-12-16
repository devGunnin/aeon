// Slash commands. `/calm`, `/status` and `/usage` are answered by the daemon (docs/api.md); the
// rest are shortcuts this app turns into API calls or navigation.

import { del, post } from "./api.js";
import { assert } from "./dom.js";
import { addNote, putItem } from "./state.js";

function go(route) {
  return () => {
    window.location.hash = route;
  };
}

function itemId(text) {
  const id = Number(text.trim().replace(/^#/, ""));
  if (!Number.isInteger(id) || id <= 0) throw new Error("Give the item's number, like 4.");
  return id;
}

async function cancel(rest) {
  const id = itemId(rest);
  const { item } = await post(`/api/items/${id}/cancel`);
  putItem(item);
  addNote(item.state === "cancelled" ? `Cancelled #${id}.` : `Asked the agent on #${id} to stop.`);
}

async function retry(rest) {
  const id = itemId(rest);
  putItem((await post(`/api/items/${id}/retry`)).item);
  addNote(`Queued #${id} again.`);
}

async function directive(rest) {
  if (rest.trim() === "") throw new Error("Write the directive after the command.");
  const made = (await post("/api/directives", { text: rest.trim() })).directive;
  addNote(`Directive ${made.id} set until you clear it: ${made.text}\n` +
    `If it should also hold on later, unrelated work, it is a rule: add it to Profile, then clear directive ${made.id}.`);
}

async function forget(rest) {
  const id = itemId(rest);
  await del(`/api/memory/${id}`);
  addNote(`Forgot memory ${id}.`);
}

function theme(rest) {
  const choices = window.aeonTheme.choices;
  const asked = rest.trim() || (document.documentElement.dataset.theme === "dark" ? "light" : "dark");
  if (!choices.includes(asked)) throw new Error(`The theme is one of ${choices.join(", ")}.`);
  window.aeonTheme.choose(asked);
  addNote(`Theme: ${asked}.`);
}

function help() {
  const lines = COMMANDS.map((command) =>
    `${[command.name, command.args].filter(Boolean).join(" ")}: ${command.help}`,
  );
  addNote(lines.join("\n"));
}

/** Commands without `local` are sent to the daemon as chat. */
export const COMMANDS = [
  { name: "/calm", args: "[on|off]", help: "Only outcomes, blockers and decisions in chat" },
  { name: "/status", args: "", help: "Summarize the queue" },
  { name: "/usage", args: "", help: "Check subscription limits for Claude, Codex and agy" },
  { name: "/agents", args: "", help: "See what agents are doing", local: go("#/agents") },
  { name: "/queue", args: "", help: "Open the queue", local: go("#/queue") },
  { name: "/cancel", args: "ID", help: "Stop an item", local: cancel },
  { name: "/retry", args: "ID", help: "Requeue an item", local: retry },
  { name: "/directive", args: "TEXT", help: "Add a temporary instruction", local: directive },
  { name: "/directives", args: "", help: "Read temporary instructions", local: go("#/directives") },
  { name: "/memory", args: "", help: "Open long-term memory", local: go("#/memory") },
  { name: "/forget", args: "ID", help: "Forget a memory", local: forget },
  { name: "/theme", args: "[light|dark|auto]", help: "Change appearance", local: theme },
  { name: "/help", args: "", help: "List all commands", local: help },
];

/** Commands to offer while `text` is still a command name being typed. */
export function suggestions(text) {
  assert(typeof text === "string", "suggestions() reads the composer's text");
  if (!text.startsWith("/") || /\s/.test(text)) return [];
  return COMMANDS.filter((command) => command.name.startsWith(text.toLowerCase()));
}

/** The command `text` starts with, if any. */
function commandOf(text) {
  const [name] = text.trim().split(/\s/, 1);
  return COMMANDS.find((command) => command.name === name.toLowerCase());
}

/** Commands are answered in text: one with images attached is a slip, said before it is sent. */
export function refuseImages(text) {
  const command = commandOf(text);
  if (command) throw new Error(`${command.name} takes no images; remove them or write a message`);
}

/** Runs a command this app handles itself. False: the text is for the daemon. */
export async function runLocal(text) {
  const command = commandOf(text);
  if (!command || !command.local) return false;
  const { name } = command;
  try {
    await command.local(text.trim().slice(name.length).trimStart());
  } catch (err) {
    // A refused command is an answer for the operator, shown where they asked.
    addNote(`${name}: ${err.message}`);
  }
  return true;
}
